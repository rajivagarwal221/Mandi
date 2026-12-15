//! Late orders and sales reports for shops, and demand for Mandi's admins
//! (design §7.5). ClickHouse and RisingWave only ever hold copies, so when
//! one is down these pages say so and everything else carries on.

use std::{collections::HashMap, time::Duration};

use adapters::{
    live::LATE_AFTER_MINUTES,
    pg::{users, zones},
};
use axum::{
    Json,
    extract::{Query, State},
};
use chrono::{DateTime, FixedOffset, NaiveDate, Utc};
use domain::Permission;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    error::ApiError,
    extract::{CurrentUser, ShopPath, require},
    state::AppState,
};

const MAX_DAYS: i64 = 92;
const DEFAULT_DAYS: i64 = 7;
/// A panel would rather say "offline" than keep someone waiting.
const PATIENCE: Duration = Duration::from_secs(5);

const OFF: ApiError = ApiError::ServiceUnavailable("insight_unavailable");

/// Asks an engine, and treats any failure or long silence as it being down.
async fn ask<T>(what: impl Future<Output = anyhow::Result<T>>) -> Result<T, ApiError> {
    match tokio::time::timeout(PATIENCE, what).await {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "insight engine failed");
            Err(OFF)
        }
        Err(_) => {
            tracing::warn!("insight engine did not answer in time");
            Err(OFF)
        }
    }
}

/// Zone names by id, for showing people areas they recognise.
async fn area_names(state: &AppState) -> Result<HashMap<Uuid, String>, ApiError> {
    let all = zones::list(&state.pool).await?;
    Ok(all.into_iter().map(|z| (z.id.0, z.name)).collect())
}

fn area(names: &HashMap<Uuid, String>, id: Option<Uuid>) -> &str {
    id.and_then(|id| names.get(&id))
        .map_or("Unknown area", String::as_str)
}

/// `GET /shops/{id}/insight/late`: paid orders that should have arrived.
pub async fn late(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
) -> Result<Json<Value>, ApiError> {
    require(&state, shop, user.id, Permission::ViewInsight).await?;
    let live = state.live.as_ref().ok_or(OFF)?;
    let orders = ask(live.late_orders(shop)).await?;
    let names = area_names(&state).await?;
    let now = Utc::now();
    let orders: Vec<Value> = orders
        .iter()
        .map(|o| {
            json!({
                "order_id": o.order_id,
                "area": area(&names, o.zone_id),
                "paid_at": o.paid_at,
                "minutes": (now - o.paid_at).num_minutes(),
            })
        })
        .collect();
    Ok(Json(
        json!({ "late_after_minutes": LATE_AFTER_MINUTES, "orders": orders }),
    ))
}

#[derive(Deserialize)]
pub struct Days {
    from: Option<String>,
    to: Option<String>,
}

impl Days {
    /// Both days included; the last week if nothing was asked for. Days are
    /// India's, whatever the server's own clock is set to.
    fn check(&self, now: DateTime<Utc>) -> Result<(NaiveDate, NaiveDate), ApiError> {
        const BAD: ApiError = ApiError::Unprocessable("invalid_dates");
        let parse = |s: &Option<String>| match s {
            Some(s) => s.parse::<NaiveDate>().map(Some).map_err(|_| BAD),
            None => Ok(None),
        };
        let india = FixedOffset::east_opt(5 * 3600 + 30 * 60).ok_or(ApiError::Internal)?;
        let to = parse(&self.to)?.unwrap_or_else(|| now.with_timezone(&india).date_naive());
        let from = match parse(&self.from)? {
            Some(d) => d,
            None => to - chrono::Duration::days(DEFAULT_DAYS - 1),
        };
        let days = (to - from).num_days() + 1;
        if (1..=MAX_DAYS).contains(&days) {
            Ok((from, to))
        } else {
            Err(BAD)
        }
    }
}

