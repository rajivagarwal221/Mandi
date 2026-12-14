//! Mandi HTTP API.

mod error;
mod extract;
mod routes;
mod state;

pub mod config;

use std::path::PathBuf;

use axum::{
    Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{Method, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use tower::ServiceExt;
use tower_http::{
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

pub use error::ApiError;
pub use extract::{ApiJson, CurrentUser, require};
pub use state::{AppState, Catalog};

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
/// reach the API as before.
async fn web_pages(State(dist): State<PathBuf>, req: Request, next: Next) -> Response {
    let wants_page = req.method() == Method::GET
        && !req.uri().path().starts_with("/images/")
        && req
            .headers()
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|accept| accept.contains("text/html"));
    if !wants_page {
        return next.run(req).await;
    }
    match ServeFile::new(dist.join("index.html")).oneshot(req).await {
        Ok(res) => res.into_response(),
        Err(never) => match never {},
    }
}
