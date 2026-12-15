//! Orders: the customer's view, the shop's view, delivery and cancellation
//! (design §7.2 steps 6–7).

use adapters::pg::orders::{self, Order};
use axum::{Json, extract::State};
use domain::{OrderStatus, Permission};

use crate::{
    error::ApiError,
    extract::{CurrentUser, OrderPath, ShopPath, require},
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

/// `POST /orders/{oid}/cancel`: the customer cancels, until delivery.
pub async fn cancel_mine(
    State(state): State<AppState>,
    user: CurrentUser,
    OrderPath(oid): OrderPath,
) -> Result<Json<Order>, ApiError> {
    let order = my_order(&state, &user, oid).await?;
    Ok(Json(cancel(&state, order, false).await?))
}

/// Cancels an order. Unpaid: just release the stock. Paid: void the held
/// money first (so a delivered order can never be cancelled), then cancel
/// and restock, then refund the payment.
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
            money.ledger.void(order.id).await.map_err(|e| {
                tracing::warn!(error = %e, order = %order.id.0, "void refused");
                conflict()
            })?;
            let cancelled = orders::transition(
                &state.pool,
                order.id,
                &[OrderStatus::Paid],
                OrderStatus::Cancelled,
                None,
            )
            .await?
            .ok_or_else(conflict)?;
            if let Some(pid) = &cancelled.payment_id
                && let Err(e) = money.razorpay.refund(pid, cancelled.total_paise).await
            {
                tracing::error!(error = %e, order = %order.id.0, "refund failed");
                return Err(ApiError::ServiceUnavailable("refund_failed"));
            }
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

/// `POST /shops/{id}/orders/{oid}/deliver`: the held money settles. Until
/// riders arrive in Phase 3, shop staff mark delivery.
pub async fn deliver(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    OrderPath(oid): OrderPath,
) -> Result<Json<Order>, ApiError> {
    require(&state, shop, user.id, Permission::ManageOrders).await?;
    let order = shop_order(&state, shop, oid).await?;
    if order.status != OrderStatus::Paid {
        return Err(ApiError::Conflict("not_paid"));
    }
    money(&state)?.ledger.post(order.id).await?;
    let delivered = orders::transition(
        &state.pool,
        oid,
        &[OrderStatus::Paid],
        OrderStatus::Delivered,
        None,
    )
    .await?
    .ok_or(ApiError::Conflict("not_paid"))?;
    Ok(Json(delivered))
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
