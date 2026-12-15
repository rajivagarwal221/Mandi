//! `projector search` — keep the search index up to date.
//! `projector analytics` — keep the sales reports up to date.
//! `projector rebuild <name>` — empty that one, replay every event, keep running.

use adapters::{analytics::Analytics, bus::EventBus, search::SearchIndex};
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

const PREFIX: &str = "mandi";
const INDEX: &str = "products";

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

    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (rebuild, name) = match args.as_slice() {
        [name @ ("search" | "analytics")] => (false, *name),
        ["rebuild", name @ ("search" | "analytics")] => (true, *name),
        _ => {
            eprintln!("usage: projector [rebuild] search|analytics");
            std::process::exit(2);
        }
    };

    let bus = EventBus::connect(async_nats::connect(var("NATS_URL")?).await?, PREFIX).await?;
    let (stop, shutdown) = watch::channel(false);
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        let _ = stop.send(true);
    });
    if name == "search" {
        let index = SearchIndex::new(&var("MEILI_URL")?, &var("MEILI_MASTER_KEY")?, INDEX)?;
        index.configure().await?;
        if rebuild {
            projector::search::rebuild(&bus, &index, name).await?;
            tracing::info!("search index cleared; replaying every product event");
        }
        tracing::info!("search projector running (Ctrl+C to stop)");
        return projector::search::run(&bus, &index, name, shutdown).await;
    }
    let analytics = Analytics::connect(
        &var("CLICKHOUSE_URL")?,
        &var("CLICKHOUSE_USER")?,
        &var("CLICKHOUSE_PASSWORD")?,
        &var("CLICKHOUSE_DB")?,
    )
    .await?;
    if rebuild {
        projector::analytics::rebuild(&bus, &analytics, name).await?;
        tracing::info!("sales cleared; replaying every delivered order");
    }
    tracing::info!("analytics projector running (Ctrl+C to stop)");
    projector::analytics::run(&bus, &analytics, name, shutdown).await
}
