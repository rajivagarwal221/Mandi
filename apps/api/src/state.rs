use std::{path::PathBuf, sync::Arc};

use adapters::{
    analytics::Analytics, bus::EventBus, cart::Cart, feeds::Feeds, images::ImageStore,
    ledger::Ledger, live::Live, mongo::ProductRepo, phones::PhoneCodes, positions::Positions,
    razorpay::Razorpay, search::SearchIndex, social::Social, tracks::Tracks, vectors::Vectors,
};
use auth::{LoginLimiter, SessionStore};
use embed::Embedder;
use sqlx::PgPool;

use crate::fraud::Fraud;

/// Everything a request handler needs, cloned cheaply into each request.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub sessions: SessionStore,
    pub limiter: LoginLimiter,
    /// Carts in Redis (core profile).
    pub cart: Cart,
    /// Where riders are right now, in Redis (core profile).
    pub positions: Positions,
    /// GPS history in QuestDB. `None` when the `delivery` profile is off:
    /// orders are still dispatched, but pings answer 503 and routes are empty.
    pub tracks: Option<Tracks>,
    pub nats: Option<async_nats::Client>,
    pub cookie_secure: bool,
    /// The Phase 1 engines. `None` when the `catalog` profile is off; catalog
    /// routes then answer 503 and everything else keeps working.
    pub catalog: Option<Catalog>,
    /// TigerBeetle and Razorpay. `None` when the `money` profile is off or the
    /// Razorpay test keys aren't set; money routes then answer 503.
    pub money: Option<Money>,
    /// Sales reports in ClickHouse, and live views in RisingWave. `None` when
    /// the `insight` profile is off; those pages then answer 503.
    pub analytics: Option<Analytics>,
    pub live: Option<Live>,
    /// Search by meaning (Qdrant and the language model). `None` when the
    /// `intelligence` profile is off; search then goes by words alone.
    pub meaning: Option<Meaning>,
    /// The fraud graph in Neo4j. `None` means big orders aren't checked.
    pub fraud: Option<Fraud>,
    /// Codes that prove phone numbers, and daily limits, in Redis.
    pub phones: PhoneCodes,
    /// The Telegram bot that hands out those codes. `None` when it isn't set
    /// up; numbers can't be verified then.
    pub telegram: Option<String>,
    /// Friends and their orders in Neo4j. `None` means no picks.
    pub social: Option<Social>,
    /// Inboxes and friends' activity in Cassandra. `None` when the `feeds`
    /// profile is off; those pages then answer 503.
    pub feeds: Option<Arc<Feeds>>,
    /// The built web app (`trunk build`), served for non-API paths.
    pub web_dist: Option<PathBuf>,
}

/// Qdrant, and the model that turns a search into a vector for it.
#[derive(Clone)]
pub struct Meaning {
    pub vectors: Vectors,
    pub embedder: Arc<Embedder>,
}

/// MongoDB (product content), Garage (images), Meilisearch (search) and the
/// event bus that keeps the search index in step.
#[derive(Clone)]
pub struct Catalog {
    pub products: ProductRepo,
    pub images: ImageStore,
    pub search: SearchIndex,
    pub bus: EventBus,
}

/// Payments (Razorpay test mode) and balances (TigerBeetle).
#[derive(Clone)]
pub struct Money {
    pub ledger: Ledger,
    pub razorpay: Razorpay,
    /// Signs the browser callback after paying.
    pub key_secret: String,
    /// Signs webhooks; empty means webhooks are refused.
    pub webhook_secret: String,
    /// Where the browser can reach this API, for Razorpay's callback URL.
    pub public_url: String,
}
