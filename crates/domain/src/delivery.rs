//! Riders' deliveries and where an order goes (design §7.3).

use serde::{Deserialize, Serialize};

use crate::{DomainError, LatLon};

/// How long a rider has to answer an offer.
pub const OFFER_SECS: i32 = 45;
/// After declining or ignoring an offer, how long before the same order may
/// be offered to that rider again.
pub const REOFFER_MINUTES: i32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    /// Waiting for a free rider nearby.
    Searching,
    /// Offered to one rider, who hasn't answered yet.
    Offered,
    /// Accepted: the rider is on the way to the shop.
    Assigned,
    /// The rider has the order.
    PickedUp,
    Delivered,
    Cancelled,
}

impl DeliveryStatus {
    const ALL: [DeliveryStatus; 6] = [
        DeliveryStatus::Searching,
        DeliveryStatus::Offered,
        DeliveryStatus::Assigned,
        DeliveryStatus::PickedUp,
        DeliveryStatus::Delivered,
        DeliveryStatus::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            DeliveryStatus::Searching => "searching",
            DeliveryStatus::Offered => "offered",
            DeliveryStatus::Assigned => "assigned",
            DeliveryStatus::PickedUp => "picked_up",
            DeliveryStatus::Delivered => "delivered",
            DeliveryStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<DeliveryStatus> {
        Self::ALL.into_iter().find(|d| d.as_str() == s)
    }

    /// The customer may see where the rider is only while they are on the job.
    pub fn shares_position(self) -> bool {
        matches!(self, DeliveryStatus::Assigned | DeliveryStatus::PickedUp)
    }
}

/// Where an order is delivered.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DropOff {
    pub address: String,
    pub at: LatLon,
}

impl DropOff {
    /// The address is trimmed and must be 1 to 200 characters.
    pub fn new(address: &str, at: LatLon) -> Result<DropOff, DomainError> {
        let address = address.trim();
        if address.is_empty() || address.chars().count() > 200 {
            return Err(DomainError::InvalidAddress);
        }
        Ok(DropOff {
            address: address.to_owned(),
            at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_is_shared_only_on_the_job() {
        use DeliveryStatus::*;
        for s in DeliveryStatus::ALL {
            assert_eq!(
                s.shares_position(),
                matches!(s, Assigned | PickedUp),
                "{s:?}"
            );
            assert_eq!(DeliveryStatus::parse(s.as_str()), Some(s));
        }
    }

    #[test]
    fn address_is_trimmed_and_bounded() {
        let at = LatLon::new(19.0, 72.8).unwrap();
        assert_eq!(
            DropOff::new("  12 Hill Road ", at).unwrap().address,
            "12 Hill Road"
        );
        assert_eq!(DropOff::new("   ", at), Err(DomainError::InvalidAddress));
        assert_eq!(
            DropOff::new(&"x".repeat(201), at),
            Err(DomainError::InvalidAddress)
        );
    }
}
