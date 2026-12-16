//! Reading the event log, one durable consumer per projector (design §7.1).

use std::time::Duration;

use adapters::bus::EventBus;
use async_nats::jetstream::{
    AckKind,
    consumer::{AckPolicy, DeliverPolicy, PullConsumer, pull},
};
use futures::StreamExt;
use tokio::sync::watch;

/// How long a failed event waits before JetStream redelivers it.
const RETRY_DELAY: Duration = Duration::from_secs(2);

/// A derived database that events are written to.
pub(crate) trait Project: Sync {
    /// Applies one event. `Ok(false)` means it was one this projector doesn't
    /// know; an error means it should be tried again.
    fn apply(&self, payload: &[u8]) -> impl Future<Output = anyhow::Result<bool>> + Send;
}

async fn consumer(bus: &EventBus, durable: &str, filters: &[&str]) -> anyhow::Result<PullConsumer> {
    let filters = filters.iter().map(|f| format!("{}.{f}", bus.prefix()));
    let stream = bus.jetstream().get_stream(bus.stream_name()).await?;
    let consumer = stream
        .get_or_create_consumer(
            durable,
            pull::Config {
                durable_name: Some(durable.to_owned()),
                filter_subjects: filters.collect(),
                deliver_policy: DeliverPolicy::All,
                ack_policy: AckPolicy::Explicit,
                // One event in flight at a time keeps updates to the same
                // thing in order, even when one has to be retried.
                max_ack_pending: 1,
                ..Default::default()
            },
        )
        .await?;
    Ok(consumer)
}

/// Feeds every event matching `filter` (like `product.>`) to `target`, until
/// `shutdown` becomes `true` or its sender is dropped. An event is
/// acknowledged only once it has been applied.
pub(crate) async fn run(
    bus: &EventBus,
    durable: &str,
    filter: &str,
    shutdown: watch::Receiver<bool>,
    target: &impl Project,
) -> anyhow::Result<()> {
    run_many(bus, durable, &[filter], shutdown, target).await
}

/// Like [`run`], for events matching any of several filters, still in the
/// order they happened.
pub(crate) async fn run_many(
    bus: &EventBus,
    durable: &str,
    filters: &[&str],
    mut shutdown: watch::Receiver<bool>,
    target: &impl Project,
) -> anyhow::Result<()> {
    let mut messages = consumer(bus, durable, filters).await?.messages().await?;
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
                    tracing::warn!(error = %e, durable, "projector: message stream error");
                    continue;
                }
                None => return Ok(()),
            },
        };
        match target.apply(&msg.payload).await {
            Ok(applied) => {
                if !applied {
                    tracing::warn!(subject = %msg.subject, durable, "projector: skipped unknown event");
                }
                msg.ack()
                    .await
                    .map_err(|e| anyhow::anyhow!("ack failed: {e}"))?;
            }
            Err(e) if e.downcast_ref::<serde_json::Error>().is_some() => {
                // A malformed event will never succeed; retrying would block the stream.
                tracing::error!(subject = %msg.subject, durable, error = %e, "projector: dropping malformed event");
                msg.ack()
                    .await
                    .map_err(|e| anyhow::anyhow!("ack failed: {e}"))?;
            }
            Err(e) => {
                tracing::warn!(subject = %msg.subject, durable, error = %e, "projector: will retry");
                msg.ack_with(AckKind::Nak(Some(RETRY_DELAY)))
                    .await
                    .map_err(|e| anyhow::anyhow!("nak failed: {e}"))?;
            }
        }
    }
}

/// Resets a projector to the start of the event log, so its next run replays
/// everything (design §7.1 "Rebuild").
pub(crate) async fn rewind(bus: &EventBus, durable: &str) -> anyhow::Result<()> {
    let stream = bus.jetstream().get_stream(bus.stream_name()).await?;
    if stream.consumer_info(durable).await.is_ok() {
        stream.delete_consumer(durable).await?;
    }
    Ok(())
}
