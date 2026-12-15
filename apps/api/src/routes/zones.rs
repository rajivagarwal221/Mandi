//! Delivery zones, and where each shop is (design §5, §7.3).

use adapters::pg::{shops, users, zones};
use axum::{Json, extract::State, http::StatusCode};
use domain::{LatLon, Permission};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    error::ApiError,
    extract::{ApiJson, CurrentUser, ShopPath, require},
    state::AppState,
};

const MAX_CORNERS: usize = 200;

/// A position as a client sent it; `check` rejects anything off the map.
#[derive(Deserialize)]
pub struct PointBody {
    lat: f64,
    lon: f64,
}

impl PointBody {
    fn check(&self) -> Result<LatLon, ApiError> {
        LatLon::new(self.lat, self.lon).map_err(|_| ApiError::Unprocessable("invalid_location"))
    }
}

/// `GET /zones`: anyone may see where Mandi delivers.
pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<zones::Zone>>, ApiError> {
    Ok(Json(zones::list(&state.pool).await?))
}

#[derive(Deserialize)]
pub struct ZoneBody {
    name: String,
    ring: Vec<PointBody>,
}

/// `POST /admin/zones`: platform admins only.
pub async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(body): ApiJson<ZoneBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    if !users::is_admin(&state.pool, user.id).await? {
        return Err(ApiError::AdminOnly);
    }
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 80 || body.ring.len() > MAX_CORNERS {
        return Err(ApiError::Unprocessable("invalid_zone"));
    }
    let ring = body
        .ring
        .iter()
        .map(PointBody::check)
        .collect::<Result<Vec<_>, _>>()?;
    let id = zones::create(&state.pool, name, &ring).await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

/// `PUT /shops/{id}/location`: where riders collect orders from.
pub async fn set_shop_location(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    ApiJson(body): ApiJson<PointBody>,
) -> Result<StatusCode, ApiError> {
    require(&state, shop, user.id, Permission::EditShop).await?;
    let at = body.check()?;
    zones::covering(&state.pool, &[at])
        .await?
        .ok_or(ApiError::Unprocessable("outside_zone"))?;
    shops::set_location(&state.pool, shop, at).await?;
    Ok(StatusCode::NO_CONTENT)
}
