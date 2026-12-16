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

/// Each engine is "ok" or "down"; the other engines are "off" when
/// their profile isn't configured, which does not make the API unhealthy.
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
    let (mongo, meilisearch, garage) = match &state.catalog {
        Some(cat) => (
            check(async { cat.products.ping().await.is_ok() }).await,
            check(async { cat.search.ping().await.is_ok() }).await,
            check(async { cat.images.ping().await.is_ok() }).await,
        ),
        None => ("off", "off", "off"),
    };
    let tigerbeetle = match &state.money {
        Some(m) => check(async { m.ledger.ping().await.is_ok() }).await,
        None => "off",
    };
    let questdb = match &state.tracks {
        Some(t) => check(async { t.ping().await.is_ok() }).await,
        None => "off",
    };
    let clickhouse = match &state.analytics {
        Some(a) => check(async { a.ping().await.is_ok() }).await,
        None => "off",
    };
    let risingwave = match &state.live {
        Some(l) => check(async { l.ping().await.is_ok() }).await,
        None => "off",
    };
    let qdrant = match &state.meaning {
        Some(m) => check(async { m.vectors.ping().await.is_ok() }).await,
        None => "off",
    };
    let neo4j = match &state.fraud {
        Some(f) => check(async { f.graph.ping().await.is_ok() }).await,
        None => "off",
    };
    let cassandra = match &state.feeds {
        Some(f) => check(async { f.ping().await.is_ok() }).await,
        None => "off",
    };
    let parts = [
        postgres,
        redis,
        nats,
        mongo,
        meilisearch,
        garage,
        tigerbeetle,
        questdb,
        clickhouse,
        risingwave,
        qdrant,
        neo4j,
        cassandra,
    ];
    let status = if parts.contains(&"down") {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::OK
    };
    (
        status,
        Json(json!({
            "postgres": postgres, "redis": redis, "nats": nats,
            "mongo": mongo, "meilisearch": meilisearch, "garage": garage,
            "tigerbeetle": tigerbeetle, "questdb": questdb,
            "clickhouse": clickhouse, "risingwave": risingwave,
            "qdrant": qdrant, "neo4j": neo4j, "cassandra": cassandra,
        })),
    )
}
