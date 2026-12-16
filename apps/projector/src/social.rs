//! The `social` projector: friendships and shared orders → Neo4j, for friends'
//! picks.

use adapters::{bus::EventBus, social::Social};
use domain::{
    Event, SOCIAL_ASKED, SOCIAL_BEFRIENDED, SOCIAL_ORDERED, SOCIAL_SHARING, SOCIAL_UNFRIENDED,
    ShopId, UserId,
};
use serde::Deserialize;
use tokio::sync::watch;

use crate::consume::{self, Project};

#[derive(Deserialize)]
struct Pair {
    user_a: UserId,
    user_b: UserId,
}

#[derive(Deserialize)]
struct Sharing {
    user_id: UserId,
    on: bool,
}

#[derive(Deserialize)]
struct Ordered {
    user_id: UserId,
    shop_id: ShopId,
}

impl Project for Social {
    async fn apply(&self, payload: &[u8]) -> anyhow::Result<bool> {
        let event: Event<serde_json::Value> = serde_json::from_slice(payload)?;
        if event.version != 1 {
            return Ok(false);
        }
        match event.kind.as_str() {
            SOCIAL_BEFRIENDED => {
                let p: Pair = serde_json::from_value(event.payload)?;
                self.befriend(p.user_a, p.user_b).await?;
            }
            SOCIAL_UNFRIENDED => {
                let p: Pair = serde_json::from_value(event.payload)?;
                self.unfriend(p.user_a, p.user_b).await?;
            }
            SOCIAL_SHARING => {
                let s: Sharing = serde_json::from_value(event.payload)?;
                // Switching on shows nothing from before: there is nothing.
                if !s.on {
                    self.forget_orders(s.user_id).await?;
                }
            }
            SOCIAL_ORDERED => {
                let o: Ordered = serde_json::from_value(event.payload)?;
                self.ordered(o.user_id, o.shop_id, event.occurred_at)
                    .await?;
            }
            // Only a question so far; the inbox is what cares.
            SOCIAL_ASKED => {}
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// Runs until `shutdown` becomes `true` (or its sender is dropped).
pub async fn run(
    bus: &EventBus,
    social: &Social,
    durable: &str,
    shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    consume::run(bus, durable, "social.>", shutdown, social).await
}

/// Empties the graph; the next [`run`] refills it from the event log.
pub async fn rebuild(bus: &EventBus, social: &Social, durable: &str) -> anyhow::Result<()> {
    consume::rewind(bus, durable).await?;
    social.clear().await
}
