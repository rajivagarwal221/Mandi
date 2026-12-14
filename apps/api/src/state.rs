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
}
