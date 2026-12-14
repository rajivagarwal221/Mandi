//! Login sessions in Redis. Only a SHA-256 of each token is stored, so a
//! Redis dump can't be replayed as a valid cookie.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use domain::UserId;
use redis::{AsyncCommands, aio::ConnectionManager};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::AuthError;

/// The secret a client holds: 32 random bytes, URL-safe base64, no padding.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionToken(String);

impl SessionToken {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionToken(***)")
    }
}

#[derive(Clone)]
pub struct SessionStore {
    conn: ConnectionManager,
    ttl_secs: u64,
}

fn key(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("session:{hex}")
}

impl SessionStore {
    pub fn new(conn: ConnectionManager, ttl_secs: u64) -> Self {
        Self { conn, ttl_secs }
    }

    pub async fn create(&self, user: UserId) -> Result<SessionToken, AuthError> {
        let mut bytes = [0u8; 32];
        rand::fill(&mut bytes);
        let token = URL_SAFE_NO_PAD.encode(bytes);
        let mut conn = self.conn.clone();
        let _: () = conn
            .set_ex(key(&token), user.0.to_string(), self.ttl_secs)
            .await?;
        Ok(SessionToken(token))
    }

    /// The session's user, or `None` for an unknown, expired or revoked token.
    pub async fn get(&self, token: &str) -> Result<Option<UserId>, AuthError> {
        let mut conn = self.conn.clone();
        let stored: Option<String> = conn.get(key(token)).await?;
        Ok(stored.and_then(|s| Uuid::parse_str(&s).ok()).map(UserId))
    }

    /// Round-trips a PING, for health checks.
    pub async fn ping(&self) -> Result<(), AuthError> {
        let mut conn = self.conn.clone();
        let _: String = redis::cmd("PING").query_async(&mut conn).await?;
        Ok(())
    }

    pub async fn revoke(&self, token: &str) -> Result<(), AuthError> {
        let mut conn = self.conn.clone();
        let _: () = conn.del(key(token)).await?;
        Ok(())
    }
}
