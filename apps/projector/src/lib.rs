//! Projectors: NATS events → derived databases (design §7.1).

pub mod analytics;
mod consume;
pub mod feed;
pub mod graph;
pub mod search;
pub mod social;
pub mod vector;
