//! `projector search` — keep the search index up to date.
//! `projector analytics` — keep the sales reports up to date.
//! `projector vector` — keep search by meaning up to date.
//! `projector graph` — keep the fraud graph up to date.
//! `projector social` — keep friends' picks up to date.
//! `projector feed` — keep inboxes and the friends' timeline up to date.
//! `projector rebuild <name>` — empty that one, replay every event, keep running.

use std::sync::Arc;

use adapters::{
    analytics::Analytics, bus::EventBus, feeds::Feeds, graph::Graph, search::SearchIndex,
    social::Social, vectors::Vectors,
};
use embed::Embedder;
use projector::{feed::Feed, vector::Meaning};
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

const PREFIX: &str = "mandi";
const INDEX: &str = "products";
/// Friends live apart from the fraud graph, so either can be rebuilt alone.
const SOCIAL: &str = "mandi-social";
const NAMES: [&str; 6] = ["search", "analytics", "vector", "graph", "social", "feed"];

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
        [name] if NAMES.contains(name) => (false, *name),
        ["rebuild", name] if NAMES.contains(name) => (true, *name),
        _ => {
            eprintln!("usage: projector [rebuild] {}", NAMES.join("|"));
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
    if name == "vector" {
        let dir = std::path::PathBuf::from(var("MODEL_DIR")?);
        let meaning = Meaning {
            vectors: Vectors::connect(&var("QDRANT_URL")?, INDEX, embed::SIZE).await?,
            embedder: Arc::new(Embedder::load(&dir)?),
        };
        if rebuild {
            projector::vector::rebuild(&bus, &meaning, name).await?;
            tracing::info!("meanings cleared; replaying every product event");
        }
        tracing::info!("vector projector running (Ctrl+C to stop)");
        return projector::vector::run(&bus, &meaning, name, shutdown).await;
    }
    if name == "graph" {
        let (user, password) = (var("NEO4J_USER")?, var("NEO4J_PASSWORD")?);
        let graph = Graph::connect(&var("NEO4J_URL")?, &user, &password, PREFIX).await?;
        if rebuild {
            projector::graph::rebuild(&bus, &graph, name).await?;
            tracing::info!("fraud graph cleared; replaying every account event");
        }
        tracing::info!("graph projector running (Ctrl+C to stop)");
        return projector::graph::run(&bus, &graph, name, shutdown).await;
    }
    if name == "social" {
        let (user, password) = (var("NEO4J_USER")?, var("NEO4J_PASSWORD")?);
        let social = Social::connect(&var("NEO4J_URL")?, &user, &password, SOCIAL).await?;
        if rebuild {
            projector::social::rebuild(&bus, &social, name).await?;
            tracing::info!("friends graph cleared; replaying every social event");
        }
        tracing::info!("social projector running (Ctrl+C to stop)");
        return projector::social::run(&bus, &social, name, shutdown).await;
    }
    if name == "feed" {
        let feed = Feed {
            feeds: Feeds::connect(&var("CASSANDRA_ADDR")?, PREFIX).await?,
            pool: sqlx::PgPool::connect(&var("DATABASE_URL")?).await?,
        };
        if rebuild {
            projector::feed::rebuild(&bus, &feed, name).await?;
            tracing::info!("inboxes cleared; replaying every order and social event");
        }
        tracing::info!("feed projector running (Ctrl+C to stop)");
        return projector::feed::run(&bus, &feed, name, shutdown).await;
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
