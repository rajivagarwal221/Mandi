//! `relay` — publish committed outbox rows to NATS JetStream, forever.

use std::time::Duration;

use adapters::bus::EventBus;
use tracing_subscriber::EnvFilter;

const PREFIX: &str = "mandi";
const BATCH: i64 = 100;

fn var(name: &str) -> anyhow::Result<String> {
    std::env::var(name).map_err(|_| {
        anyhow::anyhow!("missing environment variable {name} (copy .env.example to .env)")
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = dotenvy::dotenv();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let pool = sqlx::PgPool::connect(&var("DATABASE_URL")?).await?;
    adapters::pg::MIGRATOR.run(&pool).await?;
    let bus = EventBus::connect(async_nats::connect(var("NATS_URL")?).await?, PREFIX).await?;
    tracing::info!("relay running (Ctrl+C to stop)");
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            r = relay::run_once(&pool, &bus, BATCH) => match r {
                // A full batch means more may be waiting: go again at once.
                Ok(n) if n as i64 == BATCH => continue,
                Ok(n) => { if n > 0 { tracing::info!(published = n, "outbox relayed"); } }
                Err(e) => tracing::warn!(error = %e, "relay failed; retrying"),
            },
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
