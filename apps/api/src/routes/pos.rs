//! The counter app's side of the API: sales made offline, and stock counts
//! shared between counters (design §7.8).

use adapters::pg::counter::{self, Change, Counts, Found, Recorded};
use axum::{Json, extract::State};
use bytes::Bytes;
use chrono::{DateTime, Utc};
use domain::{CounterSale, Permission, ProductId, ShopId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use stockcount::Count;
use uuid::Uuid;

use crate::{
    error::ApiError,
    extract::{ApiJson, CountPath, CurrentUser, ShopPath, require},
    routes::products::catalog,
    state::{AppState, Catalog},
};

const MAX_SALES: usize = 50;
/// A count of 500 products at 3 counters, corrected 2,000 times, is 12 KB.
const MAX_COUNT_BYTES: usize = 512 * 1024;

#[derive(Deserialize)]
pub struct SalesBody {
    /// Read one by one, so one bad sale can't hold up the rest.
    sales: Vec<Value>,
}

/// A time from a counter's clock. Nothing can have happened in the future.
fn past(at: DateTime<Utc>, now: DateTime<Utc>) -> DateTime<Utc> {
    at.clamp(DateTime::UNIX_EPOCH, now)
}

/// `POST /shops/{id}/pos/sales`: what the counter sold since it was last
/// online. Safe to send again.
pub async fn sales(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    ApiJson(body): ApiJson<SalesBody>,
) -> Result<Json<Value>, ApiError> {
    require(&state, shop, user.id, Permission::ManageOrders).await?;
    if body.sales.len() > MAX_SALES {
        return Err(ApiError::Unprocessable("too_many_sales"));
    }
    let now = Utc::now();
    let mut results = Vec::with_capacity(body.sales.len());
    for raw in body.sales {
        let id = raw["id"].clone();
        let refused = json!({ "id": id, "result": "refused", "short": [] });
        let sale = match serde_json::from_value::<CounterSale>(raw) {
            Ok(sale) if sale.is_valid() => CounterSale {
                sold_at: past(sale.sold_at, now),
                ..sale
            },
            _ => {
                results.push(refused);
                continue;
            }
        };
        results.push(
            match counter::record_sale(&state.pool, shop, user.id, &sale).await? {
                Recorded::New { short } => {
                    json!({ "id": id, "result": "recorded", "short": short })
                }
                Recorded::Already => json!({ "id": id, "result": "already", "short": [] }),
                Recorded::IdTaken => refused,
            },
        );
    }
    Ok(Json(json!({ "results": results })))
}

/// `GET /shops/{id}/pos/sales`: today's counter takings and the latest sales.
pub async fn takings(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
) -> Result<Json<Value>, ApiError> {
    require(&state, shop, user.id, Permission::ManageOrders).await?;
    let today = counter::takings_today(&state.pool, shop).await?;
    let latest = counter::latest(&state.pool, shop).await?;
    Ok(Json(json!({ "today": today, "latest": latest })))
}

#[derive(Deserialize)]
pub struct CountBody {
    /// The count this counter has joined; `None` if it hasn't yet.
    count_id: Option<Uuid>,
    /// The counter's copy, in hex.
    doc: String,
}

#[derive(Serialize)]
pub struct CountOut {
    /// `None` when nobody is counting.
    count_id: Option<Uuid>,
    doc: String,
    /// What the count changed, once it's finished.
    result: Option<Vec<Change>>,
}

fn key(shop: ShopId, count: Uuid) -> String {
    format!("counts/{}/{count}.automerge", shop.0)
}

/// Runs work on a count off the async threads. A file that makes the reader
/// panic is refused like any other bad file.
async fn reading<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, stockcount::CountError> + Send + 'static,
) -> Result<T, ApiError> {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(out)) => Ok(out),
        _ => Err(ApiError::Unprocessable("invalid_count")),
    }
}

async fn stored(cat: &Catalog, shop: ShopId, count: Uuid) -> Result<Bytes, ApiError> {
    let found = cat.images.get(&key(shop, count)).await.map_err(|e| {
        tracing::error!(error = %e, "could not read a stock count");
        ApiError::ServiceUnavailable("count_unavailable")
    })?;
    Ok(found.map(|(bytes, _)| bytes).unwrap_or_default())
}

