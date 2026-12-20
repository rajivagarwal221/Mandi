//! The customer's cart (Redis) and checkout (design §7.2 steps 1–3).

use adapters::{
    pg::{
        orders::{self, Destination, NewLine, NewOrder, Order},
        shops, zones,
    },
    razorpay::Link,
};
use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
};
use chrono::{DateTime, Duration, Utc};
use domain::{DropOff, LatLon, OrderId, OrderStatus, ProductId, Quantity, split_with_promo};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    error::ApiError,
    extract::{ApiJson, CurrentUser, DEVICE_COOKIE, Device, ShopPath},
    fraud,
    routes::{coupons, orders::money, products::catalog},
    state::{AppState, Money},
};

/// Unpaid orders hold stock this long (matches the payment link's expiry).
pub const PAYMENT_WINDOW_MINUTES: i64 = 30;

#[derive(Deserialize)]
pub struct CartLine {
    product_id: ProductId,
    qty: u32,
    // Any price the client sends is ignored: serde drops unknown fields.
}

#[derive(Deserialize)]
pub struct CartQuery {
    /// A coupon code to price the cart with.
    coupon: Option<String>,
}

/// `GET /cart/{id}?coupon=CODE`: the cart for one shop, priced from MongoDB
/// right now. A coupon that can't be used is reported in `coupon_error`, and
/// the cart is priced without it.
pub async fn get(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    Query(q): Query<CartQuery>,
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
    let wanted = q.coupon.as_deref().map(str::trim).filter(|c| !c.is_empty());
    let (mut coupon, mut coupon_error) = (None, None);
    if let (Some(raw), false) = (wanted, lines.is_empty()) {
        match coupons::price(&state, user.id, raw, subtotal).await {
            Ok(found) => coupon = Some(found),
            Err(e @ (ApiError::Unprocessable(_) | ApiError::Conflict(_))) => {
                coupon_error = Some(e.body());
            }
            Err(e) => return Err(e),
        }
    }
    let (delivery, discount, total) = if lines.is_empty() {
        (0, 0, 0)
    } else {
        let s = split_with_promo(subtotal, coupon.as_ref().map_or(0, |c| c.1));
        (s.rider, s.promo, s.total)
    };
    Ok(Json(json!({
        "shop_id": shop, "lines": lines, "subtotal_paise": subtotal,
        "delivery_paise": delivery, "discount_paise": discount, "total_paise": total,
        "coupon": coupon.map(|c| c.0), "coupon_error": coupon_error,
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
    /// Checked again here: what the cart page showed is never trusted.
    #[serde(default)]
    coupon: Option<String>,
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
/// MongoDB's prices, and opens a Razorpay payment page for it, unless an admin
/// must look at it first.
pub async fn checkout(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    device: Device,
    ApiJson(body): ApiJson<CheckoutBody>,
) -> Result<(StatusCode, HeaderMap, Json<Value>), ApiError> {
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
    let traits = match &state.fraud {
        Some(f) => vec![
            f.address(&destination.drop_off, destination.zone),
            f.device(device.id),
        ],
        None => vec![],
    };
    let subtotal = lines.iter().map(|l| l.price_paise * i64::from(l.qty)).sum();
    let coupon = match body.coupon.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => Some(coupons::price(&state, user.id, raw, subtotal).await?),
        _ => None,
    };
    let total = split_with_promo(subtotal, coupon.as_ref().map_or(0, |c| c.1)).total;
    let hold = fraud::review(&state, user.id, total, &traits).await?;
    let held = hold.is_some();
    let order = orders::place(
        &state.pool,
        NewOrder {
            id: OrderId::new(),
            shop,
            customer: user.id,
            lines,
            destination: Some(destination),
            hold,
            traits,
            coupon,
        },
    )
    .await?;

    if held {
        tracing::warn!(order = %order.id.0, "order held for an admin to look at");
    } else {
        match open_payment_page(money, &order, order.created_at).await {
            Ok(link) => {
                orders::set_payment_link(&state.pool, order.id, &link.id, &link.short_url).await?;
            }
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
        }
    }
    if let Err(e) = state.cart.clear(user.id, shop).await {
        tracing::warn!(error = %e, "could not clear cart after checkout");
    }
    let order = orders::get(&state.pool, order.id)
        .await?
        .ok_or(ApiError::Internal)?;
    let mut headers = HeaderMap::new();
    if device.new {
        let secure = if state.cookie_secure { "; Secure" } else { "" };
        let cookie = format!(
            "{DEVICE_COOKIE}={}; HttpOnly; SameSite=Lax; Path=/; Max-Age=31536000{secure}",
            device.id
        );
        headers.insert(
            header::SET_COOKIE,
            cookie.parse().map_err(|_| ApiError::Internal)?,
        );
    }
    // A held order has no payment page yet.
    let body = json!({ "payment_url": order.payment_url, "order": order });
    Ok((StatusCode::CREATED, headers, Json(body)))
}

/// Opens Razorpay's payment page for an order, good for 30 minutes from
/// `since`.
pub(crate) async fn open_payment_page(
    money: &Money,
    order: &Order,
    since: DateTime<Utc>,
) -> anyhow::Result<Link> {
    let expire_by = (since + Duration::minutes(PAYMENT_WINDOW_MINUTES)).timestamp();
    let callback_url = format!("{}/payments/razorpay/callback", money.public_url);
    let description = format!("Mandi order {}", &order.id.0.simple().to_string()[..8]);
    money
        .razorpay
        .create_link(
            &order.id.0.to_string(),
            order.total_paise,
            &description,
            &callback_url,
            expire_by,
        )
        .await
}
