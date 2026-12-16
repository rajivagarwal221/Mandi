//! Short-lived codes that prove a phone number, and daily limits, in Redis
//! (design §7.7).

use domain::{Phone, UserId};
use redis::{AsyncCommands, RedisResult, aio::ConnectionManager};
use uuid::Uuid;

const CODE_SECS: u64 = 10 * 60;
const DAY_SECS: i64 = 24 * 60 * 60;

#[derive(Clone)]
pub struct PhoneCodes {
    conn: ConnectionManager,
    prefix: String,
}

impl PhoneCodes {
    /// The API uses the prefix `phones`; tests use a unique one.
    pub fn new(conn: ConnectionManager, prefix: &str) -> PhoneCodes {
        PhoneCodes {
            conn,
            prefix: prefix.to_owned(),
        }
    }

    /// An 8-digit code worth this number for 10 minutes.
    pub async fn issue(&self, phone: &Phone) -> RedisResult<String> {
        let mut conn = self.conn.clone();
        loop {
            let code = format!("{:08}", Uuid::new_v4().as_u128() % 100_000_000);
            let options = redis::SetOptions::default()
                .conditional_set(redis::ExistenceCheck::NX)
                .with_expiration(redis::SetExpiry::EX(CODE_SECS));
            let key = format!("{}:code:{code}", self.prefix);
            let set: Option<String> = conn.set_options(key, phone.as_str(), options).await?;
            // Taken: that code is someone else's right now.
            if set.is_some() {
                return Ok(code);
            }
        }
    }

    /// The number a code stands for. Each code works once.
    pub async fn redeem(&self, code: &str) -> RedisResult<Option<Phone>> {
        let code: String = code.chars().filter(char::is_ascii_digit).collect();
        if code.len() != 8 {
            return Ok(None);
        }
        let key = format!("{}:code:{code}", self.prefix);
        let phone: Option<String> = self.conn.clone().get_del(key).await?;
        Ok(phone.and_then(|p| Phone::parse(&p).ok()))
    }

    /// Counts one more of something this person did, then says whether that
    /// was still within `most` for 24 hours.
    pub async fn within_day(&self, user: UserId, what: &str, most: u32) -> RedisResult<bool> {
        let mut conn = self.conn.clone();
        let key = format!("{}:day:{what}:{}", self.prefix, user.0);
        let count: u32 = conn.incr(&key, 1).await?;
        if count == 1 {
            let _: () = conn.expire(&key, DAY_SECS).await?;
        }
        Ok(count <= most)
    }
}
