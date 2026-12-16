//! The `graph` projector: account links and flags → Neo4j, for fraud checks.

use adapters::{bus::EventBus, graph::Graph};
use domain::{CUSTOMER_LINKED, Event, USER_FLAGGED, USER_UNFLAGGED, UserId};
use serde::Deserialize;
use tokio::sync::watch;

use crate::consume::{self, Project};

#[derive(Deserialize)]
struct About {
    customer_id: UserId,
    #[serde(default)]
    traits: Vec<String>,
}

impl Project for Graph {
    async fn apply(&self, payload: &[u8]) -> anyhow::Result<bool> {
        let event: Event<serde_json::Value> = serde_json::from_slice(payload)?;
        if event.version != 1 {
            return Ok(false);
        }
        let kind = event.kind.as_str();
        if ![CUSTOMER_LINKED, USER_FLAGGED, USER_UNFLAGGED].contains(&kind) {
            return Ok(false);
        }
        let about: About = serde_json::from_value(event.payload)?;
        match kind {
            CUSTOMER_LINKED => self.link(about.customer_id, &about.traits).await?,
            _ => self.flag(about.customer_id, kind == USER_FLAGGED).await?,
        }
        Ok(true)
    }
}

/// Runs until `shutdown` becomes `true` (or its sender is dropped).
pub async fn run(
    bus: &EventBus,
    graph: &Graph,
    durable: &str,
    shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    consume::run(bus, durable, "account.>", shutdown, graph).await
}

/// Empties the graph; the next [`run`] refills it from the event log.
pub async fn rebuild(bus: &EventBus, graph: &Graph, durable: &str) -> anyhow::Result<()> {
    consume::rewind(bus, durable).await?;
    graph.clear().await
}
