//! Mandi HTTP API.

mod error;
mod extract;
mod fraud;
mod routes;
mod state;

pub mod config;

use std::path::PathBuf;

use axum::{
    Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderValue, Method, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, patch, post, put},
};
use tower::ServiceExt;
use tower_http::{
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

pub use error::ApiError;
pub use extract::{ApiJson, CurrentUser, require};
pub use fraud::{BIG_SPEND_PAISE, Fraud};
pub use routes::{payments::sweep_payments, riders::dispatch_once};
pub use state::{AppState, Catalog, Meaning, Money};

/// Upload requests may carry one photo (≤ 5 MiB) plus multipart framing.
const UPLOAD_BODY_LIMIT: usize = 6 * 1024 * 1024;

pub fn router(state: AppState) -> Router {
    let mut app = Router::new()
        .route("/auth/signup", post(routes::auth::signup))
        .route("/auth/login", post(routes::auth::login))
        .route("/auth/logout", post(routes::auth::logout))
        .route("/me", get(routes::auth::me))
        .route(
            "/shops",
            post(routes::shops::create).get(routes::shops::list),
        )
        .route(
            "/shops/{id}",
            get(routes::shops::get).patch(routes::shops::rename),
        )
        .route(
            "/shops/{id}/members",
            get(routes::shops::members).post(routes::shops::add_member),
        )
        .route(
            "/shops/{id}/products",
            post(routes::products::create).get(routes::products::list),
        )
        .route(
            "/shops/{id}/products/{pid}",
            patch(routes::products::update).delete(routes::products::delete),
        )
        .route(
            "/shops/{id}/products/{pid}/images",
            post(routes::products::add_image).layer(DefaultBodyLimit::max(UPLOAD_BODY_LIMIT)),
        )
        .route("/shops/{id}/catalog", get(routes::store::catalog_page))
        .route("/shops/{id}/stock/{pid}", put(routes::store::set_stock))
        .route("/shops/{id}/orders", get(routes::orders::for_shop))
        .route(
            "/shops/{id}/orders/{oid}/deliver",
            post(routes::orders::deliver),
        )
        .route(
            "/shops/{id}/orders/{oid}/cancel",
            post(routes::orders::cancel_for_shop),
        )
        .route(
            "/shops/{id}/pos/sales",
            post(routes::pos::sales).get(routes::pos::takings),
        )
        .route("/shops/{id}/pos/count", post(routes::pos::sync_count))
        .route(
            "/shops/{id}/pos/count/{cid}/finish",
            post(routes::pos::finish_count),
        )
        .route("/shops/{id}/ledger", get(routes::orders::ledger))
        .route(
            "/shops/{id}/location",
            put(routes::zones::set_shop_location),
        )
        .route("/shops/{id}/insight/late", get(routes::insight::late))
        .route("/shops/{id}/insight/sales", get(routes::insight::sales))
        .route("/inbox", get(routes::inbox::list))
        .route("/inbox/unread", get(routes::inbox::unread))
        .route("/inbox/seen", post(routes::inbox::seen))
        .route("/feed", get(routes::inbox::feed))
        .route("/friends", get(routes::social::page))
        .route("/friends/match", post(routes::social::find_contacts))
        .route("/friends/requests", post(routes::social::ask))
        .route(
            "/friends/requests/{uid}/accept",
            post(routes::social::accept),
        )
        .route(
            "/friends/requests/{uid}/decline",
            post(routes::social::decline),
        )
        .route(
            "/friends/{uid}",
            axum::routing::delete(routes::social::unfriend),
        )
        .route("/picks", get(routes::social::picks))
        .route("/me/name", put(routes::social::set_name))
        .route("/me/sharing", put(routes::social::set_sharing))
        .route("/me/discoverable", put(routes::social::set_discoverable))
        .route(
            "/me/phone",
            post(routes::social::verify_phone).delete(routes::social::remove_phone),
        )
        .route("/coupons", get(routes::coupons::running))
        .route(
            "/admin/coupons",
            get(routes::coupons::all).post(routes::coupons::create),
        )
        .route(
            "/admin/coupons/{code}/active",
            put(routes::coupons::set_active),
        )
        .route("/admin/holds", get(routes::holds::list))
        .route("/admin/holds/{oid}/approve", post(routes::holds::approve))
        .route("/admin/holds/{oid}/reject", post(routes::holds::reject))
        .route(
            "/admin/flags",
            get(routes::holds::flags).post(routes::holds::flag),
        )
        .route(
            "/admin/flags/{uid}",
            axum::routing::delete(routes::holds::unflag),
        )
        .route("/admin/insight", get(routes::insight::admin))
        .route("/zones", get(routes::zones::list))
        .route("/admin/zones", post(routes::zones::create))
        .route(
            "/riders/me",
            get(routes::riders::me).post(routes::riders::register),
        )
        .route("/riders/me/duty", put(routes::riders::set_duty))
        .route("/riders/me/pings", post(routes::riders::pings))
        .route("/deliveries/{oid}/accept", post(routes::riders::accept))
        .route("/deliveries/{oid}/decline", post(routes::riders::decline))
        .route("/deliveries/{oid}/pickup", post(routes::riders::pickup))
        .route("/deliveries/{oid}/deliver", post(routes::riders::deliver))
        .route("/cart/{id}", get(routes::cart::get).put(routes::cart::put))
        .route("/cart/{id}/checkout", post(routes::cart::checkout))
        .route("/orders", get(routes::orders::mine))
        .route("/orders/{oid}", get(routes::orders::get))
        .route("/orders/{oid}/tracking", get(routes::orders::tracking))
        .route("/orders/{oid}/cancel", post(routes::orders::cancel_mine))
        .route(
            "/orders/{oid}/rating",
            get(routes::orders::my_rating).put(routes::orders::rate),
        )
        .route(
            "/payments/razorpay/callback",
            get(routes::payments::callback),
        )
        .route("/webhooks/razorpay", post(routes::payments::webhook))
        .route("/images/products/{pid}/{file}", get(routes::images::get))
        .route("/search", get(routes::search::search))
        .route("/health", get(routes::health::health));
    if let Some(dist) = state.web_dist.clone() {
        app = app
            .fallback_service(ServeDir::new(&dist))
            .layer(middleware::from_fn_with_state(dist, web_pages));
    }
    app.layer(TraceLayer::new_for_http()).with_state(state)
}

/// A browser page load (GET asking for HTML) gets the web app's `index.html`,
/// even for paths like `/shops/{id}` that are also API routes; the app then
/// routes on the client. API calls from the app don't ask for HTML, so they
/// reach the API as before. Images and Razorpay's redirect back after paying
/// always reach the API.
async fn web_pages(State(dist): State<PathBuf>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let wants_page = req.method() == Method::GET
        && !["/images/", "/payments/", "/webhooks/"]
            .iter()
            .any(|p| path.starts_with(p))
        && req
            .headers()
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|accept| accept.contains("text/html"));
    if !wants_page {
        return next.run(req).await;
    }
    let mut res = match ServeFile::new(dist.join("index.html")).oneshot(req).await {
        Ok(res) => res.into_response(),
        Err(never) => match never {},
    };
    // These URLs also answer JSON to the app's own fetch. Without this the
    // browser may reuse the cached page for that fetch (it has Last-Modified,
    // so it counts as fresh for a while) and the app can't read its data.
    let headers = res.headers_mut();
    headers.insert(header::VARY, HeaderValue::from_static("accept"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}
