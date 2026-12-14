//! `projector search` — keep the search index up to date.
//! `projector rebuild search` — empty the index, replay every event, keep running.

use adapters::{bus::EventBus, search::SearchIndex};
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

const PREFIX: &str = "mandi";
const INDEX: &str = "products";
const DURABLE: &str = "search";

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
    let rebuild = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["search"] => false,
        ["rebuild", "search"] => true,
        _ => {
            eprintln!("usage: projector search | projector rebuild search");
            std::process::exit(2);
        }
    };

    let bus = EventBus::connect(async_nats::connect(var("NATS_URL")?).await?, PREFIX).await?;
    let index = SearchIndex::new(&var("MEILI_URL")?, &var("MEILI_MASTER_KEY")?, INDEX)?;
    index.configure().await?;
    if rebuild {
        projector::search::rebuild(&bus, &index, DURABLE).await?;
        tracing::info!("search index cleared; replaying every product event");
    }

    let (stop, shutdown) = watch::channel(false);
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        let _ = stop.send(true);
    });
    tracing::info!("search projector running (Ctrl+C to stop)");
    projector::search::run(&bus, &index, DURABLE, shutdown).await
}
