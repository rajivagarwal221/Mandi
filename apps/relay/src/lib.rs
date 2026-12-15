//! Outbox → NATS: publishes what Postgres committed, in commit order (design §7.1).

use adapters::{bus::EventBus, pg::orders};
use sqlx::PgPool;

/// Publishes up to `batch` unsent outbox rows, oldest first, each with
/// `Nats-Msg-Id` = its row id, then marks them sent. Returns how many were
/// published. Stops at the first failure so order is never broken; the
/// unsent rows go again on the next call.
pub async fn run_once(pool: &PgPool, bus: &EventBus, batch: i64) -> anyhow::Result<usize> {
    let rows = orders::unsent(pool, batch).await?;
    let mut sent = Vec::with_capacity(rows.len());
    for row in &rows {
        let payload = serde_json::to_vec(&row.payload)?;
        bus.publish_raw(&row.subject, row.id, payload).await?;
        sent.push(row.id);
    }
    if !sent.is_empty() {
        orders::mark_sent(pool, &sent).await?;
    }
    Ok(sent.len())
}
