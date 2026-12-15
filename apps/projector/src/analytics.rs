//! The `analytics` projector: delivered orders → ClickHouse sales facts.

use adapters::{
    analytics::{Analytics, Sale, SoldLine},
    bus::EventBus,
};
use domain::{Event, ORDER_DELIVERED, OrderId, ProductId, ShopId, ZoneId};
use serde::Deserialize;
use tokio::sync::watch;

use crate::consume::{self, Project};

/// The parts of an order a report needs. The customer, their address and
/// their payment are in the event too, and stop here.
#[derive(Deserialize)]
struct Sold {
    id: OrderId,
    shop_id: ShopId,
    /// Missing on events from before Phase 4.
    #[serde(default)]
    zone_id: Option<ZoneId>,
    lines: Vec<Line>,
}

#[derive(Deserialize)]
struct Line {
    product_id: ProductId,
    title: String,
    price_paise: i64,
    qty: u32,
}

impl Project for Analytics {
    async fn apply(&self, payload: &[u8]) -> anyhow::Result<bool> {
        let event: Event<serde_json::Value> = serde_json::from_slice(payload)?;
        if event.version != 1 || event.kind != ORDER_DELIVERED {
            return Ok(false);
        }
        let order: Sold = serde_json::from_value(event.payload)?;
        let sale = Sale {
            order: order.id,
            shop: order.shop_id,
            zone: order.zone_id,
            delivered_at: event.occurred_at,
            lines: order
                .lines
                .into_iter()
                .map(|l| SoldLine {
                    product: l.product_id,
                    title: l.title,
                    qty: l.qty,
                    price_paise: l.price_paise,
                })
                .collect(),
        };
        self.record(&sale).await?;
        Ok(true)
    }
}

/// Runs until `shutdown` becomes `true` (or its sender is dropped).
pub async fn run(
    bus: &EventBus,
    analytics: &Analytics,
    durable: &str,
    shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    consume::run(bus, durable, ORDER_DELIVERED, shutdown, analytics).await
}

/// Empties the sales table; the next [`run`] refills it from the event log.
pub async fn rebuild(bus: &EventBus, analytics: &Analytics, durable: &str) -> anyhow::Result<()> {
    consume::rewind(bus, durable).await?;
    analytics.clear().await
}
