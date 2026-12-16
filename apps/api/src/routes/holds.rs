//! Mandi's admins decide on held orders and flag accounts (design §5, §7.6).

use adapters::pg::{
    holds::{self, Flag, Held},
    orders::Order,
    users,
};
use axum::{Json, extract::State, http::StatusCode};
use chrono::Utc;
use domain::Email;
use serde::Deserialize;

use crate::{
    error::ApiError,
    extract::{AccountPath, ApiJson, CurrentUser, OrderPath, require_admin},
    routes::{cart::open_payment_page, orders::money},
    state::AppState,
};

/// `GET /admin/holds`: orders waiting for a decision, longest wait first.
pub async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<Vec<Held>>, ApiError> {
    require_admin(&state, user.id).await?;
    Ok(Json(holds::waiting(&state.pool).await?))
}

/// `POST /admin/holds/{oid}/approve`: lets the customer pay. They get the
/// full 30 minutes from now. If the payment page can't be opened, the order
/// stays held.
pub async fn approve(
    State(state): State<AppState>,
    user: CurrentUser,
    OrderPath(oid): OrderPath,
) -> Result<Json<Order>, ApiError> {
    require_admin(&state, user.id).await?;
    let money = money(&state)?;
    let pending = holds::start_approval(&state.pool, oid, user.id)
        .await?
        .ok_or(ApiError::Conflict("not_held"))?;
    let link = open_payment_page(money, pending.order(), Utc::now())
        .await
        .map_err(|e| {
            tracing::error!(error = %e, order = %oid.0, "could not create payment link");
            ApiError::ServiceUnavailable("money_unavailable")
        })?;
    let order = holds::finish_approval(pending, &link.id, &link.short_url).await?;
    Ok(Json(order))
}

/// `POST /admin/holds/{oid}/reject`: cancels the order and restocks. Nothing
/// was paid, so there is nothing to refund.
pub async fn reject(
    State(state): State<AppState>,
    user: CurrentUser,
    OrderPath(oid): OrderPath,
) -> Result<Json<Order>, ApiError> {
    require_admin(&state, user.id).await?;
    holds::reject(&state.pool, oid, user.id)
        .await?
        .map(Json)
        .ok_or(ApiError::Conflict("not_held"))
}

/// `GET /admin/flags`
pub async fn flags(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<Vec<Flag>>, ApiError> {
    require_admin(&state, user.id).await?;
    Ok(Json(holds::flags(&state.pool).await?))
}

#[derive(Deserialize)]
pub struct FlagBody {
    email: String,
    reason: String,
}

/// `POST /admin/flags`: this account's orders, and big orders by accounts
/// linked to it, are held from now on.
pub async fn flag(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(body): ApiJson<FlagBody>,
) -> Result<StatusCode, ApiError> {
    require_admin(&state, user.id).await?;
    let reason = body.reason.trim();
    if reason.is_empty() || reason.chars().count() > 200 {
        return Err(ApiError::Unprocessable("invalid_reason"));
    }
    let email = Email::parse(&body.email).map_err(|_| ApiError::Unprocessable("no_such_user"))?;
    let who = users::find_by_email(&state.pool, &email)
        .await?
        .ok_or(ApiError::Unprocessable("no_such_user"))?;
    holds::flag(&state.pool, who.id, reason, user.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /admin/flags/{uid}`
pub async fn unflag(
    State(state): State<AppState>,
    user: CurrentUser,
    AccountPath(who): AccountPath,
) -> Result<StatusCode, ApiError> {
    require_admin(&state, user.id).await?;
    if holds::unflag(&state.pool, who).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound)
    }
}
