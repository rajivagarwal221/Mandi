//! Public image serving, same origin as the web app.

use axum::{
    extract::{Path, State},
    http::header,
    response::{IntoResponse, Response},
};
use uuid::Uuid;

use crate::{error::ApiError, routes::products::catalog, state::AppState};

/// `GET /images/products/{pid}/{file}` where `file` is `<uuid>.<jpg|png|webp>`.
/// Anything else is 404, so only product photos can ever be read here.
pub async fn get(
    State(state): State<AppState>,
    Path((pid, file)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let cat = catalog(&state)?;
    let pid = Uuid::parse_str(&pid).map_err(|_| ApiError::NotFound)?;
    let (stem, ext) = file.rsplit_once('.').ok_or(ApiError::NotFound)?;
    if Uuid::parse_str(stem).is_err() || !matches!(ext, "jpg" | "png" | "webp") {
        return Err(ApiError::NotFound);
    }
    let key = format!("products/{pid}/{stem}.{ext}");
    let (bytes, mime) = cat.images.get(&key).await?.ok_or(ApiError::NotFound)?;
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            // Keys are never reused, so browsers may cache forever.
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        bytes,
    )
        .into_response())
}
