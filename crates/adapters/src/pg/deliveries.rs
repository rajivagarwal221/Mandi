//! Deliveries: who takes which order (design §7.3). Every change is a
//! conditional update, so when two requests race, Postgres picks one winner.
//! Anything touching both tables locks the order first, then the delivery.

use chrono::{DateTime, Utc};
use domain::{
    DELIVERY_ASSIGNED, DELIVERY_RELEASED, DeliveryStatus, Event, LatLon, OrderId, OrderStatus,
    REOFFER_MINUTES, UserId,
};
use serde::Serialize;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::{
    RepoError,
    orders::{self, Order, Pending},
    zones::split,
};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Delivery {
    pub status: DeliveryStatus,
    pub rider_id: Option<UserId>,
    pub rider_name: Option<String>,
    pub accepted_at: Option<DateTime<Utc>>,
    pub picked_up_at: Option<DateTime<Utc>>,
    pub delivered_at: Option<DateTime<Utc>>,
}

/// A rider near the shop, as the dispatcher found them.
#[derive(Debug, Clone, Copy)]
pub struct Candidate {
    pub rider: UserId,
    pub at: LatLon,
}

/// The offer or delivery a rider has right now.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub order_id: OrderId,
    pub status: DeliveryStatus,
    pub offered_at: Option<DateTime<Utc>>,
    pub shop_name: String,
    pub shop: LatLon,
    pub drop_address: String,
    pub drop: LatLon,
    pub fee_paise: i64,
}

fn status(s: &str) -> Result<DeliveryStatus, RepoError> {
    DeliveryStatus::parse(s).ok_or_else(|| decode(format!("unknown delivery status {s:?}")))
}

fn decode(msg: String) -> RepoError {
    RepoError::Db(sqlx::Error::Decode(msg.into()))
}

pub(super) fn point(lat: f64, lon: f64) -> Result<LatLon, RepoError> {
    LatLon::new(lat, lon).map_err(|e| decode(e.to_string()))
}

#[derive(sqlx::FromRow)]
struct DeliveryRow {
    status: String,
    rider_id: Option<Uuid>,
    rider_name: Option<String>,
    accepted_at: Option<DateTime<Utc>>,
    picked_up_at: Option<DateTime<Utc>>,
    delivered_at: Option<DateTime<Utc>>,
}

pub async fn get(pool: &PgPool, order: OrderId) -> Result<Option<Delivery>, RepoError> {
    let row: Option<DeliveryRow> = sqlx::query_as(
        "select d.status, d.rider_id, r.name as rider_name, d.accepted_at, d.picked_up_at, \
         d.delivered_at from deliveries d left join riders r on r.user_id = d.rider_id \
         where d.order_id = $1",
    )
    .bind(order.0)
    .fetch_optional(pool)
    .await?;
    row.map(|r| {
        Ok(Delivery {
            status: status(&r.status)?,
            rider_id: r.rider_id.map(UserId),
            rider_name: r.rider_name,
            accepted_at: r.accepted_at,
            picked_up_at: r.picked_up_at,
            delivered_at: r.delivered_at,
        })
    })
    .transpose()
}

#[derive(sqlx::FromRow)]
struct JobRow {
    order_id: Uuid,
    status: String,
    offered_at: Option<DateTime<Utc>>,
    shop_name: String,
    shop_lat: f64,
    shop_lon: f64,
    drop_address: String,
    drop_lat: f64,
    drop_lon: f64,
    fee_paise: i64,
}

pub async fn active_for(pool: &PgPool, rider: UserId) -> Result<Option<Job>, RepoError> {
    let row: Option<JobRow> = sqlx::query_as(
        "select d.order_id, d.status, d.offered_at, s.name as shop_name, \
         st_y(s.location) as shop_lat, st_x(s.location) as shop_lon, o.drop_address, \
         st_y(o.drop_point) as drop_lat, st_x(o.drop_point) as drop_lon, \
         o.delivery_paise as fee_paise \
         from deliveries d join orders o on o.id = d.order_id join shops s on s.id = o.shop_id \
         where d.rider_id = $1 and d.status in ('offered','assigned','picked_up')",
    )
    .bind(rider.0)
    .fetch_optional(pool)
    .await?;
    row.map(|r| {
        Ok(Job {
            order_id: OrderId(r.order_id),
            status: status(&r.status)?,
            offered_at: r.offered_at,
            shop_name: r.shop_name,
            shop: point(r.shop_lat, r.shop_lon)?,
            drop_address: r.drop_address,
            drop: point(r.drop_lat, r.drop_lon)?,
            fee_paise: r.fee_paise,
        })
    })
    .transpose()
}

