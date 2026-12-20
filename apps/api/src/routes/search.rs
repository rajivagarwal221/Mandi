//! Public product search (design §7.4): by words (Meilisearch) and by meaning
//! (Qdrant), merged into one list.

use std::{collections::HashMap, time::Duration};

use adapters::search::SearchHit;
use axum::{
    Json,
    extract::{Query, State},
};
use domain::{Budget, split_budget, to_english};
use serde::{Deserialize, Serialize};

use crate::{
    error::ApiError,
    routes::products::catalog,
    state::{AppState, Meaning},
};

const MAX_QUERY_CHARS: usize = 200;
const RESULTS: usize = 20;
/// Matches by meaning are guesses, so we take fewer of them.
const BY_MEANING: usize = 10;
/// Usually about 100 ms; when Qdrant is down, nobody should wait for it.
const PATIENCE: Duration = Duration::from_millis(800);

#[derive(Deserialize)]
pub struct SearchParams {
    q: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Found {
    #[serde(flatten)]
    hit: SearchHit,
    /// Whether the words matched. If not, it is only close in meaning.
    by_words: bool,
}

pub async fn search(
    State(state): State<AppState>,
    Query(params): Query<SearchParams>,
) -> Result<Json<Vec<Found>>, ApiError> {
    let cat = catalog(&state)?;
    let q = params.q.unwrap_or_default();
    let q = q.trim();
    if q.chars().count() > MAX_QUERY_CHARS {
        return Err(ApiError::Unprocessable("query_too_long"));
    }
    if q.is_empty() {
        return Ok(Json(vec![]));
    }
    let (words, budget) = split_budget(q);
    let (by_words, by_meaning) = tokio::join!(
        cat.search.search_within(&words, budget, RESULTS),
        meaning(state.meaning.as_ref(), &words, budget)
    );
    Ok(Json(merge(by_words?, by_meaning)))
}

/// Closest in meaning. Without Qdrant, search still works by words.
async fn meaning(engine: Option<&Meaning>, words: &str, budget: Budget) -> Vec<SearchHit> {
    let Some(engine) = engine.filter(|_| !words.is_empty()) else {
        return vec![];
    };
    let (model, text) = (engine.embedder.clone(), to_english(words));
    let find = async {
        let vector = tokio::task::spawn_blocking(move || model.embed(&text)).await??;
        engine.vectors.search(vector, budget, BY_MEANING).await
    };
    match tokio::time::timeout(PATIENCE, find).await {
        Ok(Ok(hits)) => hits,
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "search by meaning failed; using words only");
            vec![]
        }
        Err(_) => {
            tracing::warn!("search by meaning was too slow; using words only");
            vec![]
        }
    }
}

/// Reciprocal rank fusion: a product scores 1/(60 + its place) in each list,
/// so being in both beats being high in one. It needs only the order, as the
/// two engines' own scores can't be compared.
fn merge(by_words: Vec<SearchHit>, by_meaning: Vec<SearchHit>) -> Vec<Found> {
    let mut scores = HashMap::new();
    for list in [&by_words, &by_meaning] {
        for (place, hit) in list.iter().enumerate() {
            *scores.entry(hit.id).or_insert(0.0) += 1.0 / (60.0 + place as f64);
        }
    }
    let matched: Vec<_> = by_words.iter().map(|h| h.id).collect();
    let extra = by_meaning.into_iter().filter(|h| !matched.contains(&h.id));
    let mut all: Vec<Found> = by_words
        .iter()
        .cloned()
        .map(|hit| Found {
            hit,
            by_words: true,
        })
        .chain(extra.map(|hit| Found {
            hit,
            by_words: false,
        }))
        .collect();
    // A stable sort: on a tie, the one whose words matched stays first.
    all.sort_by(|a, b| scores[&b.hit.id].total_cmp(&scores[&a.hit.id]));
    all.truncate(RESULTS);
    all
}

#[cfg(test)]
mod tests {
    use domain::{ProductId, ShopId};

    use super::*;

    #[test]
    fn products_in_both_lists_come_first() {
        let [a, b, c] = ["a", "b", "c"].map(|title| SearchHit {
            id: ProductId::new(),
            shop_id: ShopId::new(),
            title: title.into(),
            price_paise: 1,
            mrp_paise: None,
            image: None,
        });
        let got = merge(vec![a.clone(), b.clone()], vec![c, b]);
        let got: Vec<_> = got
            .iter()
            .map(|f| (f.hit.title.as_str(), f.by_words))
            .collect();
        assert_eq!(got, [("b", true), ("a", true), ("c", false)]);
        assert!(merge(vec![], vec![]).is_empty());
    }
}
