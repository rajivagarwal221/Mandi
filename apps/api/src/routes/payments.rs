//! Confirming Razorpay payments (design §7.2 steps 4–5).
//!
//! Two ways in, both verified: the browser's signed redirect after paying
//! (works on localhost) and the signed webhook (backup, through a tunnel).
//! Either may arrive first, more than once, or after the order was cancelled
//! or expired; `confirm` makes every case safe to repeat.

use adapters::{
    pg::{holds, orders, refunds},
    razorpay::{callback_signature_ok, webhook_signature_ok},
};
use axum::{
    Json,
    body::Bytes,
    extract::{Query, State},
    http::HeaderMap,
    response::Redirect,
};
use domain::{OrderId, OrderStatus, UserId, split_with_promo};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    error::ApiError,
    routes::{cart::PAYMENT_WINDOW_MINUTES, orders::money},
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
        let (link, payment) = (&q.razorpay_payment_link_id, &q.razorpay_payment_id);
        match confirm(&state, money, OrderId(oid), link, payment).await {
            // Razorpay hasn't agreed yet: show the order anyway. The sweep
            // looks for the payment again within a minute.
            Err(ApiError::ServiceUnavailable(_)) => {}
            other => other?,
        }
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
/// A signature only shows that a message came from Razorpay, so first we ask
/// Razorpay whether the money arrived, and how much. Awaiting payment: hold
/// the money in TigerBeetle (deterministic ids, so a retry is a no-op), then
/// move the order to `paid`. If the order ended meanwhile, the money goes back.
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
    if order.payment_id.as_deref() == Some(payment_id) {
        return Ok(());
    }
    let unverified = ApiError::ServiceUnavailable("payment_unverified");
    let captured = match money.razorpay.captured(link_id).await {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, order = %oid.0, "could not check payment");
            return Err(unverified);
        }
    };
    let Some(payment) = captured.iter().find(|p| p.payment_id == payment_id) else {
        tracing::warn!(order = %oid.0, payment_id, "Razorpay has no such payment");
        return Err(unverified);
    };
    if payment.amount < order.total_paise {
        tracing::error!(order = %oid.0, payment_id, paid = payment.amount, "underpaid");
        return Err(unverified);
    }
    if order.status == OrderStatus::AwaitingPayment {
        money.ledger.ensure_accounts(order.shop_id).await?;
        money
            .ledger
            .hold(
                order.id,
                order.shop_id,
                split_with_promo(order.subtotal_paise, order.discount_paise),
            )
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
            remember_payer(state, money, order.customer_id, payment_id).await;
            return Ok(());
        }
    }
    // Already settled one way or another, perhaps a moment ago: look again.
    let now = orders::get(&state.pool, oid)
        .await?
        .ok_or(ApiError::NotFound)?;
    if now.payment_id.as_deref() == Some(payment_id) {
        return Ok(());
    }
    if matches!(now.status, OrderStatus::Cancelled | OrderStatus::Expired) {
        money.ledger.void_if_held(oid).await?;
    }
    // Paid after the order ended, or paid twice: we have no right to it.
    if refunds::queue(&state.pool, oid, payment_id, payment.amount).await? {
        tracing::info!(order = %oid.0, payment_id, "extra payment will be refunded");
        send_refunds(state, money).await;
    }
    Ok(())
}

/// Tells the fraud graph which UPI id paid (as a hash). The order is already
/// paid, so a failure here is only logged.
async fn remember_payer(state: &AppState, money: &Money, customer: UserId, payment_id: &str) {
    let Some(fraud) = &state.fraud else { return };
    let noted = async {
        if let Some(upi) = money.razorpay.upi_id(payment_id).await? {
            holds::link(&state.pool, customer, &[fraud.upi(&upi)]).await?;
        }
        anyhow::Ok(())
    };
    if let Err(e) = noted.await {
        tracing::warn!(error = %e, payment_id, "could not note who paid");
    }
}

/// Sends every refund that is due. Whatever fails stays noted for later.
pub(crate) async fn send_refunds(state: &AppState, money: &Money) {
    let due = match refunds::take_due(&state.pool).await {
        Ok(due) => due,
        Err(e) => return tracing::warn!(error = %e, "could not read refunds"),
    };
    for r in due {
        if let Err(e) = send_refund(state, money, &r).await {
            tracing::error!(error = %e, payment_id = r.payment_id, "refund failed; will retry");
        }
    }
}

async fn send_refund(state: &AppState, money: &Money, r: &refunds::Refund) -> anyhow::Result<()> {
    // An earlier try may have gone through without us hearing back.
    if money.razorpay.refunded(&r.payment_id).await? < r.amount_paise {
        money.razorpay.refund(&r.payment_id, r.amount_paise).await?;
    }
    refunds::mark_done(&state.pool, &r.payment_id).await?;
    Ok(())
}

/// Run every minute. Finds payments nobody told us about (the customer closed
/// the tab, the webhook never came), then expires orders unpaid for 30 minutes
/// and gives their stock back, then sends refunds that are due.
pub async fn sweep_payments(state: &AppState) {
    if let Some(money) = &state.money {
        match orders::take_unconfirmed(&state.pool).await {
            Ok(orders) => {
                for (oid, link) in orders {
                    if let Err(e) = look_for_payment(state, money, oid, &link).await {
                        tracing::warn!(error = ?e, order = %oid.0, "could not check for a payment");
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "payment sweep failed"),
        }
    }
    match orders::expire_older_than(&state.pool, PAYMENT_WINDOW_MINUTES as i32).await {
        Ok(expired) if !expired.is_empty() => {
            tracing::info!(count = expired.len(), "expired unpaid orders");
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, "order expiry sweep failed"),
    }
    if let Some(money) = &state.money {
        send_refunds(state, money).await;
    }
}

async fn look_for_payment(
    state: &AppState,
    money: &Money,
    oid: OrderId,
    link: &str,
) -> Result<(), ApiError> {
    for p in money.razorpay.captured(link).await? {
        confirm(state, money, oid, link, &p.payment_id).await?;
    }
    Ok(())
}