/// Orders waiting for a rider, longest wait first, with the shop's position.
pub async fn searching(pool: &PgPool) -> Result<Vec<(OrderId, LatLon)>, RepoError> {
    let rows: Vec<(Uuid, f64, f64)> = sqlx::query_as(
        "select d.order_id, st_y(s.location), st_x(s.location) \
         from deliveries d join orders o on o.id = d.order_id join shops s on s.id = o.shop_id \
         where d.status = 'searching' and o.status = 'paid' and s.location is not null \
         order by d.created_at, d.order_id limit 100",
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|(id, lat, lon)| Ok((OrderId(id), point(lat, lon)?)))
        .collect()
}

/// Keeps, in the same order, the candidates who may be offered this order:
/// on duty, free, inside its zone, not its customer, and not asked recently.
pub async fn eligible(
    pool: &PgPool,
    order: OrderId,
    near: &[Candidate],
) -> Result<Vec<UserId>, RepoError> {
    let ids: Vec<Uuid> = near.iter().map(|c| c.rider.0).collect();
    let (lats, lons) = split(&near.iter().map(|c| c.at).collect::<Vec<_>>());
    let rows: Vec<Uuid> = sqlx::query_scalar(
        "select r.user_id \
         from unnest($2::uuid[], $3::float8[], $4::float8[]) with ordinality as c(id, lat, lon, n) \
         join riders r on r.user_id = c.id and r.on_duty \
         join orders o on o.id = $1 and o.customer_id <> r.user_id \
         join delivery_zones z on z.id = o.zone_id \
          and st_contains(z.area, st_point(c.lon, c.lat, 4326)) \
         where not exists (select 1 from deliveries d where d.rider_id = r.user_id \
           and d.status in ('offered','assigned','picked_up')) \
         and not exists (select 1 from delivery_offers f where f.order_id = o.id \
           and f.rider_id = r.user_id and f.offered_at > now() - make_interval(mins => $5)) \
         order by c.n",
    )
    .bind(order.0)
    .bind(ids)
    .bind(lats)
    .bind(lons)
    .bind(REOFFER_MINUTES)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(UserId).collect())
}

/// Offers the order to this rider. `false` if someone else got there first:
/// the order is no longer waiting, or the rider is no longer free.
pub async fn offer(pool: &PgPool, order: OrderId, rider: UserId) -> Result<bool, RepoError> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query(
        "update deliveries set status = 'offered', rider_id = $2, offered_at = now() \
         where order_id = $1 and status = 'searching' \
         and exists (select 1 from orders where id = $1 and status = 'paid') \
         and exists (select 1 from riders where user_id = $2 and on_duty)",
    )
    .bind(order.0)
    .bind(rider.0)
    .execute(&mut *tx)
    .await;
    match done {
        Ok(d) if d.rows_affected() == 1 => {}
        Ok(_) => return Ok(false),
        Err(sqlx::Error::Database(e)) if e.constraint() == Some("deliveries_one_per_rider") => {
            return Ok(false);
        }
        Err(e) => return Err(e.into()),
    }
    sqlx::query("insert into delivery_offers (order_id, rider_id) values ($1, $2)")
        .bind(order.0)
        .bind(rider.0)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// Whether this order was ever offered to this rider.
pub async fn was_offered(pool: &PgPool, order: OrderId, rider: UserId) -> Result<bool, RepoError> {
    Ok(sqlx::query_scalar(
        "select exists (select 1 from delivery_offers where order_id = $1 and rider_id = $2)",
    )
    .bind(order.0)
    .bind(rider.0)
    .fetch_one(pool)
    .await?)
}

/// The rider takes the offer.
pub async fn accept(pool: &PgPool, order: OrderId, rider: UserId) -> Result<bool, RepoError> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query(
        "update deliveries set status = 'assigned', accepted_at = $3 \
         where order_id = $1 and rider_id = $2 and status = 'offered'",
    )
    .bind(order.0)
    .bind(rider.0)
    // This clock, not Postgres's: these times pick out the GPS points of the
    // trip, and those are checked against this clock too.
    .bind(Utc::now())
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    let payload = json!({ "order_id": order, "rider_id": rider });
    orders::write_outbox(&mut tx, &Event::new(DELIVERY_ASSIGNED, order.0, payload)).await?;
    tx.commit().await?;
    Ok(true)
}

