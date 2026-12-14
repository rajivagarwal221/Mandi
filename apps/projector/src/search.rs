//! The `search` projector: product events → Meilisearch.

use std::time::Duration;

use adapters::{bus::EventBus, search::SearchIndex};
use async_nats::jetstream::{
    AckKind,
    consumer::{AckPolicy, DeliverPolicy, PullConsumer, pull},
};
use domain::{Event, PRODUCT_DELETED, PRODUCT_UPSERTED, Product, ProductDeleted};
use futures::StreamExt;
use tokio::sync::watch;

/// How long a failed event waits before JetStream redelivers it.
const RETRY_DELAY: Duration = Duration::from_secs(2);

async fn consumer(bus: &EventBus, durable: &str) -> anyhow::Result<PullConsumer> {
    let stream = bus.jetstream().get_stream(bus.stream_name()).await?;
    let consumer = stream
        .get_or_create_consumer(
            durable,
            pull::Config {
                durable_name: Some(durable.to_owned()),
                filter_subject: format!("{}.product.>", bus.prefix()),
                deliver_policy: DeliverPolicy::All,
                ack_policy: AckPolicy::Explicit,
                // One event in flight at a time keeps updates to the same
                // product in order, even when one has to be retried.
                max_ack_pending: 1,
                ..Default::default()
            },
        )
        .await?;
    Ok(consumer)
}

/// Applies one event to the index. Unknown kinds or versions are skipped
/// (`Ok(false)`); a failed index write is an error so the event is retried.
async fn apply(index: &SearchIndex, payload: &[u8]) -> anyhow::Result<bool> {
    let event: Event<serde_json::Value> = serde_json::from_slice(payload)?;
    if event.version != 1 {
        return Ok(false);
    }
    match event.kind.as_str() {
        PRODUCT_UPSERTED => {
            let product: Product = serde_json::from_value(event.payload)?;
            index.upsert(&product).await?;
        }
        PRODUCT_DELETED => {
            let gone: ProductDeleted = serde_json::from_value(event.payload)?;
            index.remove(gone.id).await?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Runs until `shutdown` becomes `true` (or its sender is dropped).
/// Acknowledges an event only after Meilisearch has applied it.
pub async fn run(
    bus: &EventBus,
    index: &SearchIndex,
    durable: &str,
    mut shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let mut messages = consumer(bus, durable).await?.messages().await?;
    loop {
        if *shutdown.borrow() {
            return Ok(());
        }
        let msg = tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() { return Ok(()); }
                continue;
            }
            next = messages.next() => match next {
                Some(Ok(msg)) => msg,
                Some(Err(e)) => {
                    tracing::warn!(error = %e, "search projector: message stream error");
                    continue;
                }
                None => return Ok(()),
            },
        };
        match apply(index, &msg.payload).await {
            Ok(applied) => {
                if !applied {
                    tracing::warn!(subject = %msg.subject, "search projector: skipped unknown event");
                }
                msg.ack()
                    .await
                    .map_err(|e| anyhow::anyhow!("ack failed: {e}"))?;
            }
            Err(e) if e.downcast_ref::<serde_json::Error>().is_some() => {
                // A malformed event will never succeed; retrying would block the stream.
                tracing::error!(subject = %msg.subject, error = %e, "search projector: dropping malformed event");
                msg.ack()
                    .await
                    .map_err(|e| anyhow::anyhow!("ack failed: {e}"))?;
            }
            Err(e) => {
                tracing::warn!(subject = %msg.subject, error = %e, "search projector: will retry");
                msg.ack_with(AckKind::Nak(Some(RETRY_DELAY)))
                    .await
                    .map_err(|e| anyhow::anyhow!("nak failed: {e}"))?;
            }
        }
    }
}

/// Empties the index and resets the consumer to the start of the stream, so
/// the next [`run`] replays every product event (design §7.1 "Rebuild").
pub async fn rebuild(bus: &EventBus, index: &SearchIndex, durable: &str) -> anyhow::Result<()> {
    let stream = bus.jetstream().get_stream(bus.stream_name()).await?;
    if stream.consumer_info(durable).await.is_ok() {
        stream.delete_consumer(durable).await?;
    }
    index.clear().await
}
