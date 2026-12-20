//! Coupons: discounts Mandi pays for out of its commission. The shop and the
//! rider are paid in full whatever the customer saves.

use serde::{Deserialize, Serialize};

use crate::{DELIVERY_FEE_PAISE, DomainError};

/// The smallest amount Razorpay takes, so the least an order can cost.
pub const MIN_TOTAL_PAISE: i64 = 100;
/// The most one coupon can take off the items: ₹1,000.
pub const MAX_ITEMS_OFF_PAISE: i64 = 100_000;

/// What a customer types: 3 to 20 letters and digits, kept in capitals.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CouponCode(String);

impl CouponCode {
    pub fn new(raw: &str) -> Result<CouponCode, DomainError> {
        let code = raw.trim().to_ascii_uppercase();
        let ok = (3..=20).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric());
        if ok {
            Ok(CouponCode(code))
        } else {
            Err(DomainError::InvalidCoupon)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The terms of a coupon. Whether it is switched on, still running and not
/// yet used by this customer is the database's to answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coupon {
    pub code: CouponCode,
    /// Off the items, 0 to 90.
    pub percent_off: i16,
    /// The most the percent can take off, in paise.
    pub max_off_paise: i64,
    /// The items must come to at least this.
    pub min_subtotal_paise: i64,
    /// Mandi pays the rider's fee too.
    pub free_delivery: bool,
}

/// Why a coupon can't be used on this cart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The items come to less than the coupon's minimum.
    BelowMinimum,
}

impl Coupon {
    /// Checks the terms an admin typed. A coupon must give something.
    pub fn new(
        code: CouponCode,
        percent_off: i16,
        max_off_paise: i64,
        min_subtotal_paise: i64,
        free_delivery: bool,
    ) -> Result<Coupon, DomainError> {
        let percent_ok = (0..=90).contains(&percent_off);
        let cap_ok = if percent_off > 0 {
            (100..=MAX_ITEMS_OFF_PAISE).contains(&max_off_paise)
        } else {
            max_off_paise == 0
        };
        let min_ok = (0..=10_000_000).contains(&min_subtotal_paise);
        if !(percent_ok && cap_ok && min_ok && (percent_off > 0 || free_delivery)) {
            return Err(DomainError::InvalidCoupon);
        }
        Ok(Coupon {
            code,
            percent_off,
            max_off_paise,
            min_subtotal_paise,
            free_delivery,
        })
    }

    /// Paise off an order whose items come to `subtotal`: the percent of the
    /// items (rounded down, at most the cap), plus the delivery fee when
    /// delivery is free. Never so much that the order costs under ₹1.
    pub fn discount(&self, subtotal: i64) -> Result<i64, Refusal> {
        if subtotal < self.min_subtotal_paise {
            return Err(Refusal::BelowMinimum);
        }
        let items = (subtotal * i64::from(self.percent_off) / 100).min(self.max_off_paise);
        let delivery = if self.free_delivery {
            DELIVERY_FEE_PAISE
        } else {
            0
        };
        let most = (subtotal + DELIVERY_FEE_PAISE - MIN_TOTAL_PAISE).max(0);
        Ok((items + delivery).min(most))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coupon(percent: i16, cap: i64, min: i64, free: bool) -> Coupon {
        Coupon::new(CouponCode::new("save").unwrap(), percent, cap, min, free).unwrap()
    }

    #[test]
    fn codes_are_letters_and_digits_in_capitals() {
        assert_eq!(
            CouponCode::new(" welcome50 ").unwrap().as_str(),
            "WELCOME50"
        );
        assert!(CouponCode::new("AB").is_err());
        assert!(CouponCode::new("HALF-OFF").is_err());
        assert!(CouponCode::new(&"A".repeat(21)).is_err());
    }

    #[test]
    fn percent_is_rounded_down_and_capped() {
        // 20% of ₹333.33 is ₹66.666, so ₹66.66.
        assert_eq!(coupon(20, 10_000, 0, false).discount(33_333), Ok(6_666));
        // 50% of ₹450 is ₹225, capped at ₹100.
        assert_eq!(coupon(50, 10_000, 0, false).discount(45_000), Ok(10_000));
    }

    #[test]
    fn free_delivery_adds_the_fee() {
        assert_eq!(
            coupon(0, 0, 0, true).discount(45_000),
            Ok(DELIVERY_FEE_PAISE)
        );
        assert_eq!(
            coupon(10, 5_000, 0, true).discount(20_000),
            Ok(2_000 + DELIVERY_FEE_PAISE)
        );
    }

    #[test]
    fn minimum_order_is_enforced() {
        let c = coupon(10, 5_000, 20_000, false);
        assert_eq!(c.discount(19_999), Err(Refusal::BelowMinimum));
        assert_eq!(c.discount(20_000), Ok(2_000));
    }

    #[test]
    fn an_order_never_costs_under_one_rupee() {
        // 90% off a ₹1 item plus free delivery would leave nothing to pay.
        let d = coupon(90, 10_000, 0, true).discount(100).unwrap();
        assert_eq!(100 + DELIVERY_FEE_PAISE - d, MIN_TOTAL_PAISE);
    }

    #[test]
    fn a_coupon_must_give_something_within_limits() {
        let code = || CouponCode::new("SAVE").unwrap();
        assert!(Coupon::new(code(), 0, 0, 0, false).is_err());
        assert!(Coupon::new(code(), 91, 10_000, 0, false).is_err());
        assert!(Coupon::new(code(), 10, 0, 0, false).is_err()); // percent needs a cap
        assert!(Coupon::new(code(), 10, MAX_ITEMS_OFF_PAISE + 1, 0, false).is_err());
        assert!(Coupon::new(code(), 0, 500, 0, true).is_err()); // a cap with no percent
        assert!(Coupon::new(code(), 10, 5_000, -1, false).is_err());
    }
}
