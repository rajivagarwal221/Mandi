//! Orders and how the money for one is split (design §7.2).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::DomainError;

/// An order's id. UUID v7, so ids sort by creation time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OrderId(pub Uuid);

impl OrderId {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

/// Flat delivery fee in paise (₹30). Held in the rider pool,
/// then paid to the rider who delivers.
pub const DELIVERY_FEE_PAISE: i64 = 3_000;
/// Platform commission, in percent of the item subtotal, rounded down.
pub const COMMISSION_PERCENT: i64 = 10;

/// Where the money for one order goes. `total` is what the customer pays;
/// `promo` is what Mandi pays on their behalf, from a coupon. Either way
/// `shop + commission + rider == total + promo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Split {
    pub shop: i64,
    pub commission: i64,
    pub rider: i64,
    #[serde(default)]
    pub promo: i64,
    pub total: i64,
}

/// Splits an item subtotal (paise) into shop, commission and delivery.
pub fn split(subtotal: i64) -> Split {
    split_with_promo(subtotal, 0)
}

/// Like `split`, with `promo` paise off what the customer pays, from a
/// coupon. The shop and the rider get exactly what they would without it:
/// Mandi pays the difference.
pub fn split_with_promo(subtotal: i64, promo: i64) -> Split {
    let commission = subtotal * COMMISSION_PERCENT / 100;
    Split {
        shop: subtotal - commission,
        commission,
        rider: DELIVERY_FEE_PAISE,
        promo,
        total: subtotal + DELIVERY_FEE_PAISE - promo,
    }
}

/// How many of one product in a cart or order line: 1 to 99.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quantity(u32);

impl Quantity {
    pub fn new(n: u32) -> Result<Quantity, DomainError> {
        if (1..=99).contains(&n) {
            Ok(Quantity(n))
        } else {
            Err(DomainError::InvalidQuantity)
        }
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderStatus {
    /// Waiting for a Mandi admin to look at it; nothing can be paid yet.
    Held,
    AwaitingPayment,
    Paid,
    /// A rider has picked it up.
    OutForDelivery,
    Delivered,
    Cancelled,
    Expired,
}

impl OrderStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            OrderStatus::Held => "held",
            OrderStatus::AwaitingPayment => "awaiting_payment",
            OrderStatus::Paid => "paid",
            OrderStatus::OutForDelivery => "out_for_delivery",
            OrderStatus::Delivered => "delivered",
            OrderStatus::Cancelled => "cancelled",
            OrderStatus::Expired => "expired",
        }
    }

    pub fn parse(s: &str) -> Option<OrderStatus> {
        [
            OrderStatus::Held,
            OrderStatus::AwaitingPayment,
            OrderStatus::Paid,
            OrderStatus::OutForDelivery,
            OrderStatus::Delivered,
            OrderStatus::Cancelled,
            OrderStatus::Expired,
        ]
        .into_iter()
        .find(|st| st.as_str() == s)
    }

    /// Customers may cancel until a rider picks it up; shop staff only once it's paid
    /// (an unpaid order simply expires).
    pub fn can_cancel(self, by_staff: bool) -> bool {
        match self {
            OrderStatus::Held | OrderStatus::AwaitingPayment => !by_staff,
            OrderStatus::Paid => true,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_gives_shop_commission_and_rider_fee() {
        assert_eq!(
            split(45_000),
            Split {
                shop: 40_500,
                commission: 4_500,
                rider: 3_000,
                promo: 0,
                total: 48_000
            }
        );
    }

    #[test]
    fn a_coupon_comes_out_of_mandis_pocket() {
        let plain = split(45_000);
        let s = split_with_promo(45_000, 13_000);
        assert_eq!((s.shop, s.rider), (plain.shop, plain.rider));
        assert_eq!(s.total, plain.total - 13_000);
        assert_eq!(s.shop + s.commission + s.rider, s.total + s.promo);
    }

    #[test]
    fn commission_rounds_down() {
        let s = split(99);
        assert_eq!((s.commission, s.shop, s.total), (9, 90, 3_099));
    }

    #[test]
    fn quantity_is_1_to_99() {
        assert_eq!(Quantity::new(0), Err(DomainError::InvalidQuantity));
        assert_eq!(Quantity::new(100), Err(DomainError::InvalidQuantity));
        assert_eq!(Quantity::new(3).map(|q| q.get()), Ok(3));
    }

    #[test]
    fn who_may_cancel_when() {
        use OrderStatus::*;
        assert!(Held.can_cancel(false) && !Held.can_cancel(true));
        assert!(AwaitingPayment.can_cancel(false));
        assert!(Paid.can_cancel(false));
        assert!(!AwaitingPayment.can_cancel(true));
        assert!(Paid.can_cancel(true));
        for s in [OutForDelivery, Delivered, Cancelled, Expired] {
            assert!(!s.can_cancel(false) && !s.can_cancel(true), "{s:?}");
        }
    }

    #[test]
    fn status_round_trips_as_text() {
        use OrderStatus::*;
        for s in [
            Held,
            AwaitingPayment,
            Paid,
            OutForDelivery,
            Delivered,
            Cancelled,
            Expired,
        ] {
            assert_eq!(OrderStatus::parse(s.as_str()), Some(s));
        }
        assert_eq!(OrderStatus::parse("lost"), None);
        assert_eq!(AwaitingPayment.as_str(), "awaiting_payment");
    }
}
