//! Confirming Razorpay payments (design §7.2 steps 4–5).
//!
//! Two ways in, both verified: the browser's signed redirect after paying
//! (works on localhost) and the signed webhook (backup, through a tunnel).
//! Either may arrive first, more than once, or after the order was cancelled
//! or expired; `confirm` makes every case safe to repeat.

use adapters::{
    pg::orders::{self, Order},
    razorpay::{callback_signature_ok, webhook_signature_ok},
};
use axum::{
    Json,
    body::Bytes,
    extract::{Query, State},
    http::HeaderMap,
    response::Redirect,
};
use domain::{OrderId, OrderStatus, split};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    error::ApiError,
    routes::orders::money,
    state::{AppState, Money},
};

#[derive(Deserialize)]
pub struct CallbackQuery {
    razorpay_payment_id: String,
    razorpay_payment_link_id: String,
    razorpay_payment_link_reference_id: String,
    razorpay_payment_link_status: String,
    razorpay_signature: String,
}

/// `GET /payments/razorpay/callback`: Razorpay sends the browser here after
/// paying. The signature, not the session, is what we trust.
pub async fn callback(
    State(state): State<AppState>,
    Query(q): Query<CallbackQuery>,
) -> Result<Redirect, ApiError> {
    let money = money(&state)?;
    if !callback_signature_ok(
        &money.key_secret,
        &q.razorpay_payment_link_id,
        &q.razorpay_payment_link_reference_id,
        &q.razorpay_payment_link_status,
        &q.razorpay_payment_id,
        &q.razorpay_signature,
    ) {
        return Err(ApiError::BadRequest("bad_signature"));
    }
    let oid = Uuid::parse_str(&q.razorpay_payment_link_reference_id)
        .map_err(|_| ApiError::BadRequest("bad_id"))?;
    if q.razorpay_payment_link_status == "paid" {
        confirm(
            &state,
            money,
            OrderId(oid),
            &q.razorpay_payment_link_id,
            &q.razorpay_payment_id,
        )
        .await?;
    }
    Ok(Redirect::to(&format!("/orders/{oid}")))
}

/// `POST /webhooks/razorpay`: `payment_link.paid`, signed over the raw body.
pub async fn webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let money = money(&state)?;
    let signature = headers
        .get("x-razorpay-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if money.webhook_secret.is_empty()
        || !webhook_signature_ok(&money.webhook_secret, &body, signature)
    {
        return Err(ApiError::BadRequest("bad_signature"));
    }
    let event: Value =
        serde_json::from_slice(&body).map_err(|_| ApiError::Unprocessable("invalid_body"))?;
    if event["event"] == "payment_link.paid" {
        let payload = &event["payload"];
        let (Some(link), Some(reference), Some(payment)) = (
            payload["payment_link"]["entity"]["id"].as_str(),
            payload["payment_link"]["entity"]["reference_id"].as_str(),
            payload["payment"]["entity"]["id"].as_str(),
        ) else {
            return Err(ApiError::Unprocessable("invalid_body"));
        };
        let oid = Uuid::parse_str(reference).map_err(|_| ApiError::BadRequest("bad_id"))?;
        confirm(&state, money, OrderId(oid), link, payment).await?;
    }
    Ok(Json(json!({ "ok": true })))
}

/// Records a payment for an order exactly once.
///
/// Awaiting payment: hold the money in TigerBeetle first (deterministic ids,
/// so a retry is a no-op), then move the order to `paid`. If the order was
/// cancelled or expired meanwhile, the money goes back.
async fn confirm(
    state: &AppState,
    money: &Money,
    oid: OrderId,
    link_id: &str,
    payment_id: &str,
) -> Result<(), ApiError> {
    let order = orders::get(&state.pool, oid)
        .await?
        .filter(|o| o.payment_link_id.as_deref() == Some(link_id))
        .ok_or(ApiError::NotFound)?;
    if order.status != OrderStatus::AwaitingPayment {
        return after_the_fact(state, money, order, payment_id).await;
    }
    money.ledger.ensure_accounts(order.shop_id).await?;
    money
        .ledger
        .hold(order.id, order.shop_id, split(order.subtotal_paise))
        .await?;
    let paid = orders::transition(
        &state.pool,
        oid,
        &[OrderStatus::AwaitingPayment],
        OrderStatus::Paid,
        Some(payment_id),
    )
    .await?;
    if paid.is_some() {
        return Ok(());
    }
    // Lost a race (cancelled, expired, or confirmed by the other path): look again.
    let now = orders::get(&state.pool, oid)
        .await?
        .ok_or(ApiError::NotFound)?;
    after_the_fact(state, money, now, payment_id).await
}

/// A payment for an order that is no longer awaiting payment.
async fn after_the_fact(
    state: &AppState,
    money: &Money,
    order: Order,
    payment_id: &str,
) -> Result<(), ApiError> {
    let already_ours = order.payment_id.as_deref() == Some(payment_id);
    match order.status {
        // The same payment again (callback + webhook, or a replay): done.
        _ if already_ours => Ok(()),
        OrderStatus::Cancelled | OrderStatus::Expired => {
            // Paid after the order ended: never keep the money. Recorded first,
            // so however often Razorpay repeats this, we refund once.
            if orders::record_late_payment(&state.pool, order.id, payment_id).await? {
                money.ledger.void_if_held(order.id).await?;
                money.razorpay.refund(payment_id, order.total_paise).await.map_err(|e| {
                    tracing::error!(error = %e, order = %order.id.0, "late-payment refund failed");
                    ApiError::ServiceUnavailable("refund_failed")
                })?;
                tracing::info!(order = %order.id.0, payment_id, "late payment refunded");
            }
            Ok(())
        }
        _ => {
            // A second, different payment for an order already paid: leave it
            // for a person to look at rather than refund automatically.
            tracing::error!(order = %order.id.0, payment_id, "second payment for a paid order");
            Ok(())
        }
    }
}

/// Expires orders unpaid for 30 minutes and gives their stock back. The API
/// runs this every minute.
pub async fn sweep_expired(pool: &sqlx::PgPool) {
    match orders::expire_older_than(pool, crate::routes::cart::PAYMENT_WINDOW_MINUTES as i32).await
    {
        Ok(expired) if !expired.is_empty() => {
            tracing::info!(count = expired.len(), "expired unpaid orders");
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "order expiry sweep failed"),
    }
}
