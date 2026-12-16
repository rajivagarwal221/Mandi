use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PRODUCT_UPSERTED: &str = "product.upserted";
pub const PRODUCT_DELETED: &str = "product.deleted";
pub const ORDER_PLACED: &str = "order.placed";
/// An admin let a held order go ahead to payment.
pub const ORDER_APPROVED: &str = "order.approved";
/// An account used an address, device or UPI id (as keyed hashes).
pub const CUSTOMER_LINKED: &str = "account.linked";
pub const USER_FLAGGED: &str = "account.flagged";
pub const USER_UNFLAGGED: &str = "account.unflagged";
/// Someone sent a friend request.
pub const SOCIAL_ASKED: &str = "social.asked";
/// Two people became friends, or stopped being friends.
pub const SOCIAL_BEFRIENDED: &str = "social.befriended";
pub const SOCIAL_UNFRIENDED: &str = "social.unfriended";
/// Someone started or stopped letting friends see where they order.
pub const SOCIAL_SHARING: &str = "social.sharing";
/// Someone who was sharing at that moment had an order delivered. Nothing is
/// written for anyone else.
pub const SOCIAL_ORDERED: &str = "social.ordered";
pub const ORDER_PAID: &str = "order.paid";
pub const ORDER_OUT_FOR_DELIVERY: &str = "order.out_for_delivery";
pub const DELIVERY_ASSIGNED: &str = "delivery.assigned";
/// The rider gave the order back, or went silent, before collecting it.
pub const DELIVERY_RELEASED: &str = "delivery.released";
pub const RIDER_ON_DUTY: &str = "rider.on_duty";
pub const RIDER_OFF_DUTY: &str = "rider.off_duty";
pub const ORDER_DELIVERED: &str = "order.delivered";
pub const ORDER_CANCELLED: &str = "order.cancelled";
pub const ORDER_EXPIRED: &str = "order.expired";

/// The envelope every domain event travels in (design §7.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event<T> {
    pub id: Uuid,
    pub kind: String,
    pub version: u16,
    pub occurred_at: DateTime<Utc>,
    pub aggregate_id: Uuid,
    pub payload: T,
}

impl<T> Event<T> {
    /// A version-1 event with a fresh time-ordered id, stamped now.
    pub fn new(kind: &str, aggregate_id: Uuid, payload: T) -> Event<T> {
        Event {
            id: Uuid::now_v7(),
            kind: kind.to_owned(),
            version: 1,
            occurred_at: Utc::now(),
            aggregate_id,
            payload,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Event, ProductDeleted, ProductId, ShopId};

    #[test]
    fn event_roundtrips_json() {
        let id = ProductId::new();
        let event = Event::new(
            "product.deleted",
            id.0,
            ProductDeleted {
                id,
                shop_id: ShopId::new(),
            },
        );
        assert_eq!(event.version, 1);
        let json = serde_json::to_string(&event).unwrap();
        let back: Event<ProductDeleted> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, event);
    }
}
