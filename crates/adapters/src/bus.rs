//! NATS JetStream: the owner of event history (design §6, row 11; §7.1).

use async_nats::jetstream::{self, Context, stream};
use domain::Event;
use serde::Serialize;

#[derive(Clone)]
pub struct EventBus {
    js: Context,
    prefix: String,
    stream: String,
}

impl EventBus {
    /// Ensures the stream `PREFIX` capturing `prefix.>` exists. Production uses
    /// the prefix `mandi`; tests use a unique one so they never share events.
    pub async fn connect(client: async_nats::Client, prefix: &str) -> anyhow::Result<EventBus> {
        let js = jetstream::new(client);
        let stream = prefix.to_uppercase();
        js.get_or_create_stream(stream::Config {
            name: stream.clone(),
            subjects: vec![format!("{prefix}.>")],
            storage: stream::StorageType::File,
            ..Default::default()
        })
        .await?;
        Ok(EventBus {
            js,
            prefix: prefix.to_owned(),
            stream,
        })
    }

    /// Publishes to `{prefix}.{kind}` and waits for JetStream to store it.
    pub async fn publish<T: Serialize>(&self, event: &Event<T>) -> anyhow::Result<()> {
        let subject = format!("{}.{}", self.prefix, event.kind);
        let payload = serde_json::to_vec(event)?;
        self.js.publish(subject, payload.into()).await?.await?;
        Ok(())
    }

    /// Publishes already-serialised bytes to `{prefix}.{subject}` with
    /// `Nats-Msg-Id` = `msg_id`, so JetStream drops a re-send of the same
    /// message (the relay retrying after a crash). Returns whether it was a
    /// duplicate.
    pub async fn publish_raw(
        &self,
        subject: &str,
        msg_id: uuid::Uuid,
        payload: Vec<u8>,
    ) -> anyhow::Result<bool> {
        let mut headers = async_nats::HeaderMap::new();
        headers.insert("Nats-Msg-Id", msg_id.to_string().as_str());
        let ack = self
            .js
            .publish_with_headers(
                format!("{}.{subject}", self.prefix),
                headers,
                payload.into(),
            )
            .await?
            .await?;
        Ok(ack.duplicate)
    }

    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    pub fn stream_name(&self) -> &str {
        &self.stream
    }

    pub fn jetstream(&self) -> &Context {
        &self.js
    }
}
