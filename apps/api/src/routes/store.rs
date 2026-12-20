//! A shop's public storefront, and stock levels set by its staff.

use adapters::pg::{orders, ratings, shops, zones};
use axum::{Json, extract::State, http::StatusCode};
use domain::{Permission, ProductId};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    error::ApiError,
    extract::{ApiJson, CurrentUser, ProductPath, ShopPath, require},
    routes::products::catalog,
    state::AppState,
};

const MAX_STOCK: i64 = 100_000;

/// `GET /shops/{id}/catalog`: anyone may browse a shop and see what's in stock.
pub async fn catalog_page(
    State(state): State<AppState>,
    ShopPath(shop): ShopPath,
) -> Result<Json<Value>, ApiError> {
    let (_, name) = shops::get(&state.pool, shop)
        .await?
        .ok_or(ApiError::NotFound)?;
    let cat = catalog(&state)?;
    let products = cat.products.list_for_shop(shop).await?;
    let ids: Vec<ProductId> = products.iter().map(|p| p.id).collect();
    let stock = orders::stock_for(&state.pool, shop, &ids).await?;
    let products: Vec<Value> = products
        .into_iter()
        .map(|p| {
            json!({
                "id": p.id, "title": p.title, "description": p.description,
                "price_paise": p.price_paise, "mrp_paise": p.mrp_paise, "images": p.images,
                "stock": stock.get(&p.id.0).copied().unwrap_or(0),
            })
        })
        .collect();
    // Where the shop is and the zones it can deliver in, for the checkout map.
    let location = shops::location(&state.pool, shop).await?;
    let zones = match location {
        Some(at) => zones::list_covering(&state.pool, at).await?,
        None => Vec::new(),
    };
    let rating = ratings::summary(&state.pool, shop).await?;
    Ok(Json(json!({
        "shop": { "id": shop, "name": name, "location": location, "zones": zones, "rating": rating },
        "products": products,
    })))
}

#[derive(Deserialize)]
pub struct StockBody {
    qty: i64,
}

/// `PUT /shops/{id}/stock/{pid}`: staff set how many are on the shelf.
pub async fn set_stock(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    ProductPath(pid): ProductPath,
    ApiJson(body): ApiJson<StockBody>,
) -> Result<StatusCode, ApiError> {
    require(&state, shop, user.id, Permission::ManageOrders).await?;
    if !(0..=MAX_STOCK).contains(&body.qty) {
        return Err(ApiError::Unprocessable("invalid_stock"));
    }
    let cat = catalog(&state)?;
    match cat.products.get(ProductId(pid)).await? {
        Some(p) if p.shop_id == shop => {}
        _ => return Err(ApiError::NotFound),
    }
    orders::set_stock(&state.pool, shop, ProductId(pid), body.qty as i32).await?;
    Ok(StatusCode::NO_CONTENT)
}
