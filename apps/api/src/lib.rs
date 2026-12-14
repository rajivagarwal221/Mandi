//! Mandi HTTP API.

mod error;
mod extract;
mod routes;
mod state;

pub mod config;

use axum::{
    Router,
    routing::{get, post},
};
use tower_http::trace::TraceLayer;

pub use error::ApiError;
pub use extract::{ApiJson, CurrentUser, require};
pub use state::AppState;

pub fn router(state: AppState) -> Router {
    Router::new()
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
        .route("/health", get(routes::health::health))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
