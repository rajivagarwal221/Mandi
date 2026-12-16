//! The `feed` projector: order and social events → Cassandra, for inboxes and
//! the friends' timeline.

use adapters::{
    bus::EventBus,
    feeds::{Activity, Feeds, Notice},
    pg::inbox,
};
use domain::{
    Event, NoticeKind, ORDER_APPROVED, ORDER_CANCELLED, ORDER_DELIVERED, ORDER_EXPIRED,
    ORDER_OUT_FOR_DELIVERY, ORDER_PAID, SOCIAL_ASKED, SOCIAL_BEFRIENDED, SOCIAL_ORDERED,
    SOCIAL_SHARING, ShopId, UserId,
};
use serde::Deserialize;
use sqlx::PgPool;
use tokio::sync::watch;
use uuid::Uuid;

use crate::consume::{self, Project};

/// Cassandra, and Postgres to look up who works at a shop.
pub struct Feed {
    pub feeds: Feeds,
    pub pool: PgPool,
}

/// The parts of an order a notice needs. The rest of the event stops here.
#[derive(Deserialize)]
struct Order {
    id: Uuid,
    shop_id: ShopId,
    customer_id: UserId,
    #[serde(default)]
    payment_id: Option<String>,
}

#[derive(Deserialize)]
struct Asked {
    from: UserId,
    to: UserId,
}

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

impl Feed {
    async fn order(&self, event: Event<serde_json::Value>) -> anyhow::Result<()> {
        let to_customer = match event.kind.as_str() {
            ORDER_APPROVED => Some(NoticeKind::OrderApproved),
            ORDER_OUT_FOR_DELIVERY => Some(NoticeKind::OrderOnTheWay),
            ORDER_DELIVERED => Some(NoticeKind::OrderDelivered),
            ORDER_CANCELLED => Some(NoticeKind::OrderCancelled),
            ORDER_EXPIRED => Some(NoticeKind::OrderExpired),
            _ => None,
        };
        if to_customer.is_none() && event.kind != ORDER_PAID {
            // Placing an order isn't news to the person who just placed it.
            return Ok(());
        }
        let order: Order = serde_json::from_value(event.payload)?;
        let notice = |kind| Notice {
            at: event.occurred_at,
            id: event.id,
            kind,
            about: order.id,
            shop: Some(order.shop_id),
        };
        if let Some(kind) = to_customer {
            let who = [order.customer_id];
            self.feeds.notify(&who, &notice(kind)).await?;
        }
        let to_shop = match event.kind.as_str() {
            ORDER_PAID => NoticeKind::ShopOrderPaid,
            // The shop never heard of an order that wasn't paid.
            ORDER_CANCELLED if order.payment_id.is_some() => NoticeKind::ShopOrderCancelled,
            _ => return Ok(()),
        };
        let mut staff = inbox::staff_at(&self.pool, order.shop_id, event.occurred_at).await?;
        if to_customer.is_some() {
            // Someone who ordered from their own shop has just been told.
            staff.retain(|s| *s != order.customer_id);
        }
        self.feeds.notify(&staff, &notice(to_shop)).await
    }

    async fn friend(
        &self,
        event: &Event<serde_json::Value>,
        tell: UserId,
        kind: NoticeKind,
        about: UserId,
    ) -> anyhow::Result<()> {
        let notice = Notice {
            at: event.occurred_at,
            id: event.id,
            kind,
            about: about.0,
            shop: None,
        };
        self.feeds.notify(&[tell], &notice).await
    }
}

impl Project for Feed {
    async fn apply(&self, payload: &[u8]) -> anyhow::Result<bool> {
        let event: Event<serde_json::Value> = serde_json::from_slice(payload)?;
        if event.version != 1 {
            return Ok(false);
        }
        match event.kind.as_str() {
            kind if kind.starts_with("order.") => self.order(event).await?,
            SOCIAL_ASKED => {
                let a: Asked = serde_json::from_value(event.payload.clone())?;
                self.friend(&event, a.to, NoticeKind::FriendAsked, a.from)
                    .await?;
            }
            SOCIAL_BEFRIENDED => {
                let p: Pair = serde_json::from_value(event.payload.clone())?;
                for (tell, about) in [(p.user_a, p.user_b), (p.user_b, p.user_a)] {
                    self.friend(&event, tell, NoticeKind::FriendAdded, about)
                        .await?;
                }
            }
            SOCIAL_SHARING => {
                let s: Sharing = serde_json::from_value(event.payload)?;
                if !s.on {
                    self.feeds.forget(s.user_id).await?;
                }
            }
            SOCIAL_ORDERED => {
                let o: Ordered = serde_json::from_value(event.payload)?;
                let activity = Activity {
                    at: event.occurred_at,
                    id: event.id,
                    person: o.user_id,
                    shop: o.shop_id,
                };
                self.feeds.acted(&activity).await?;
            }
            // Unfriending is checked when a timeline is shown.
            _ => {}
        }
        Ok(true)
    }
}

/// Runs until `shutdown` becomes `true` (or its sender is dropped).
pub async fn run(
    bus: &EventBus,
    feed: &Feed,
    durable: &str,
    shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    consume::run_many(bus, durable, &["order.>", "social.>"], shutdown, feed).await
}

/// Empties both tables; the next [`run`] refills them from the event log.
pub async fn rebuild(bus: &EventBus, feed: &Feed, durable: &str) -> anyhow::Result<()> {
    consume::rewind(bus, durable).await?;
    feed.feeds.clear().await
}
