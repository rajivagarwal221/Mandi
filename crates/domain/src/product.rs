use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{DomainError, ShopId};

const TITLE_MAX: usize = 120;
const DESCRIPTION_MAX: usize = 2000;
const PRICE_MAX_PAISE: i64 = 10_000_000; // ₹1,00,000
const ATTRIBUTES_MAX: usize = 20;
const ATTRIBUTE_KEY_MAX: usize = 40;
const ATTRIBUTE_VALUE_MAX: usize = 200;

/// Identifies a product. Owned by MongoDB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProductId(pub Uuid);

impl ProductId {
    pub fn new() -> ProductId {
        ProductId(Uuid::now_v7())
    }
}

impl Default for ProductId {
    fn default() -> Self {
        ProductId::new()
    }
}

/// A product's name, trimmed, 1 to 120 characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductTitle(String);

impl ProductTitle {
    pub fn parse(raw: &str) -> Result<ProductTitle, DomainError> {
        let title = raw.trim();
        if (1..=TITLE_MAX).contains(&title.chars().count()) {
            Ok(ProductTitle(title.to_owned()))
        } else {
            Err(DomainError::InvalidTitle)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A product description, trimmed, at most 2000 characters (may be empty).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Description(String);

impl Description {
    pub fn parse(raw: &str) -> Result<Description, DomainError> {
        let text = raw.trim();
        if text.chars().count() <= DESCRIPTION_MAX {
            Ok(Description(text.to_owned()))
        } else {
            Err(DomainError::DescriptionTooLong)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A price in paise (₹1 = 100 paise), from 1 paisa to ₹1,00,000.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PricePaise(i64);

impl PricePaise {
    pub fn new(paise: i64) -> Result<PricePaise, DomainError> {
        if (1..=PRICE_MAX_PAISE).contains(&paise) {
            Ok(PricePaise(paise))
        } else {
            Err(DomainError::InvalidPrice)
        }
    }

    pub fn get(self) -> i64 {
        self.0
    }
}

/// The printed maximum retail price, shown struck through with the "% off"
/// it gives. Only allowed above the selling price, so a discount is always
/// real: a shop can't show "₹100 ₹100, 0% off".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mrp(i64);

impl Mrp {
    pub fn new(paise: i64, price: PricePaise) -> Result<Mrp, DomainError> {
        if paise > price.get() && paise <= PRICE_MAX_PAISE {
            Ok(Mrp(paise))
        } else {
            Err(DomainError::InvalidMrp)
        }
    }

    pub fn get(self) -> i64 {
        self.0
    }

    /// Whole percent off, rounded down, so it never claims more than it gives.
    pub fn percent_off(self, price: PricePaise) -> i64 {
        (self.0 - price.get()) * 100 / self.0
    }
}

/// Shop-type-specific details ("colour" = "red", "serves" = "2").
/// At most 20 entries; keys 1–40 characters, values at most 200, both trimmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attributes(BTreeMap<String, String>);

impl Attributes {
    pub fn parse(raw: BTreeMap<String, String>) -> Result<Attributes, DomainError> {
        if raw.len() > ATTRIBUTES_MAX {
            return Err(DomainError::InvalidAttributes);
        }
        let mut clean = BTreeMap::new();
        for (k, v) in raw {
            let (k, v) = (k.trim(), v.trim());
            let key_ok = (1..=ATTRIBUTE_KEY_MAX).contains(&k.chars().count());
            let value_ok = v.chars().count() <= ATTRIBUTE_VALUE_MAX;
            if !key_ok || !value_ok || clean.insert(k.to_owned(), v.to_owned()).is_some() {
                return Err(DomainError::InvalidAttributes);
            }
        }
        Ok(Attributes(clean))
    }

    pub fn into_inner(self) -> BTreeMap<String, String> {
        self.0
    }
}

/// A product as stored and published. Image entries are object keys
/// (`products/{id}/{uuid}.{ext}`), served at `/images/{key}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Product {
    pub id: ProductId,
    pub shop_id: ShopId,
    pub title: String,
    pub description: String,
    pub price_paise: i64,
    /// The printed MRP, when the shop gives one; always above `price_paise`.
    #[serde(default)]
    pub mrp_paise: Option<i64>,
    pub attributes: BTreeMap<String, String>,
    pub images: Vec<String>,
    pub updated_at: DateTime<Utc>,
}

/// Payload of a `product.deleted` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductDeleted {
    pub id: ProductId,
    pub shop_id: ShopId,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::{Attributes, DomainError, Mrp, PricePaise, ProductTitle};

    #[test]
    fn mrp_must_be_above_the_price() {
        let price = PricePaise::new(8_000).unwrap();
        for bad in [8_000, 7_999, 0, 10_000_001] {
            assert_eq!(Mrp::new(bad, price).unwrap_err(), DomainError::InvalidMrp);
        }
        let mrp = Mrp::new(10_000, price).unwrap();
        assert_eq!(mrp.percent_off(price), 20);
        // ₹99.01 on ₹100 is 0.99% off: it shows as 0%, never rounded up.
        let near = PricePaise::new(9_901).unwrap();
        assert_eq!(Mrp::new(10_000, near).unwrap().percent_off(near), 0);
    }

    #[test]
    fn title_trims_and_limits() {
        assert_eq!(
            ProductTitle::parse("  Red roses ").unwrap().as_str(),
            "Red roses"
        );
        assert_eq!(
            ProductTitle::parse("  ").unwrap_err(),
            DomainError::InvalidTitle
        );
        assert_eq!(
            ProductTitle::parse(&"a".repeat(121)).unwrap_err(),
            DomainError::InvalidTitle
        );
        assert!(ProductTitle::parse(&"a".repeat(120)).is_ok());
    }

    #[test]
    fn price_bounds() {
        for bad in [0, -1, 10_000_001] {
            assert_eq!(PricePaise::new(bad).unwrap_err(), DomainError::InvalidPrice);
        }
        assert_eq!(PricePaise::new(1).unwrap().get(), 1);
        assert_eq!(PricePaise::new(10_000_000).unwrap().get(), 10_000_000);
    }

    #[test]
    fn attributes_limits() {
        let many: BTreeMap<String, String> =
            (0..21).map(|i| (format!("k{i}"), "v".to_owned())).collect();
        assert_eq!(
            Attributes::parse(many).unwrap_err(),
            DomainError::InvalidAttributes
        );
        let empty_key = BTreeMap::from([("  ".to_owned(), "v".to_owned())]);
        assert_eq!(
            Attributes::parse(empty_key).unwrap_err(),
            DomainError::InvalidAttributes
        );
        let long_key = BTreeMap::from([("k".repeat(41), "v".to_owned())]);
        assert_eq!(
            Attributes::parse(long_key).unwrap_err(),
            DomainError::InvalidAttributes
        );
        let ok = BTreeMap::from([(" colour ".to_owned(), " red ".to_owned())]);
        assert_eq!(
            Attributes::parse(ok).unwrap().into_inner(),
            BTreeMap::from([("colour".to_owned(), "red".to_owned())])
        );
    }
}
