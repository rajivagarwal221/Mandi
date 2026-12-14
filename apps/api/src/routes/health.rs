use std::{future::Future, time::Duration};

use axum::{Json, extract::State, http::StatusCode};
use serde_json::{Value, json};

use crate::state::AppState;

const CHECK_TIMEOUT: Duration = Duration::from_secs(2);

/// "ok" if the check succeeds within 2 seconds, otherwise "down".
async fn check(fut: impl Future<Output = bool>) -> &'static str {
    match tokio::time::timeout(CHECK_TIMEOUT, fut).await {
        Ok(true) => "ok",
        _ => "down",
    }
}

pub async fn health(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    let postgres =
        check(async { sqlx::query("select 1").execute(&state.pool).await.is_ok() }).await;
    let redis = check(async { state.sessions.ping().await.is_ok() }).await;
    let nats = check(async {
        matches!(
            state.nats.as_ref().map(|c| c.connection_state()),
            Some(async_nats::connection::State::Connected)
        )
    })
    .await;
    let all_ok = [postgres, redis, nats].iter().all(|s| *s == "ok");
    let status = if all_ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        Json(json!({ "postgres": postgres, "redis": redis, "nats": nats })),
    )
}
