//! Passwords, sessions and login rate limiting for Mandi.

pub mod password;

mod limiter;
mod session;

pub use limiter::LoginLimiter;
pub use session::{SessionStore, SessionToken};

/// Why an auth operation failed.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("password hashing failed")]
    Hash,
    #[error(transparent)]
    Redis(#[from] redis::RedisError),
}
