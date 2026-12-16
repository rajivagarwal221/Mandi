//! The `vector` projector: product events → Qdrant, for search by meaning.

use std::sync::Arc;

use adapters::{bus::EventBus, vectors::Vectors};
use domain::{Event, PRODUCT_DELETED, PRODUCT_UPSERTED, Product, ProductDeleted};
use embed::Embedder;
use tokio::sync::watch;

use crate::consume::{self, Project};

/// Qdrant, and the model that makes the vectors kept in it.
#[derive(Clone)]
pub struct Meaning {
    pub vectors: Vectors,
    pub embedder: Arc<Embedder>,
}

impl Project for Meaning {
    async fn apply(&self, payload: &[u8]) -> anyhow::Result<bool> {
        let event: Event<serde_json::Value> = serde_json::from_slice(payload)?;
        if event.version != 1 {
            return Ok(false);
        }
        match event.kind.as_str() {
            PRODUCT_UPSERTED => {
                let product: Product = serde_json::from_value(event.payload)?;
                let (model, text) = (self.embedder.clone(), Vectors::text(&product));
                let vector = tokio::task::spawn_blocking(move || model.embed(&text)).await??;
                self.vectors.upsert(&product, vector).await?;
            }
            PRODUCT_DELETED => {
                let gone: ProductDeleted = serde_json::from_value(event.payload)?;
                self.vectors.remove(gone.id).await?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// Runs until `shutdown` becomes `true` (or its sender is dropped).
pub async fn run(
    bus: &EventBus,
    meaning: &Meaning,
    durable: &str,
    shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    consume::run(bus, durable, "product.>", shutdown, meaning).await
}

/// Empties Qdrant; the next [`run`] refills it from the event log.
pub async fn rebuild(bus: &EventBus, meaning: &Meaning, durable: &str) -> anyhow::Result<()> {
    consume::rewind(bus, durable).await?;
    meaning.vectors.clear(embed::SIZE).await
}
