//! The customer's cart (Redis) and checkout (design §7.2 steps 1–3).

use adapters::pg::{
    orders::{self, Destination, NewLine, NewOrder},
    shops, zones,
};
use axum::{Json, extract::State, http::StatusCode};
use chrono::Duration;
use domain::{DropOff, LatLon, OrderId, OrderStatus, ProductId, Quantity, split};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    error::ApiError,
    extract::{ApiJson, CurrentUser, ShopPath},
    routes::{orders::money, products::catalog},
    state::AppState,
};

/// Unpaid orders hold stock this long (matches the payment link's expiry).
pub const PAYMENT_WINDOW_MINUTES: i64 = 30;

#[derive(Deserialize)]
pub struct CartLine {
    product_id: ProductId,
    qty: u32,
    // Any price the client sends is ignored: serde drops unknown fields.
}

/// `GET /cart/{id}`: the cart for one shop, priced from MongoDB right now.
pub async fn get(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
) -> Result<Json<Value>, ApiError> {
    let cat = catalog(&state)?;
    let items = state.cart.get(user.id, shop).await?;
    let ids: Vec<ProductId> = items.keys().copied().collect();
    let stock = orders::stock_for(&state.pool, shop, &ids).await?;
    let mut lines = Vec::new();
    let mut subtotal = 0;
    for (pid, qty) in items {
        // A product deleted since it was added leaves the cart for good.
        let Some(p) = cat.products.get(pid).await?.filter(|p| p.shop_id == shop) else {
            state.cart.set(user.id, shop, pid, 0).await?;
            continue;
        };
        subtotal += p.price_paise * i64::from(qty);
        lines.push(json!({
            "product_id": pid, "title": p.title, "price_paise": p.price_paise, "qty": qty,
            "image": p.images.first(), "stock": stock.get(&pid.0).copied().unwrap_or(0),
        }));
    }
    let (delivery, total) = if lines.is_empty() {
        (0, 0)
    } else {
        let s = split(subtotal);
        (s.rider, s.total)
    };
    Ok(Json(json!({
        "shop_id": shop, "lines": lines, "subtotal_paise": subtotal,
        "delivery_paise": delivery, "total_paise": total,
    })))
}

/// `PUT /cart/{id}` with `{product_id, qty}`: sets a quantity; 0 removes it.
pub async fn put(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    ApiJson(line): ApiJson<CartLine>,
) -> Result<StatusCode, ApiError> {
    if line.qty != 0 {
        Quantity::new(line.qty).map_err(|_| ApiError::Unprocessable("invalid_quantity"))?;
        let cat = catalog(&state)?;
        match cat.products.get(line.product_id).await? {
            Some(p) if p.shop_id == shop => {}
            _ => return Err(ApiError::NotFound),
        }
    }
    state
        .cart
        .set(user.id, shop, line.product_id, line.qty)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct CheckoutBody {
    address: String,
    lat: f64,
    lon: f64,
}

/// Checks the drop-off and finds the zone it shares with the shop.
async fn destination(
    state: &AppState,
    shop: domain::ShopId,
    body: &CheckoutBody,
) -> Result<Destination, ApiError> {
    let at =
        LatLon::new(body.lat, body.lon).map_err(|_| ApiError::Unprocessable("invalid_location"))?;
    let drop_off =
        DropOff::new(&body.address, at).map_err(|_| ApiError::Unprocessable("invalid_address"))?;
    let shop_at = shops::location(&state.pool, shop)
        .await?
        .ok_or(ApiError::Conflict("shop_no_location"))?;
    let zone = zones::covering(&state.pool, &[shop_at, at])
        .await?
        .ok_or(ApiError::Unprocessable("outside_zone"))?;
    Ok(Destination { drop_off, zone })
}

/// `POST /cart/{id}/checkout` with `{address, lat, lon}`: reserves stock, records the order with
/// MongoDB's prices, and opens a Razorpay payment page for it.
pub async fn checkout(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    ApiJson(body): ApiJson<CheckoutBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let cat = catalog(&state)?;
    let money = money(&state)?;
    shops::get(&state.pool, shop)
        .await?
        .ok_or(ApiError::NotFound)?;
    let items = state.cart.get(user.id, shop).await?;
    let mut lines = Vec::with_capacity(items.len());
    for (pid, qty) in items {
        // Deleted since it was added: it leaves the cart, as `get` shows it.
        let Some(p) = cat.products.get(pid).await?.filter(|p| p.shop_id == shop) else {
            state.cart.set(user.id, shop, pid, 0).await?;
            continue;
        };
        let qty = Quantity::new(qty).map_err(|_| ApiError::Unprocessable("invalid_quantity"))?;
        lines.push(NewLine {
            product: pid,
            title: p.title,
            price_paise: p.price_paise,
            qty: qty.get(),
        });
    }
    if lines.is_empty() {
        return Err(ApiError::Unprocessable("cart_empty"));
    }
    let destination = destination(&state, shop, &body).await?;
    let order = orders::place(
        &state.pool,
        NewOrder {
            id: OrderId::new(),
            shop,
            customer: user.id,
            lines,
            destination: Some(destination),
        },
    )
    .await?;

    let expire_by = (order.created_at + Duration::minutes(PAYMENT_WINDOW_MINUTES)).timestamp();
    let callback_url = format!("{}/payments/razorpay/callback", money.public_url);
    let description = format!("Mandi order {}", &order.id.0.simple().to_string()[..8]);
    let link = match money
        .razorpay
        .create_link(
            &order.id.0.to_string(),
            order.total_paise,
            &description,
            &callback_url,
            expire_by,
        )
        .await
    {
        Ok(link) => link,
        Err(e) => {
            // No payment page means no order: give the stock straight back.
            tracing::error!(error = %e, order = %order.id.0, "could not create payment link");
            orders::transition(
                &state.pool,
                order.id,
                &[OrderStatus::AwaitingPayment],
                OrderStatus::Cancelled,
                None,
            )
            .await?;
            return Err(ApiError::ServiceUnavailable("payment_unavailable"));
        }
    };
    orders::set_payment_link(&state.pool, order.id, &link.id, &link.short_url).await?;
    if let Err(e) = state.cart.clear(user.id, shop).await {
        tracing::warn!(error = %e, "could not clear cart after checkout");
    }
    let order = orders::get(&state.pool, order.id)
        .await?
        .ok_or(ApiError::Internal)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "order": order, "payment_url": link.short_url })),
    ))
}
