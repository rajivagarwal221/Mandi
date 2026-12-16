use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{PricePaise, ProductId, ProductTitle};

const LINES_MAX: usize = 100;
const QTY_MAX: i32 = 999;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PaidBy {
    Cash,
    Upi,
}

impl PaidBy {
    /// The value stored in `counter_sales.paid_by`.
    pub fn as_str(self) -> &'static str {
        match self {
            PaidBy::Cash => "cash",
            PaidBy::Upi => "upi",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaleLine {
    pub product_id: ProductId,
    pub title: String,
    /// What the customer paid for one, from the counter's own price list.
    pub price_paise: i64,
    pub qty: i32,
}

/// Something sold at a shop's counter. The counter makes the id, so sending
/// the same sale again never records it twice (design §7.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CounterSale {
    pub id: Uuid,
    pub sold_at: DateTime<Utc>,
    pub paid_by: PaidBy,
    pub lines: Vec<SaleLine>,
}

impl CounterSale {
    /// Checked at the counter before saving and again by the API, so the API
    /// has no reason to refuse a sale the counter accepted.
    pub fn is_valid(&self) -> bool {
        let mut seen = HashSet::new();
        (1..=LINES_MAX).contains(&self.lines.len())
            && self.lines.iter().all(|l| {
                seen.insert(l.product_id)
                    && (1..=QTY_MAX).contains(&l.qty)
                    && PricePaise::new(l.price_paise).is_ok()
                    && ProductTitle::parse(&l.title).is_ok()
            })
    }

    pub fn total_paise(&self) -> i64 {
        self.lines
            .iter()
            .map(|l| l.price_paise * i64::from(l.qty))
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sale(lines: &[(u128, i64, i32)]) -> CounterSale {
        CounterSale {
            id: Uuid::now_v7(),
            sold_at: Utc::now(),
            paid_by: PaidBy::Cash,
            lines: lines
                .iter()
                .map(|&(id, price_paise, qty)| SaleLine {
                    product_id: ProductId(Uuid::from_u128(id)),
                    title: "Red roses".to_owned(),
                    price_paise,
                    qty,
                })
                .collect(),
        }
    }

    #[test]
    fn only_sensible_sales_are_valid() {
        let ok = sale(&[(1, 45_000, 2), (2, 100, 999)]);
        assert!(ok.is_valid());
        assert_eq!(ok.total_paise(), 90_000 + 99_900);
        for bad in [
            sale(&[]),
            sale(&[(1, 45_000, 0)]),
            sale(&[(1, 45_000, 1000)]),
            sale(&[(1, 0, 1)]),
            sale(&[(1, 100, 1), (1, 100, 1)]),
            sale(&(0..101).map(|n| (n, 100, 1)).collect::<Vec<_>>()),
        ] {
            assert!(!bad.is_valid());
        }
    }
}
