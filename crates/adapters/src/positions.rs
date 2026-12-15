//! Where each on-duty rider is right now, in Redis (design §6 row 2, §7.3).
//!
//! `{prefix}:geo` is a GEO set for "who is near this shop", and `{prefix}:last`
//! a hash of the exact position and time. Only the latest position is kept;
//! the history is in QuestDB.

use chrono::{DateTime, Duration, Utc};
use domain::{LatLon, UserId};
use redis::{AsyncCommands, RedisResult, Script, aio::ConnectionManager};
use uuid::Uuid;

use crate::pg::deliveries::Candidate;

/// A rider silent for longer than this isn't offered new work.
const FRESH_SECS: i64 = 60;
/// The furthest north or south Redis GEO can store.
const MAX_GEO_LAT: f64 = 85.0;
const MAX_FOUND: usize = 50;

/// Saves a position only if it is newer than the one stored, in one step, so
/// two requests can't leave the older one behind.
const UPDATE: &str = r"
local last = redis.call('HGET', KEYS[2], ARGV[1])
if last and tonumber(string.match(last, '^%d+')) >= tonumber(ARGV[2]) then return 0 end
redis.call('HSET', KEYS[2], ARGV[1], ARGV[2] .. ' ' .. ARGV[3] .. ' ' .. ARGV[4])
redis.call('GEOADD', KEYS[1], ARGV[4], ARGV[3], ARGV[1])
return 1";

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct LastSeen {
    pub at: LatLon,
    pub seen_at: DateTime<Utc>,
}

#[derive(Clone)]
pub struct Positions {
    conn: ConnectionManager,
    geo: String,
    last: String,
}

fn parse(raw: &str) -> Option<LastSeen> {
    let mut parts = raw.split(' ');
    let ms: i64 = parts.next()?.parse().ok()?;
    let lat: f64 = parts.next()?.parse().ok()?;
    let lon: f64 = parts.next()?.parse().ok()?;
    Some(LastSeen {
        at: LatLon::new(lat, lon).ok()?,
        seen_at: DateTime::from_timestamp_millis(ms)?,
    })
}

impl Positions {
    /// The API uses the prefix `riders`; tests use a unique one.
    pub fn new(conn: ConnectionManager, prefix: &str) -> Positions {
        Positions {
            conn,
            geo: format!("{prefix}:geo"),
            last: format!("{prefix}:last"),
        }
    }

    /// Returns whether this became the rider's latest position.
    pub async fn update(
        &self,
        rider: UserId,
        at: LatLon,
        seen_at: DateTime<Utc>,
    ) -> RedisResult<bool> {
        if at.lat().abs() > MAX_GEO_LAT {
            return Ok(false);
        }
        Script::new(UPDATE)
            .key(&self.geo)
            .key(&self.last)
            .arg(rider.0.to_string())
            .arg(seen_at.timestamp_millis())
            .arg(at.lat())
            .arg(at.lon())
            .invoke_async(&mut self.conn.clone())
            .await
    }

    pub async fn get(&self, rider: UserId) -> RedisResult<Option<LastSeen>> {
        let raw: Option<String> = self
            .conn
            .clone()
            .hget(&self.last, rider.0.to_string())
            .await?;
        Ok(raw.as_deref().and_then(parse))
    }

    /// Riders heard from in the last minute within `radius_m`, nearest first.
    /// Silent ones leave the GEO set, so they can't crowd out the others.
    pub async fn nearby(
        &self,
        center: LatLon,
        radius_m: f64,
        now: DateTime<Utc>,
    ) -> RedisResult<Vec<Candidate>> {
        let mut conn = self.conn.clone();
        let ids: Vec<String> = redis::cmd("GEOSEARCH")
            .arg(&self.geo)
            .arg("FROMLONLAT")
            .arg(center.lon())
            .arg(center.lat())
            .arg("BYRADIUS")
            .arg(radius_m)
            .arg("m")
            .arg("ASC")
            .arg("COUNT")
            .arg(MAX_FOUND)
            .query_async(&mut conn)
            .await?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let last: Vec<Option<String>> = redis::cmd("HMGET")
            .arg(&self.last)
            .arg(&ids)
            .query_async(&mut conn)
            .await?;
        let mut found = Vec::new();
        let mut silent = Vec::new();
        for (id, raw) in ids.into_iter().zip(last) {
            let seen = raw.as_deref().and_then(parse);
            match (Uuid::parse_str(&id), seen) {
                (Ok(rider), Some(s)) if now - s.seen_at <= Duration::seconds(FRESH_SECS) => {
                    found.push(Candidate {
                        rider: UserId(rider),
                        at: s.at,
                    });
                }
                _ => silent.push(id),
            }
        }
        if !silent.is_empty() {
            let _: () = conn.zrem(&self.geo, silent).await?;
        }
        Ok(found)
    }

    /// Forgets a rider who went off duty.
    pub async fn remove(&self, rider: UserId) -> RedisResult<()> {
        let mut conn = self.conn.clone();
        let id = rider.0.to_string();
        let _: () = conn.zrem(&self.geo, &id).await?;
        let _: () = conn.hdel(&self.last, &id).await?;
        Ok(())
    }
}