/// `GET /shops/{id}/insight/sales?from=2026-12-01&to=2026-12-07`
pub async fn sales(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    Query(days): Query<Days>,
) -> Result<Json<Value>, ApiError> {
    require(&state, shop, user.id, Permission::ViewInsight).await?;
    let (from, to) = days.check(Utc::now())?;
    let analytics = state.analytics.as_ref().ok_or(OFF)?;
    let r = ask(analytics.report(shop, from, to)).await?;
    let names = area_names(&state).await?;
    let by_area: Vec<Value> = r
        .by_zone
        .iter()
        .map(|z| json!({ "area": area(&names, z.zone_id), "orders": z.orders, "paise": z.paise }))
        .collect();
    Ok(Json(json!({
        "from": from, "to": to,
        "orders": r.totals.orders, "paise": r.totals.paise,
        "by_hour": r.by_hour, "by_area": by_area, "by_product": r.by_product,
    })))
}

/// `GET /admin/insight`: demand and late orders in each area, and how many
/// riders are free. For platform admins.
pub async fn admin(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<Value>, ApiError> {
    if !users::is_admin(&state.pool, user.id).await? {
        return Err(ApiError::AdminOnly);
    }
    let live = state.live.as_ref().ok_or(OFF)?;
    let (demand, late, riders) =
        ask(async { tokio::try_join!(live.demand(), live.late_by_zone(), live.riders()) }).await?;
    let mut names = area_names(&state).await?;
    let hour_ago = Utc::now() - chrono::Duration::hours(1);
    let mut areas: Vec<(Option<Uuid>, String)> =
        names.drain().map(|(id, name)| (Some(id), name)).collect();
    areas.sort_by(|a, b| a.1.cmp(&b.1));
    // Orders from before zones were recorded, or from a deleted zone.
    areas.push((None, "Unknown area".to_owned()));
    let known: Vec<Uuid> = areas.iter().filter_map(|a| a.0).collect();
    let zone = |z: Option<Uuid>| z.filter(|z| known.contains(z));
    let rows: Vec<Value> = areas
        .iter()
        .map(|(id, name)| {
            let last_hour: i64 = demand
                .iter()
                .filter(|d| zone(d.zone_id) == *id && d.since >= hour_ago)
                .map(|d| d.orders)
                .sum();
            let late: i64 = late.iter().filter(|l| zone(l.0) == *id).map(|l| l.1).sum();
            json!({ "area": name, "orders_last_hour": last_hour, "late": late })
        })
        .filter(|row| {
            row["area"] != "Unknown area" || row["orders_last_hour"] != 0 || row["late"] != 0
        })
        .collect();
    Ok(Json(json!({ "areas": rows, "riders": riders })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days(from: Option<&str>, to: Option<&str>) -> Result<(String, String), &'static str> {
        let now = "2026-12-10T19:00:00Z".parse().unwrap(); // 00:30 on the 11th in India
        Days {
            from: from.map(str::to_owned),
            to: to.map(str::to_owned),
        }
        .check(now)
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .map_err(|_| "refused")
    }

    fn ok(a: &str, b: &str) -> Result<(String, String), &'static str> {
        Ok((a.to_owned(), b.to_owned()))
    }

    #[test]
    fn days_are_indias_and_bounded() {
        assert_eq!(days(None, None), ok("2026-12-05", "2026-12-11"));
        assert_eq!(
            days(Some("2026-12-11"), None),
            ok("2026-12-11", "2026-12-11")
        );
        assert_eq!(
            days(None, Some("2026-03-01")),
            ok("2026-02-23", "2026-03-01")
        );
        assert!(days(Some("2026-09-11"), None).is_ok()); // 92 days
        assert_eq!(days(Some("2026-09-10"), None), Err("refused"));
        assert_eq!(days(Some("2026-12-12"), Some("2026-12-11")), Err("refused"));
        assert_eq!(days(Some("yesterday"), None), Err("refused"));
    }
}
