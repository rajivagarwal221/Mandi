//! Orders: the customer's view, the shop's view, delivery and cancellation
//! (design §7.2 steps 6–7).

use adapters::{
    pg::{
        deliveries,
        orders::{self, Order},
        ratings, shops, zones,
    },
    positions::LastSeen,
};
use axum::{Json, extract::State};
use chrono::Utc;
use domain::{DeliveryStatus, DropOff, LatLon, OrderStatus, Permission};
use serde::{Deserialize, Serialize};

use crate::{
    error::ApiError,
    extract::{ApiJson, CurrentUser, OrderPath, ShopPath, require},
    routes::payments::send_refunds,
    state::{AppState, Money},
};

pub(crate) fn money(state: &AppState) -> Result<&Money, ApiError> {
    state
        .money
        .as_ref()
        .ok_or(ApiError::ServiceUnavailable("money_unavailable"))
}

/// `GET /orders`: my orders, newest first.
pub async fn mine(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<Vec<Order>>, ApiError> {
    Ok(Json(orders::list_for_customer(&state.pool, user.id).await?))
}

async fn my_order(
    state: &AppState,
    user: &CurrentUser,
    oid: domain::OrderId,
) -> Result<Order, ApiError> {
    orders::get(&state.pool, oid)
        .await?
        .filter(|o| o.customer_id == user.id)
        .ok_or(ApiError::NotFound)
}

/// `GET /orders/{oid}`: one of my orders; anyone else's is 404.
pub async fn get(
    State(state): State<AppState>,
    user: CurrentUser,
    OrderPath(oid): OrderPath,
) -> Result<Json<Order>, ApiError> {
    Ok(Json(my_order(&state, &user, oid).await?))
}

#[derive(Deserialize)]
pub struct RatingBody {
    stars: i16,
}

/// `GET /orders/{oid}/rating`: the stars I gave this order's shop, if any.
pub async fn my_rating(
    State(state): State<AppState>,
    user: CurrentUser,
    OrderPath(oid): OrderPath,
) -> Result<Json<serde_json::Value>, ApiError> {
    my_order(&state, &user, oid).await?;
    let stars = ratings::for_order(&state.pool, oid, user.id).await?;
    Ok(Json(serde_json::json!({ "stars": stars })))
}

/// `PUT /orders/{oid}/rating`: rate the shop, 1 to 5 stars, once the order
/// has been delivered. Sending again changes the stars.
pub async fn rate(
    State(state): State<AppState>,
    user: CurrentUser,
    OrderPath(oid): OrderPath,
    ApiJson(body): ApiJson<RatingBody>,
) -> Result<axum::http::StatusCode, ApiError> {
    if !(1..=5).contains(&body.stars) {
        return Err(ApiError::Unprocessable("invalid_stars"));
    }
    let order = my_order(&state, &user, oid).await?;
    if order.status != OrderStatus::Delivered {
        return Err(ApiError::Conflict("not_delivered"));
    }
    if !ratings::rate(&state.pool, oid, user.id, body.stars).await? {
        // Delivered a moment ago and then changed; say it plainly.
        return Err(ApiError::Conflict("not_delivered"));
    }
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct CodeBody {
    #[serde(default)]
    pub code: String,
}

/// Whoever hands an order over must give the code its customer read out:
/// proof that it reached them. Five wrong tries lock it for 15 minutes.
pub(crate) async fn check_code(
    state: &AppState,
    oid: domain::OrderId,
    given: &str,
) -> Result<(), ApiError> {
    let Some(code) = orders::delivery_code(&state.pool, oid).await? else {
        return Ok(()); // placed before codes existed
    };
    let key = format!("delivery-code:{}", oid.0);
    if !state.limiter.attempt(&key).await? {
        return Err(ApiError::Conflict("code_locked"));
    }
    if given.trim() != code {
        return Err(ApiError::Unprocessable("wrong_code"));
    }
    state.limiter.clear(&key).await?;
    Ok(())
}

#[derive(Serialize)]
pub struct Tracking {
    status: OrderStatus,
    /// For the customer to read to whoever brings the order.
    code: Option<String>,
    /// `None` if the order isn't waiting for, or with, a rider.
    delivery: Option<DeliveryStatus>,
    /// The rider's name, once they have accepted.
    rider: Option<String>,
    /// Where the rider is, only while they are on this order.
    position: Option<LastSeen>,
    /// Where they have been since accepting, oldest first.
    route: Vec<LatLon>,
    shop: Option<LatLon>,
    drop_off: Option<DropOff>,
    /// Corners of the delivery zone, for drawing the map.
    zone: Vec<LatLon>,
}

/// `GET /orders/{oid}/tracking`: what the customer's map shows. The page asks
/// again every few seconds.
pub async fn tracking(
    State(state): State<AppState>,
    user: CurrentUser,
    OrderPath(oid): OrderPath,
) -> Result<Json<Tracking>, ApiError> {
    let order = my_order(&state, &user, oid).await?;
    let delivery = deliveries::get(&state.pool, oid).await?;
    let mut out = Tracking {
        status: order.status,
        code: match order.status {
            OrderStatus::Paid | OrderStatus::OutForDelivery => {
                orders::delivery_code(&state.pool, oid).await?
            }
            _ => None,
        },
        delivery: delivery.as_ref().map(|d| d.status),
        rider: None,
        position: None,
        route: Vec::new(),
        shop: shops::location(&state.pool, order.shop_id).await?,
        drop_off: order.drop_off,
        zone: zones::ring_for_order(&state.pool, oid).await?,
    };
    if let Some(d) = delivery
        && (d.status.shares_position() || d.status == DeliveryStatus::Delivered)
        && let (Some(rider), Some(from)) = (d.rider_id, d.accepted_at)
    {
        out.rider = d.rider_name;
        if d.status.shares_position() {
            out.position = state.positions.get(rider).await?;
        }
        if let Some(tracks) = &state.tracks {
            let to = d.delivered_at.unwrap_or_else(Utc::now);
            // The map is still useful without the trail behind the rider.
            out.route = tracks.route(rider, from, to).await.unwrap_or_else(|e| {
                tracing::warn!(error = %e, "could not read route");
                Vec::new()
            });
        }
    }
    Ok(Json(out))
}

/// `POST /orders/{oid}/cancel`: the customer cancels, until a rider
/// has collected it.
pub async fn cancel_mine(
    State(state): State<AppState>,
    user: CurrentUser,
    OrderPath(oid): OrderPath,
) -> Result<Json<Order>, ApiError> {
    let order = my_order(&state, &user, oid).await?;
    Ok(Json(cancel(&state, order, false).await?))
}

/// Cancels an order. Unpaid: just release the stock. Paid: void the held
/// money while the order is locked (so a pickup or delivery can't slip in
/// between), cancel and restock, then refund the payment.
async fn cancel(state: &AppState, order: Order, by_staff: bool) -> Result<Order, ApiError> {
    if !order.status.can_cancel(by_staff) {
        return Err(ApiError::Conflict("cannot_cancel"));
    }
    let conflict = || ApiError::Conflict("cannot_cancel");
    match order.status {
        OrderStatus::AwaitingPayment => orders::transition(
            &state.pool,
            order.id,
            &[OrderStatus::AwaitingPayment],
            OrderStatus::Cancelled,
            None,
        )
        .await?
        .ok_or_else(conflict),
        _ => {
            let money = money(state)?;
            let pending = orders::start_transition(
                &state.pool,
                order.id,
                &[OrderStatus::Paid],
                OrderStatus::Cancelled,
            )
            .await?
            .ok_or_else(conflict)?;
            money.ledger.void(order.id).await.map_err(|e| {
                tracing::warn!(error = %e, order = %order.id.0, "void refused");
                conflict()
            })?;
            let cancelled = pending.commit().await?;
            // The refund was noted with the cancellation. If Razorpay is down,
            // the sweep keeps trying.
            send_refunds(state, money).await;
            Ok(cancelled)
        }
    }
}

async fn shop_order(
    state: &AppState,
    shop: domain::ShopId,
    oid: domain::OrderId,
) -> Result<Order, ApiError> {
    orders::get(&state.pool, oid)
        .await?
        .filter(|o| o.shop_id == shop)
        .ok_or(ApiError::NotFound)
}

/// `GET /shops/{id}/orders`: the shop's orders, newest first.
pub async fn for_shop(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
) -> Result<Json<Vec<Order>>, ApiError> {
    require(&state, shop, user.id, Permission::ManageOrders).await?;
    Ok(Json(orders::list_for_shop(&state.pool, shop).await?))
}

/// `POST /shops/{id}/orders/{oid}/deliver`: the shop delivered the order
/// itself, which it may do until a rider accepts it. The held money settles.
pub async fn deliver(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    OrderPath(oid): OrderPath,
    ApiJson(body): ApiJson<CodeBody>,
) -> Result<Json<Order>, ApiError> {
    require(&state, shop, user.id, Permission::ManageOrders).await?;
    let order = shop_order(&state, shop, oid).await?;
    match order.status {
        OrderStatus::Paid => {}
        OrderStatus::OutForDelivery => return Err(ApiError::Conflict("rider_assigned")),
        _ => return Err(ApiError::Conflict("not_paid")),
    }
    let delivery = deliveries::get(&state.pool, oid).await?;
    if delivery.is_some_and(|d| d.status == DeliveryStatus::Assigned) {
        return Err(ApiError::Conflict("rider_assigned"));
    }
    check_code(&state, oid, &body.code).await?;
    let ledger = &money(&state)?.ledger;
    let pending = deliveries::start_self_deliver(&state.pool, oid)
        .await?
        .ok_or(ApiError::Conflict("not_paid"))?;
    ledger.post(oid).await?;
    Ok(Json(pending.commit().await?))
}

/// `POST /shops/{id}/orders/{oid}/cancel`: staff cancel a paid order.
pub async fn cancel_for_shop(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    OrderPath(oid): OrderPath,
) -> Result<Json<Order>, ApiError> {
    require(&state, shop, user.id, Permission::ManageOrders).await?;
    let order = shop_order(&state, shop, oid).await?;
    Ok(Json(cancel(&state, order, true).await?))
}

/// `GET /shops/{id}/ledger`: what the shop is owed, held and settled.
pub async fn ledger(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
) -> Result<Json<adapters::ledger::Balance>, ApiError> {
    require(&state, shop, user.id, Permission::ManageOrders).await?;
    Ok(Json(money(&state)?.ledger.shop_balance(shop).await?))
}
