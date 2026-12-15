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

    /// Counts an attempt, then says whether it may go ahead. Counting first
    /// means guesses sent at the same moment can't all slip under the limit.
    pub async fn attempt(&self, email: &str) -> Result<bool, AuthError> {
        let mut conn = self.conn.clone();
        // The window starts at the first attempt; later ones don't extend it.
        let count: u32 = conn.incr(key(email), 1).await?;
        if count == 1 {
            let _: () = conn.expire(key(email), self.window_secs as i64).await?;
        }
        Ok(count <= self.max_failures)
    }

    pub async fn clear(&self, email: &str) -> Result<(), AuthError> {
        let mut conn = self.conn.clone();
        let _: () = conn.del(key(email)).await?;
        Ok(())
    }
}
