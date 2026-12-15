//! Delivery zones: PostGIS polygons owned by Postgres (design §6 row 1, §7.3).

use domain::{LatLon, OrderId, ZoneId};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::RepoError;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Zone {
    pub id: ZoneId,
    pub name: String,
    /// The outline's corners in order; the last joins back to the first.
    pub ring: Vec<LatLon>,
}

/// Adds a zone. The ring needs at least three corners and must not cross itself.
pub async fn create(pool: &PgPool, name: &str, ring: &[LatLon]) -> Result<ZoneId, RepoError> {
    if ring.len() < 3 {
        return Err(RepoError::InvalidZone);
    }
    // GeoJSON puts longitude first and repeats the first corner at the end.
    let corners: Vec<[f64; 2]> = ring
        .iter()
        .chain(ring.first())
        .map(|p| [p.lon(), p.lat()])
        .collect();
    let id = ZoneId::new();
    sqlx::query(
        "insert into delivery_zones (id, name, area) \
         values ($1, $2, st_setsrid(st_geomfromgeojson($3), 4326))",
    )
    .bind(id.0)
    .bind(name)
    .bind(json!({ "type": "Polygon", "coordinates": [corners] }).to_string())
    .execute(pool)
    .await?;
    Ok(id)
}

pub async fn list(pool: &PgPool) -> Result<Vec<Zone>, RepoError> {
    let rows: Vec<(Uuid, String, Value)> = sqlx::query_as(
        "select id, name, st_asgeojson(area)::jsonb from delivery_zones order by name",
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(zone).collect()
}

fn zone((id, name, shape): (Uuid, String, Value)) -> Result<Zone, RepoError> {
    Ok(Zone {
        id: ZoneId(id),
        name,
        ring: ring_of(&shape)?,
    })
}

/// The zones this point is in.
pub async fn list_covering(pool: &PgPool, at: LatLon) -> Result<Vec<Zone>, RepoError> {
    let rows: Vec<(Uuid, String, Value)> = sqlx::query_as(
        "select id, name, st_asgeojson(area)::jsonb from delivery_zones \
         where st_contains(area, st_point($1, $2, 4326)) order by name",
    )
    .bind(at.lon())
    .bind(at.lat())
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(zone).collect()
}

/// The outline of the zone an order is delivered in.
pub async fn ring_for_order(pool: &PgPool, order: OrderId) -> Result<Vec<LatLon>, RepoError> {
    let shape: Option<Value> = sqlx::query_scalar(
        "select st_asgeojson(z.area)::jsonb from delivery_zones z \
         join orders o on o.zone_id = z.id where o.id = $1",
    )
    .bind(order.0)
    .fetch_optional(pool)
    .await?;
    shape.as_ref().map_or(Ok(Vec::new()), ring_of)
}

fn ring_of(shape: &Value) -> Result<Vec<LatLon>, RepoError> {
    let bad = || RepoError::Db(sqlx::Error::Decode("zone is not a polygon".into()));
    let mut ring = shape["coordinates"][0]
        .as_array()
        .ok_or_else(bad)?
        .iter()
        .map(|c| match (c[1].as_f64(), c[0].as_f64()) {
            (Some(lat), Some(lon)) => LatLon::new(lat, lon).map_err(|_| bad()),
            _ => Err(bad()),
        })
        .collect::<Result<Vec<_>, _>>()?;
    ring.pop();
    Ok(ring)
}

/// The zone holding every one of these points (the oldest, if zones overlap).
pub async fn covering(pool: &PgPool, points: &[LatLon]) -> Result<Option<ZoneId>, RepoError> {
    let (lats, lons) = split(points);
    let id: Option<Uuid> = sqlx::query_scalar(
        "select z.id from delivery_zones z where \
         (select bool_and(st_contains(z.area, st_point(p.lon, p.lat, 4326))) \
          from unnest($1::float8[], $2::float8[]) as p(lat, lon)) \
         order by z.id limit 1",
    )
    .bind(lats)
    .bind(lons)
    .fetch_optional(pool)
    .await?;
    Ok(id.map(ZoneId))
}

/// Latitudes and longitudes as two arrays, the way `unnest` wants them.
pub(super) fn split(points: &[LatLon]) -> (Vec<f64>, Vec<f64>) {
    points.iter().map(|p| (p.lat(), p.lon())).unzip()
}
