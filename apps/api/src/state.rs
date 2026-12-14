use std::path::PathBuf;

use adapters::{bus::EventBus, images::ImageStore, mongo::ProductRepo, search::SearchIndex};
use auth::{LoginLimiter, SessionStore};
use sqlx::PgPool;

/// Everything a request handler needs, cloned cheaply into each request.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub sessions: SessionStore,
    pub limiter: LoginLimiter,
    pub nats: Option<async_nats::Client>,
    pub cookie_secure: bool,
    /// The Phase 1 engines. `None` when the `catalog` profile is off; catalog
    /// routes then answer 503 and everything else keeps working.
    pub catalog: Option<Catalog>,
    /// The built web app (`trunk build`), served for non-API paths.
    pub web_dist: Option<PathBuf>,
}

/// MongoDB (product content), Garage (images), Meilisearch (search) and the
/// event bus that keeps the search index in step.
#[derive(Clone)]
pub struct Catalog {
    pub products: ProductRepo,
    pub images: ImageStore,
    pub search: SearchIndex,
    pub bus: EventBus,
}
