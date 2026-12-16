//! A shop's stock count, edited at several counters at once, offline or not.
//! It is an Automerge document (design §7.8): any two copies merge into the
//! same result, in any order, any number of times.
//!
//! The document is one flat map, `"<product>/<counter>"` → `"<qty>@<time>"`.
//! Each entry belongs to one counter, so counters never overwrite each other.
//! (With a map per product, two counters adding the same product offline
//! would each create that map, and Automerge would keep only one.)

use automerge::{AutoCommit, ROOT, ReadDoc, ScalarValue, Value, transaction::Transactable};
use uuid::Uuid;

/// The most one counter can report of one product.
pub const MAX_QTY: i64 = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CountError {
    #[error("not a stock count")]
    NotACount,
    #[error("a count must be 0 to 1,00,000")]
    BadQuantity,
}

/// How many of a product one counter found, and when it looked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub product: Uuid,
    pub counter: Uuid,
    pub qty: i64,
    /// Milliseconds since 1970, UTC.
    pub at_ms: i64,
}

pub struct Count(AutoCommit);

impl Default for Count {
    fn default() -> Self {
        Self::new()
    }
}

fn key(product: Uuid, counter: Uuid) -> String {
    format!("{product}/{counter}")
}

fn read(key: &str, value: &Value<'_>) -> Option<Entry> {
    let (product, counter) = key.split_once('/')?;
    let Value::Scalar(value) = value else {
        return None;
    };
    let ScalarValue::Str(text) = value.as_ref() else {
        return None;
    };
    let (qty, at) = text.split_once('@')?;
    Some(Entry {
        product: Uuid::parse_str(product).ok()?,
        counter: Uuid::parse_str(counter).ok()?,
        qty: qty.parse().ok().filter(|q| (0..=MAX_QTY).contains(q))?,
        at_ms: at.parse().ok()?,
    })
}

impl Count {
    pub fn new() -> Count {
        Count(AutoCommit::new())
    }

    /// Reads a saved count. Anything that isn't one is refused.
    pub fn load(bytes: &[u8]) -> Result<Count, CountError> {
        let doc = AutoCommit::load(bytes).map_err(|_| CountError::NotACount)?;
        let count = Count(doc);
        count.check()?;
        Ok(count)
    }

    pub fn save(&mut self) -> Vec<u8> {
        self.0.save()
    }

    fn check(&self) -> Result<(), CountError> {
        for key in self.0.keys(ROOT) {
            let (value, _) = self
                .0
                .get(ROOT, &key)
                .ok()
                .flatten()
                .ok_or(CountError::NotACount)?;
            read(&key, &value).ok_or(CountError::NotACount)?;
        }
        Ok(())
    }

    /// Adds or corrects one counter's number for a product.
    pub fn set(&mut self, e: &Entry) -> Result<(), CountError> {
        if !(0..=MAX_QTY).contains(&e.qty) {
            return Err(CountError::BadQuantity);
        }
        let value = format!("{}@{}", e.qty, e.at_ms);
        self.0
            .put(ROOT, key(e.product, e.counter), value)
            .map_err(|_| CountError::NotACount)?;
        self.0.commit();
        Ok(())
    }

    pub fn remove(&mut self, product: Uuid, counter: Uuid) -> Result<(), CountError> {
        self.0
            .delete(ROOT, key(product, counter))
            .map_err(|_| CountError::NotACount)?;
        self.0.commit();
        Ok(())
    }

    /// Every entry, ordered by product and then counter.
    pub fn entries(&self) -> Vec<Entry> {
        self.0
            .keys(ROOT)
            .filter_map(|key| {
                let (value, _) = self.0.get(ROOT, &key).ok()??;
                read(&key, &value)
            })
            .collect()
    }

    /// Takes in another copy. Says whether that brought anything new; a copy
    /// that isn't a count is refused and changes nothing.
    pub fn merge(&mut self, other: &[u8]) -> Result<bool, CountError> {
        let mut other = Count::load(other)?;
        let mut merged = self.0.clone();
        let before = merged.get_heads();
        merged
            .merge(&mut other.0)
            .map_err(|_| CountError::NotACount)?;
        let new = merged.get_heads() != before;
        let merged = Count(merged);
        merged.check()?;
        *self = merged;
        Ok(new)
    }
}