/// The rider says no, or hands the order back before picking it up: it goes
/// back to waiting for someone else.
pub async fn release(pool: &PgPool, order: OrderId, rider: UserId) -> Result<bool, RepoError> {
    let mut tx = pool.begin().await?;
    let was: Option<String> = sqlx::query_scalar(
        "select status from deliveries where order_id = $1 and rider_id = $2 \
         and status in ('offered','assigned') for update",
    )
    .bind(order.0)
    .bind(rider.0)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(was) = was else {
        return Ok(false);
    };
    sqlx::query(
        "update deliveries set status = 'searching', rider_id = null, offered_at = null, \
         accepted_at = null where order_id = $1",
    )
    .bind(order.0)
    .execute(&mut *tx)
    .await?;
    if was == DeliveryStatus::Assigned.as_str() {
        let payload = json!({ "order_id": order, "rider_id": rider });
        orders::write_outbox(&mut tx, &Event::new(DELIVERY_RELEASED, order.0, payload)).await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// Takes back offers nobody answered within `secs`. Returns how many.
pub async fn lapse_offers(pool: &PgPool, secs: i32) -> Result<u64, RepoError> {
    let done = sqlx::query(
        "update deliveries set status = 'searching', rider_id = null, offered_at = null \
         where status = 'offered' and offered_at < now() - make_interval(secs => $1)",
    )
    .bind(secs)
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Orders a rider accepted over `minutes` ago and still hasn't collected.
pub async fn uncollected(pool: &PgPool, minutes: i32) -> Result<Vec<(OrderId, UserId)>, RepoError> {
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "select order_id, rider_id from deliveries where status = 'assigned' \
         and accepted_at < now() - make_interval(mins => $1)",
    )
    .bind(minutes)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(o, r)| (OrderId(o), UserId(r)))
        .collect())
}

/// The rider has the order in hand. From here nobody can cancel it.
pub async fn pickup(
    pool: &PgPool,
    order: OrderId,
    rider: UserId,
) -> Result<Option<Order>, RepoError> {
    let to = OrderStatus::OutForDelivery;
    let Some(mut p) = orders::start_transition(pool, order, &[OrderStatus::Paid], to).await? else {
        return Ok(None);
    };
    let done = sqlx::query(
        "update deliveries set status = 'picked_up', picked_up_at = now() \
         where order_id = $1 and rider_id = $2 and status = 'assigned'",
    )
    .bind(order.0)
    .bind(rider.0)
    .execute(p.conn())
    .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    p.commit().await.map(Some)
}

/// The rider hands the order over. The caller settles the money, then commits.
pub async fn start_deliver(
    pool: &PgPool,
    order: OrderId,
    rider: UserId,
) -> Result<Option<Pending>, RepoError> {
    let from = [OrderStatus::OutForDelivery];
    let Some(mut p) = orders::start_transition(pool, order, &from, OrderStatus::Delivered).await?
    else {
        return Ok(None);
    };
    let done = sqlx::query(
        "update deliveries set status = 'delivered', delivered_at = $3 \
         where order_id = $1 and rider_id = $2 and status = 'picked_up'",
    )
    .bind(order.0)
    .bind(rider.0)
    .bind(Utc::now())
    .execute(p.conn())
    .await?;
    Ok((done.rows_affected() == 1).then_some(p))
}

/// The shop delivers the order itself, while no rider has accepted it.
/// `None` if the order isn't paid; `RiderAssigned` if a rider is on it.
pub async fn start_self_deliver(
    pool: &PgPool,
    order: OrderId,
) -> Result<Option<Pending>, RepoError> {
    let from = [OrderStatus::Paid];
    let Some(mut p) = orders::start_transition(pool, order, &from, OrderStatus::Delivered).await?
    else {
        return Ok(None);
    };
    sqlx::query(
        "update deliveries set status = 'cancelled' \
         where order_id = $1 and status in ('searching','offered')",
    )
    .bind(order.0)
    .execute(p.conn())
    .await?;
    let taken: bool = sqlx::query_scalar(
        "select exists (select 1 from deliveries where order_id = $1 and status <> 'cancelled')",
    )
    .bind(order.0)
    .fetch_one(p.conn())
    .await?;
    if taken {
        return Err(RepoError::RiderAssigned);
    }
    Ok(Some(p))
}
