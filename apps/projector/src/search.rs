//! The `search` projector: product events → Meilisearch.

use adapters::{bus::EventBus, search::SearchIndex};
use domain::{Event, PRODUCT_DELETED, PRODUCT_UPSERTED, Product, ProductDeleted};
use tokio::sync::watch;

use crate::consume::{self, Project};

impl Project for SearchIndex {
    /// Applies one event to the index. Unknown kinds or versions are skipped
    /// (`Ok(false)`); a failed index write is an error so the event is retried.
    async fn apply(&self, payload: &[u8]) -> anyhow::Result<bool> {
        let event: Event<serde_json::Value> = serde_json::from_slice(payload)?;
        if event.version != 1 {
            return Ok(false);
        }
        match event.kind.as_str() {
            PRODUCT_UPSERTED => {
                let product: Product = serde_json::from_value(event.payload)?;
                self.upsert(&product).await?;
            }
            PRODUCT_DELETED => {
                let gone: ProductDeleted = serde_json::from_value(event.payload)?;
                self.remove(gone.id).await?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// Runs until `shutdown` becomes `true` (or its sender is dropped).
/// Acknowledges an event only after Meilisearch has applied it.
pub async fn run(
    bus: &EventBus,
    index: &SearchIndex,
    durable: &str,
    shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    consume::run(bus, durable, "product.>", shutdown, index).await
}

/// Empties the index and resets the consumer to the start of the stream, so
/// the next [`run`] replays every product event (design §7.1 "Rebuild").
pub async fn rebuild(bus: &EventBus, index: &SearchIndex, durable: &str) -> anyhow::Result<()> {
    consume::rewind(bus, durable).await?;
    index.clear().await
}
