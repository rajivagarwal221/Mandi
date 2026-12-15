//! A rider's side of delivery: shifts, GPS, and working through one order at
//! a time (design §7.3). Every step is safe to send twice, because a phone
//! often loses the reply.

use adapters::pg::{
    deliveries::{self, Job},
    riders,
};
use axum::{Json, extract::State};
use chrono::{DateTime, Duration, Utc};
use domain::{
    DELIVERY_FEE_PAISE, DeliveryStatus, DropOff, LatLon, OFFER_SECS, OrderId, Ping, UserId,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    error::ApiError,
    extract::{ApiJson, CurrentUser, OrderPath},
    routes::orders::{CodeBody, check_code, money},
    state::AppState,
};

const MAX_PINGS: usize = 500;

#[derive(Serialize)]
pub struct JobOut {
    order_id: OrderId,
    status: DeliveryStatus,
    shop_name: String,
    shop: LatLon,
    /// Straight-line distance from the shop to the customer.
    trip_m: f64,
    fee_paise: i64,
    /// The customer's address, once the rider has accepted.
    drop_off: Option<DropOff>,
    /// Seconds left to answer, while this is only an offer.
    answer_within_secs: Option<i64>,
}

#[derive(Serialize)]
pub struct RiderOut {
    name: String,
    on_duty: bool,
    /// What the rider has earned so far; `None` while payments are offline.
    earned_paise: Option<i64>,
    job: Option<JobOut>,
}

fn job_out(job: Job, now: DateTime<Utc>) -> JobOut {
    let offered = job.status == DeliveryStatus::Offered;
    let left = |at: DateTime<Utc>| (i64::from(OFFER_SECS) - (now - at).num_seconds()).max(0);
    JobOut {
        order_id: job.order_id,
        status: job.status,
        shop_name: job.shop_name,
        shop: job.shop,
        trip_m: job.shop.distance_m(job.drop),
        fee_paise: job.fee_paise,
        answer_within_secs: job.offered_at.filter(|_| offered).map(left),
        drop_off: (!offered).then_some(DropOff {
            address: job.drop_address,
            at: job.drop,
        }),
    }
}

async fn rider_out(state: &AppState, user: UserId) -> Result<Json<RiderOut>, ApiError> {
    let rider = riders::get(&state.pool, user)
        .await?
        .ok_or(ApiError::NotFound)?;
    let earned_paise = match &state.money {
        Some(m) => m
            .ledger
            .rider_earnings(user)
            .await
            .inspect_err(|e| tracing::warn!(error = %e, "could not read rider earnings"))
            .ok(),
        None => None,
    };
    let job = deliveries::active_for(&state.pool, user).await?;
    Ok(Json(RiderOut {
        name: rider.name,
        on_duty: rider.on_duty,
        earned_paise,
        job: job.map(|j| job_out(j, Utc::now())),
    }))
}

/// `GET /riders/me`; 404 if this user hasn't signed up as a rider.
pub async fn me(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<RiderOut>, ApiError> {
    rider_out(&state, user.id).await
}

#[derive(Deserialize)]
pub struct RiderBody {
    name: String,
}

/// `POST /riders/me`: sign up as a rider, or change the name customers see.
pub async fn register(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(body): ApiJson<RiderBody>,
) -> Result<Json<RiderOut>, ApiError> {
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(ApiError::Unprocessable("invalid_rider_name"));
    }
    riders::register(&state.pool, user.id, name).await?;
    rider_out(&state, user.id).await
}

#[derive(Deserialize)]
pub struct DutyBody {
    on: bool,
}

/// `PUT /riders/me/duty`: start or end a shift.
pub async fn set_duty(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(body): ApiJson<DutyBody>,
) -> Result<Json<RiderOut>, ApiError> {
    riders::set_duty(&state.pool, user.id, body.on).await?;
    if !body.on {
        state.positions.remove(user.id).await?;
    }
    rider_out(&state, user.id).await
}

#[derive(Deserialize)]
pub struct PingsBody {
    pings: Vec<Ping>,
}