/// `POST /shops/{id}/pos/count`: merges a counter's copy into the shop's count
/// and answers with the result. The first numbers start a count; a counter
/// that hasn't joined one joins whichever is going on.
pub async fn sync_count(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    ApiJson(body): ApiJson<CountBody>,
) -> Result<Json<CountOut>, ApiError> {
    require(&state, shop, user.id, Permission::ManageOrders).await?;
    let cat = catalog(&state)?;
    if body.doc.len() > MAX_COUNT_BYTES * 2 {
        return Err(ApiError::PayloadTooLarge("count_too_large"));
    }
    let sent = hex::decode(&body.doc).map_err(|_| ApiError::Unprocessable("invalid_count"))?;
    let (sent, empty) = reading(move || {
        let empty = Count::load(&sent)?.entries().is_empty();
        Ok((sent, empty))
    })
    .await?;

    let mut counts = Counts::lock(&state.pool, shop).await?;
    let id = match body.count_id {
        Some(id) => {
            if let Some(done) = counts.result(id).await?.ok_or(ApiError::NotFound)? {
                return Ok(Json(CountOut {
                    count_id: Some(id),
                    doc: hex::encode(stored(cat, shop, id).await?),
                    result: Some(done),
                }));
            }
            id
        }
        None => match counts.open().await? {
            Some(id) => id,
            None if empty => {
                return Ok(Json(CountOut {
                    count_id: None,
                    doc: String::new(),
                    result: None,
                }));
            }
            None => counts.start().await?,
        },
    };
    let ours = stored(cat, shop, id).await?;
    let (merged, changed) = reading(move || {
        let mut count = Count::load(&ours)?;
        let changed = count.merge(&sent)?;
        Ok((count.save(), changed))
    })
    .await?;
    if merged.len() > MAX_COUNT_BYTES {
        return Err(ApiError::PayloadTooLarge("count_too_large"));
    }
    let doc = hex::encode(&merged);
    if changed {
        cat.images
            .put(&key(shop, id), merged.into())
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "could not save a stock count");
                ApiError::ServiceUnavailable("count_unavailable")
            })?;
    }
    counts.commit().await?;
    Ok(Json(CountOut {
        count_id: Some(id),
        doc,
        result: None,
    }))
}

/// `POST /shops/{id}/pos/count/{cid}/finish`: sets the stock of everything
/// that was counted. Asking again gives the same answer.
pub async fn finish_count(
    State(state): State<AppState>,
    user: CurrentUser,
    ShopPath(shop): ShopPath,
    CountPath(id): CountPath,
) -> Result<Json<CountOut>, ApiError> {
    require(&state, shop, user.id, Permission::ManageOrders).await?;
    let cat = catalog(&state)?;
    let products = cat.products.list_for_shop(shop).await?;
    let titles: HashMap<Uuid, String> = products.into_iter().map(|p| (p.id.0, p.title)).collect();

    let mut counts = Counts::lock(&state.pool, shop).await?;
    let done = counts.result(id).await?.ok_or(ApiError::NotFound)?;
    let doc = stored(cat, shop, id).await?;
    let out = |doc: &[u8], changes| CountOut {
        count_id: Some(id),
        doc: hex::encode(doc),
        result: Some(changes),
    };
    if let Some(done) = done {
        return Ok(Json(out(&doc, done)));
    }
    let bytes = doc.clone();
    let entries = reading(move || Ok(Count::load(&bytes)?.entries())).await?;
    let now = Utc::now();
    let mut found: BTreeMap<Uuid, Found> = BTreeMap::new();
    for e in entries {
        // Products deleted since they were counted have no stock to set.
        let Some(title) = titles.get(&e.product) else {
            continue;
        };
        let at = past(DateTime::from_timestamp_millis(e.at_ms).unwrap_or(now), now);
        let f = found.entry(e.product).or_insert_with(|| Found {
            product: ProductId(e.product),
            title: title.clone(),
            qty: 0,
            at,
        });
        f.qty += e.qty;
        f.at = f.at.min(at);
    }
    if found.is_empty() {
        return Err(ApiError::Unprocessable("count_empty"));
    }
    let found: Vec<Found> = found.into_values().collect();
    let changes = counts.finish(id, user.id, &found).await?;
    counts.commit().await?;
    Ok(Json(out(&doc, changes)))
}
