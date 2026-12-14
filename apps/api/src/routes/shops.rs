use adapters::pg::{shops, users};
use axum::{Json, extract::State, http::StatusCode};
use domain::{Email, Permission, Role, ShopId, ShopName, UserId};
use serde::{Deserialize, Serialize};

use crate::{
    error::ApiError,
    extract::{ApiJson, CurrentUser, ShopPath, require},
    state::AppState,
};

#[derive(Deserialize)]
pub struct NameBody {
    name: String,
}

#[derive(Deserialize)]
pub struct NewMember {
    email: String,
    role: Role,
}

#[derive(Serialize)]
pub struct ShopOut {
    id: ShopId,
    name: String,
    role: Role,
}

#[derive(Serialize)]
pub struct MemberOut {
    user_id: UserId,
    email: String,
    role: Role,
}

fn shop_name(raw: &str) -> Result<ShopName, ApiError> {
    ShopName::parse(raw).map_err(|_| ApiError::Unprocessable("invalid_shop_name"))
}

pub async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(body): ApiJson<NameBody>,
) -> Result<(StatusCode, Json<ShopOut>), ApiError> {
    let name = shop_name(&body.name)?;
    let id = shops::create_with_owner(&state.pool, user.id, &name).await?;
    let out = ShopOut {
        id,
        name: name.as_str().to_owned(),
        role: Role::Owner,
    };
    Ok((StatusCode::CREATED, Json(out)))
}

pub async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<Vec<ShopOut>>, ApiError> {
    let mine = shops::list_for_user(&state.pool, user.id).await?;
    Ok(Json(
        mine.into_iter()
            .map(|s| ShopOut {
                id: s.id,
                name: s.name,
                role: s.role,
            })
            .collect(),
    ))
}

pub async fn get(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
) -> Result<Json<ShopOut>, ApiError> {
    let role = require(&state, shop, user.id, Permission::ViewShop).await?;
    let (id, name) = shops::get(&state.pool, shop)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(ShopOut { id, name, role }))
}

pub async fn rename(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    ApiJson(body): ApiJson<NameBody>,
) -> Result<Json<ShopOut>, ApiError> {
    let role = require(&state, shop, user.id, Permission::EditShop).await?;
    let name = shop_name(&body.name)?;
    shops::rename(&state.pool, shop, &name).await?;
    Ok(Json(ShopOut {
        id: shop,
        name: name.as_str().to_owned(),
        role,
    }))
}

pub async fn members(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
) -> Result<Json<Vec<MemberOut>>, ApiError> {
    require(&state, shop, user.id, Permission::ViewShop).await?;
    let list = shops::list_members(&state.pool, shop).await?;
    Ok(Json(
        list.into_iter()
            .map(|m| MemberOut {
                user_id: m.user_id,
                email: m.email,
                role: m.role,
            })
            .collect(),
    ))
}

pub async fn add_member(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    ApiJson(body): ApiJson<NewMember>,
) -> Result<(StatusCode, Json<MemberOut>), ApiError> {
    require(&state, shop, user.id, Permission::ManageMembers).await?;
    if body.role == Role::Owner {
        return Err(ApiError::Unprocessable("cannot_add_owner"));
    }
    let email = Email::parse(&body.email).map_err(|_| ApiError::Unprocessable("no_such_user"))?;
    let member = users::find_by_email(&state.pool, &email)
        .await?
        .ok_or(ApiError::Unprocessable("no_such_user"))?;
    shops::add_member(&state.pool, shop, member.id, body.role).await?;
    let out = MemberOut {
        user_id: member.id,
        email: member.email,
        role: body.role,
    };
    Ok((StatusCode::CREATED, Json(out)))
}