/// `POST /riders/me/pings`: a batch of GPS readings, possibly hours old if
/// the phone was offline. Impossible ones are skipped, so one bad reading
/// can't block the phone's queue. The phone may delete them all on 200.
pub async fn pings(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(body): ApiJson<PingsBody>,
) -> Result<Json<Value>, ApiError> {
    let rider = riders::get(&state.pool, user.id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if body.pings.len() > MAX_PINGS {
        return Err(ApiError::Unprocessable("too_many_pings"));
    }
    let now = Utc::now();
    let fixes: Vec<_> = body
        .pings
        .iter()
        .filter_map(|p| p.usable(now).map(|at| (p.at, at, p.accuracy_m)))
        .collect();
    // Live position first: it must keep working while QuestDB is down.
    if rider.on_duty
        && let Some((seen_at, at, _)) = fixes.iter().max_by_key(|f| f.0)
    {
        state.positions.update(user.id, *at, *seen_at).await?;
    }
    let tracks = state
        .tracks
        .as_ref()
        .ok_or(ApiError::ServiceUnavailable("tracking_unavailable"))?;
    tracks.append(user.id, &fixes).await.map_err(|e| {
        tracing::error!(error = %e, "could not store pings");
        ApiError::ServiceUnavailable("tracking_unavailable")
    })?;
    Ok(Json(json!({ "stored": fixes.len() })))
}

/// Why a step was refused. `Ok` if it had in fact already been done (this is
/// a resend). An order never offered to this rider is 404.
async fn refused(
    state: &AppState,
    oid: OrderId,
    rider: UserId,
    already: &[DeliveryStatus],
) -> Result<(), ApiError> {
    let d = deliveries::get(&state.pool, oid)
        .await?
        .ok_or(ApiError::NotFound)?;
    if d.rider_id != Some(rider) {
        return Err(if deliveries::was_offered(&state.pool, oid, rider).await? {
            ApiError::Conflict("offer_gone")
        } else {
            ApiError::NotFound
        });
    }
    if already.contains(&d.status) {
        return Ok(());
    }
    Err(ApiError::Conflict(match d.status {
        DeliveryStatus::Offered => "not_accepted",
        DeliveryStatus::Assigned => "not_picked_up",
        DeliveryStatus::PickedUp | DeliveryStatus::Delivered => "already_picked_up",
        DeliveryStatus::Cancelled | DeliveryStatus::Searching => "order_cancelled",
    }))
}

/// `POST /deliveries/{oid}/accept`
pub async fn accept(
    State(state): State<AppState>,
    user: CurrentUser,
    OrderPath(oid): OrderPath,
) -> Result<Json<RiderOut>, ApiError> {
    use DeliveryStatus::*;
    if !deliveries::accept(&state.pool, oid, user.id).await? {
        refused(&state, oid, user.id, &[Assigned, PickedUp, Delivered]).await?;
    }
    rider_out(&state, user.id).await
}

/// `POST /deliveries/{oid}/decline`: say no to an offer, or hand an accepted
/// order back before collecting it.
pub async fn decline(
    State(state): State<AppState>,
    user: CurrentUser,
    OrderPath(oid): OrderPath,
) -> Result<Json<RiderOut>, ApiError> {
    if !deliveries::release(&state.pool, oid, user.id).await? {
        match refused(&state, oid, user.id, &[DeliveryStatus::Cancelled]).await {
            // It already went back: exactly what the rider wanted.
            Ok(()) | Err(ApiError::Conflict("offer_gone")) => {}
            Err(e) => return Err(e),
        }
    }
    rider_out(&state, user.id).await
}

/// How close counts as being at the shop; phone GPS is often 50 m out in town.
const AT_SHOP_M: f64 = 300.0;

/// `POST /deliveries/{oid}/pickup`: the rider has the order in hand. Their GPS
/// must agree that they are at the shop.
pub async fn pickup(
    State(state): State<AppState>,
    user: CurrentUser,
    OrderPath(oid): OrderPath,
) -> Result<Json<RiderOut>, ApiError> {
    use DeliveryStatus::*;
    if let Some(job) = deliveries::active_for(&state.pool, user.id).await?
        && job.order_id == oid
        && job.status == Assigned
    {
        let last = state.positions.get(user.id).await?;
        let there = last.is_some_and(|l| {
            Utc::now() - l.seen_at < Duration::minutes(2) && l.at.distance_m(job.shop) <= AT_SHOP_M
        });
        if !there {
            return Err(ApiError::Conflict("not_at_shop"));
        }
    }
    let picked = deliveries::pickup(&state.pool, oid, user.id).await?;
    if picked.is_none() {
        refused(&state, oid, user.id, &[PickedUp, Delivered]).await?;
    }
    rider_out(&state, user.id).await
}

/// `POST /deliveries/{oid}/deliver` with the customer's `{code}`: they have
/// it. The held money settles and the rider is paid, then the order is marked delivered. If
/// anything fails in between, sending this again finishes the job.
pub async fn deliver(
    State(state): State<AppState>,
    user: CurrentUser,
    OrderPath(oid): OrderPath,
    ApiJson(body): ApiJson<CodeBody>,
) -> Result<Json<RiderOut>, ApiError> {
    let d = deliveries::get(&state.pool, oid).await?;
    if d.is_some_and(|d| d.rider_id == Some(user.id) && d.status == DeliveryStatus::PickedUp) {
        check_code(&state, oid, &body.code).await?;
    }
    match deliveries::start_deliver(&state.pool, oid, user.id).await? {
        Some(pending) => {
            let ledger = &money(&state)?.ledger;
            ledger.post(oid).await?;
            ledger.pay_rider(oid, user.id, DELIVERY_FEE_PAISE).await?;
            pending.commit().await?;
        }
        None => refused(&state, oid, user.id, &[DeliveryStatus::Delivered]).await?,
    }
    rider_out(&state, user.id).await
}

/// How far from a shop we look for riders.
const SEARCH_RADIUS_M: f64 = 10_000.0;

/// A rider who accepted but hasn't collected the order loses it after this
/// long without a word from their phone.
const SILENT_MINUTES: i32 = 5;

/// One pass of the dispatcher: takes back unanswered offers, and orders from
/// riders who have gone silent, then offers each
/// waiting order to the nearest free rider in its zone. Returns the number of
/// new offers. Safe to run in several places at once.
pub async fn dispatch_once(state: &AppState) -> anyhow::Result<usize> {
    deliveries::lapse_offers(&state.pool, OFFER_SECS).await?;
    for (order, rider) in deliveries::uncollected(&state.pool, SILENT_MINUTES).await? {
        let last = state.positions.get(rider).await?;
        let silent =
            last.is_none_or(|l| Utc::now() - l.seen_at > Duration::minutes(SILENT_MINUTES.into()));
        if silent && deliveries::release(&state.pool, order, rider).await? {
            tracing::warn!(order = %order.0, rider = %rider.0, "rider went silent; looking for another");
        }
    }
    let mut offers = 0;
    for (order, shop) in deliveries::searching(&state.pool).await? {
        let near = state
            .positions
            .nearby(shop, SEARCH_RADIUS_M, Utc::now())
            .await?;
        for rider in deliveries::eligible(&state.pool, order, &near).await? {
            if deliveries::offer(&state.pool, order, rider).await? {
                tracing::info!(order = %order.0, rider = %rider.0, "order offered");
                offers += 1;
                break;
            }
        }
    }
    Ok(offers)
}
