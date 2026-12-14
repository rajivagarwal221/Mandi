use api::{AppState, config::Config, router};
use auth::{LoginLimiter, SessionStore};
use tracing_subscriber::EnvFilter;

const SESSION_TTL_SECS: u64 = 604_800;
const LOGIN_MAX_FAILURES: u32 = 5;
const LOGIN_WINDOW_SECS: u64 = 900;

#[tokio::main]
async fn main() {
    let _ = dotenvy::dotenv();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,tower_http=debug")),
        )
        .init();

    let config = Config::from_env().unwrap_or_else(|msg| {
        eprintln!("{msg}");
        std::process::exit(1);
    });

    let pool = sqlx::PgPool::connect(&config.database_url)
        .await
        .unwrap_or_else(|e| fail("could not connect to Postgres", e));
    adapters::pg::MIGRATOR
        .run(&pool)
        .await
        .unwrap_or_else(|e| fail("database migration failed", e));

    let redis = redis::Client::open(config.redis_url.as_str())
        .unwrap_or_else(|e| fail("invalid REDIS_URL", e))
        .get_connection_manager()
        .await
        .unwrap_or_else(|e| fail("could not connect to Redis", e));

    let nats = match async_nats::connect(&config.nats_url).await {
        Ok(client) => Some(client),
        Err(e) => {
            tracing::warn!(error = %e, "could not connect to NATS; /health will report it down");
            None
        }
    };

    let state = AppState {
        pool,
        sessions: SessionStore::new(redis.clone(), SESSION_TTL_SECS),
        limiter: LoginLimiter::new(redis, LOGIN_MAX_FAILURES, LOGIN_WINDOW_SECS),
        nats,
        cookie_secure: config.cookie_secure,
    };

    let listener = tokio::net::TcpListener::bind(&config.bind_addr)
        .await
        .unwrap_or_else(|e| fail(&format!("could not listen on {}", config.bind_addr), e));
    tracing::info!("Mandi API listening on http://{}", config.bind_addr);
    axum::serve(listener, router(state))
        .await
        .unwrap_or_else(|e| fail("server stopped", e));
}

fn fail(what: &str, err: impl std::fmt::Display) -> ! {
    eprintln!("{what}: {err}");
    std::process::exit(1);
}
