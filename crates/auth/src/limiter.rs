//! Counts failed logins per email in Redis and blocks further attempts
//! once the limit is reached, until the window expires.

use redis::{AsyncCommands, aio::ConnectionManager};

use crate::AuthError;

#[derive(Clone)]
pub struct LoginLimiter {
    conn: ConnectionManager,
    max_failures: u32,
    window_secs: u64,
}

fn key(email: &str) -> String {
    format!("login_fail:{email}")
}

impl LoginLimiter {
    pub fn new(conn: ConnectionManager, max_failures: u32, window_secs: u64) -> Self {
        Self {
            conn,
            max_failures,
            window_secs,
        }
    }

    pub async fn is_blocked(&self, email: &str) -> Result<bool, AuthError> {
        let mut conn = self.conn.clone();
        let failures: Option<u32> = conn.get(key(email)).await?;
        Ok(failures.unwrap_or(0) >= self.max_failures)
    }

    /// Adds one failure. The window starts at the first failure and is not
    /// extended by later ones.
    pub async fn record_failure(&self, email: &str) -> Result<(), AuthError> {
        let mut conn = self.conn.clone();
        let count: u32 = conn.incr(key(email), 1).await?;
        if count == 1 {
            let _: () = conn.expire(key(email), self.window_secs as i64).await?;
        }
        Ok(())
    }

    pub async fn clear(&self, email: &str) -> Result<(), AuthError> {
        let mut conn = self.conn.clone();
        let _: () = conn.del(key(email)).await?;
        Ok(())
    }
}
