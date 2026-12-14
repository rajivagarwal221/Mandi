//! Public product search (Meilisearch projection).

use adapters::search::SearchHit;
use axum::{
    Json,
    extract::{Query, State},
};
use serde::Deserialize;

use crate::{error::ApiError, routes::products::catalog, state::AppState};

const MAX_QUERY_CHARS: usize = 200;
const RESULTS: usize = 20;

#[derive(Deserialize)]
pub struct SearchParams {
    q: Option<String>,
}

pub async fn search(
    State(state): State<AppState>,
    Query(params): Query<SearchParams>,
) -> Result<Json<Vec<SearchHit>>, ApiError> {
    let cat = catalog(&state)?;
    let q = params.q.unwrap_or_default();
    let q = q.trim();
    if q.chars().count() > MAX_QUERY_CHARS {
        return Err(ApiError::Unprocessable("query_too_long"));
    }
    if q.is_empty() {
        return Ok(Json(vec![]));
    }
    Ok(Json(cat.search.search(q, RESULTS).await?))
}
