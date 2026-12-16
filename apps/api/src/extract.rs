//! Request extractors: the logged-in user, shop ids in the path, and JSON
//! bodies whose errors use the API's own error shape.

use adapters::pg::{shops, users};
use axum::{
    Json,
    extract::{FromRequest, FromRequestParts, Path, Request, rejection::JsonRejection},
    http::{header, request::Parts},
};
use axum_extra::extract::CookieJar;
use domain::{Permission, Role, ShopId, UserId};
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::{error::ApiError, state::AppState};

pub const SESSION_COOKIE: &str = "mandi_session";

/// The user behind the request's session (cookie, or Bearer token for apps).
#[derive(Debug, Clone)]
pub struct CurrentUser {
    pub id: UserId,
    pub email: String,
    pub token: String,
}

fn session_token(parts: &Parts) -> Option<String> {
    if let Some(cookie) = CookieJar::from_headers(&parts.headers).get(SESSION_COOKIE) {
        return Some(cookie.value().to_owned());
    }
    parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|t| t.trim().to_owned())
}

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = session_token(parts).ok_or(ApiError::Unauthorized)?;
        let id = state
            .sessions
            .get(&token)
            .await?
            .ok_or(ApiError::Unauthorized)?;
        let user = users::find_by_id(&state.pool, id)
            .await?
            .ok_or(ApiError::Unauthorized)?;
        Ok(CurrentUser {
            id: user.id,
            email: user.email,
            token,
        })
    }
}

/// A shop id from `/shops/{id}`; a malformed id is 400 `bad_id`.
#[derive(Debug, Clone, Copy)]
pub struct ShopPath(pub ShopId);

impl<S: Send + Sync> FromRequestParts<S> for ShopPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Ok(ShopPath(ShopId(path_uuid(parts, state, "id").await?)))
    }
}

/// A JSON body. Wrong or missing fields → 422 `invalid_body`;
/// a non-JSON content type → 415 `unsupported_media_type`.
pub struct ApiJson<T>(pub T);

impl<T, S> FromRequest<S> for ApiJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(value)) => Ok(ApiJson(value)),
            Err(JsonRejection::MissingJsonContentType(_)) => Err(ApiError::UnsupportedMediaType),
            Err(_) => Err(ApiError::Unprocessable("invalid_body")),
        }
    }
}

/// The user's role in the shop, if it allows `p`. Not a member (or no such
/// shop) → 404, so shop ids reveal nothing; member without permission → 403.
pub async fn require(
    state: &AppState,
    shop: ShopId,
    user: UserId,
    p: Permission,
) -> Result<Role, ApiError> {
    let role = shops::role_of(&state.pool, shop, user)
        .await?
        .ok_or(ApiError::NotFound)?;
    if role.can(p) {
        Ok(role)
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Lets only platform admins past.
pub async fn require_admin(state: &AppState, user: UserId) -> Result<(), ApiError> {
    if users::is_admin(&state.pool, user).await? {
        Ok(())
    } else {
        Err(ApiError::AdminOnly)
    }
}

/// An account id from `/admin/flags/{uid}`.
#[derive(Debug, Clone, Copy)]
pub struct AccountPath(pub UserId);

impl<S: Send + Sync> FromRequestParts<S> for AccountPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Ok(AccountPath(UserId(path_uuid(parts, state, "uid").await?)))
    }
}

/// Which browser a request came from: a random id in a cookie, unrelated to
/// who is logged in. A missing or made-up one is replaced.
#[derive(Debug, Clone, Copy)]
pub struct Device {
    pub id: Uuid,
    pub new: bool,
}

pub const DEVICE_COOKIE: &str = "mandi_device";

impl<S: Send + Sync> FromRequestParts<S> for Device {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let known = CookieJar::from_headers(&parts.headers)
            .get(DEVICE_COOKIE)
            .and_then(|c| Uuid::parse_str(c.value()).ok());
        Ok(Device {
            id: known.unwrap_or_else(Uuid::new_v4),
            new: known.is_none(),
        })
    }
}

/// A product id from `/shops/{id}/products/{pid}`; malformed → 400 `bad_id`.
#[derive(Debug, Clone, Copy)]
pub struct ProductPath(pub Uuid);

impl<S: Send + Sync> FromRequestParts<S> for ProductPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Ok(ProductPath(path_uuid(parts, state, "pid").await?))
    }
}

/// An order id from `/orders/{oid}` or `/shops/{id}/orders/{oid}`.
#[derive(Debug, Clone, Copy)]
pub struct OrderPath(pub domain::OrderId);

impl<S: Send + Sync> FromRequestParts<S> for OrderPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Ok(OrderPath(domain::OrderId(
            path_uuid(parts, state, "oid").await?,
        )))
    }
}

/// A stock count id from `/shops/{id}/pos/count/{cid}/finish`.
#[derive(Debug, Clone, Copy)]
pub struct CountPath(pub Uuid);

impl<S: Send + Sync> FromRequestParts<S> for CountPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Ok(CountPath(path_uuid(parts, state, "cid").await?))
    }
}

/// Reads the named path parameter as a UUID, so extractors work on routes
/// with several parameters.
async fn path_uuid<S: Send + Sync>(
    parts: &mut Parts,
    state: &S,
    name: &str,
) -> Result<Uuid, ApiError> {
    let Path(params) = Path::<Vec<(String, String)>>::from_request_parts(parts, state)
        .await
        .map_err(|_| ApiError::BadRequest("bad_id"))?;
    params
        .iter()
        .find(|(k, _)| k == name)
        .and_then(|(_, v)| Uuid::parse_str(v).ok())
        .ok_or(ApiError::BadRequest("bad_id"))
}
