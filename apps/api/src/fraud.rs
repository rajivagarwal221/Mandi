//! Deciding whether an admin should look at an order before it can be paid
//! for (design §7.6). It only ever holds an order, never refuses one, and the
//! customer isn't told why.

use std::time::Duration;

use adapters::{graph::Graph, pg::holds};
use domain::{DropOff, UserId, ZoneId};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use uuid::Uuid;

use crate::{error::ApiError, state::AppState};

/// A customer's orders over 24 hours reach this before the graph is asked.
/// Adding up a day stops one big order being split into small ones.
pub const BIG_SPEND_PAISE: i64 = 200_000;
/// Checkout waits no longer than this for the graph.
const PATIENCE: Duration = Duration::from_secs(2);

/// The fraud graph, and the key that turns addresses and devices into codes
/// nobody can read back.
#[derive(Clone)]
pub struct Fraud {
    pub graph: Graph,
    pub key: String,
}

impl Fraud {
    fn hash(&self, kind: &str, value: &str) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.key.as_bytes())
            .expect("HMAC takes a key of any length");
        mac.update(format!("{kind}:{value}").as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }

    /// "12, Hill Road" and "12 hill road" are the same place, if they are in
    /// the same zone.
    pub fn address(&self, drop: &DropOff, zone: ZoneId) -> String {
        let plain: String = drop
            .address
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect();
        self.hash("address", &format!("{}:{plain}", zone.0))
    }

    pub fn device(&self, id: Uuid) -> String {
        self.hash("device", &id.to_string())
    }

    pub fn upi(&self, id: &str) -> String {
        self.hash("upi", &id.trim().to_lowercase())
    }
}

/// Why an admin should look at this order first, if they should.
pub async fn review(
    state: &AppState,
    customer: UserId,
    total_paise: i64,
    traits: &[String],
) -> Result<Option<String>, ApiError> {
    if let Some(reason) = holds::flag_reason(&state.pool, customer).await? {
        return Ok(Some(format!("This account is flagged: {reason}")));
    }
    let Some(fraud) = &state.fraud else {
        return Ok(None);
    };
    if holds::spent_today(&state.pool, customer).await? + total_paise < BIG_SPEND_PAISE {
        return Ok(None);
    }
    let asked = fraud.graph.steps_to_flagged(customer, traits);
    let steps = match tokio::time::timeout(PATIENCE, asked).await {
        Ok(Ok(steps)) => steps,
        // Stopping every big sale would cost honest shops more than it saves.
        Ok(Err(e)) => {
            tracing::error!(error = %e, customer = %customer.0, "fraud check failed; letting the order through");
            None
        }
        Err(_) => {
            tracing::error!(customer = %customer.0, "fraud check timed out; letting the order through");
            None
        }
    };
    Ok(steps.map(|n| match n {
        1 => "Shares an address, device or UPI id with a flagged account.".to_owned(),
        n => format!(
            "Linked to a flagged account, {n} steps away, by addresses, devices or UPI ids."
        ),
    }))
}
