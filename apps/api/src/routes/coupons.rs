//! Coupons: Mandi's admins make them, customers use each once, and Mandi
//! pays the discount out of its commission. The shop and rider are paid in full.

use adapters::pg::coupons::{self, Listed};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Duration, Utc};
use domain::{Coupon, CouponCode, Refusal, UserId};
use serde::Deserialize;

use crate::{
    error::ApiError,
    extract::{ApiJson, CurrentUser, require_admin},
    state::AppState,
};

/// Checks a code a customer typed against their cart, on the server: the
/// code, the coupon's dates and switch, their earlier orders, and the
/// minimum. Returns the paise off, which Mandi pays.
pub(crate) async fn price(
    state: &AppState,
    customer: UserId,
    raw: &str,
    subtotal: i64,
) -> Result<(CouponCode, i64), ApiError> {
    let unknown = ApiError::Unprocessable("coupon_unknown");
    let code = CouponCode::new(raw).map_err(|_| ApiError::Unprocessable("coupon_unknown"))?;
    let coupon = coupons::usable(&state.pool, &code, Utc::now())
        .await?
        .ok_or(unknown)?;
    if coupons::used_by(&state.pool, &code, customer).await? {
        return Err(ApiError::Conflict("coupon_used"));
    }
    let off = coupon.discount(subtotal).map_err(|r| match r {
        Refusal::BelowMinimum => ApiError::Unprocessable("coupon_min_order"),
    })?;
    Ok((code, off))
}

/// `GET /coupons`: the offers running now, for the cart page.
pub async fn running(
    State(state): State<AppState>,
    _user: CurrentUser,
) -> Result<Json<Vec<Listed>>, ApiError> {
    Ok(Json(coupons::running(&state.pool, Utc::now()).await?))
}

/// `GET /admin/coupons`: every coupon, with how often each was used.
pub async fn all(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<Vec<Listed>>, ApiError> {
    require_admin(&state, user.id).await?;
    Ok(Json(coupons::all(&state.pool).await?))
}

#[derive(Deserialize)]
pub struct NewCoupon {
    code: String,
    #[serde(default)]
    percent_off: i16,
    #[serde(default)]
    max_off_paise: i64,
    #[serde(default)]
    min_subtotal_paise: i64,
    #[serde(default)]
    free_delivery: bool,
    ends_at: DateTime<Utc>,
}

/// `POST /admin/coupons`: a new coupon, running until `ends_at` (at most a
/// year away).
pub async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(body): ApiJson<NewCoupon>,
) -> Result<StatusCode, ApiError> {
    require_admin(&state, user.id).await?;
    let invalid = || ApiError::Unprocessable("invalid_coupon");
    let now = Utc::now();
    if body.ends_at <= now || body.ends_at > now + Duration::days(366) {
        return Err(invalid());
    }
    let code = CouponCode::new(&body.code).map_err(|_| invalid())?;
    let coupon = Coupon::new(
        code,
        body.percent_off,
        body.max_off_paise,
        body.min_subtotal_paise,
        body.free_delivery,
    )
    .map_err(|_| invalid())?;
    coupons::create(&state.pool, &coupon, body.ends_at, user.id).await?;
    Ok(StatusCode::CREATED)
}

#[derive(Deserialize)]
pub struct ActiveBody {
    active: bool,
}

/// `PUT /admin/coupons/{code}/active`: switches a coupon on or off. Orders
/// already placed with it keep their discount.
pub async fn set_active(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(raw): Path<String>,
    ApiJson(body): ApiJson<ActiveBody>,
) -> Result<StatusCode, ApiError> {
    require_admin(&state, user.id).await?;
    let code = CouponCode::new(&raw).map_err(|_| ApiError::NotFound)?;
    if coupons::set_active(&state.pool, &code, body.active).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound)
    }
}
