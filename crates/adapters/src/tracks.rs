//! QuestDB: the owner of rider GPS history (design §6 row 6, §7.3).
//!
//! Writes use the official client (line protocol over HTTP); reads use
//! QuestDB's HTTP query endpoint. The same ping sent twice is stored once.

use std::sync::{Arc, Mutex};

use anyhow::{Context, anyhow, bail};
use chrono::{DateTime, SecondsFormat, Utc};
use domain::{LatLon, UserId};
use questdb::ingress::{Sender, TimestampMicros};
use serde_json::Value;

/// Deduplicated per rider and instant, and deleted after 30 days: this is
/// people's location history.
const CREATE: &str = "create table if not exists rider_pings (\
    ts timestamp, rider_id symbol capacity 4096, lat double, lon double, accuracy_m double\
    ) timestamp(ts) partition by day ttl 30 days wal dedup upsert keys(ts, rider_id)";
/// The most points one route returns.
const MAX_POINTS: usize = 5_000;

/// When, where, and the phone's own accuracy estimate in metres.
pub type Fix = (DateTime<Utc>, LatLon, Option<f64>);

#[derive(Clone)]
pub struct Tracks {
    http: reqwest::Client,
    url: String,
    sender: Arc<Mutex<Sender>>,
}

impl Tracks {
    /// `url` is like `http://127.0.0.1:9000`. Creates the table if needed.
    pub async fn connect(url: &str) -> anyhow::Result<Tracks> {
        let url = url.trim_end_matches('/').to_owned();
        let addr = url
            .strip_prefix("http://")
            .context("QUESTDB_URL must start with http://")?;
        let conf = format!("http::addr={addr};auto_flush=off;retry_timeout=2000;");
        let tracks = Tracks {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .build()?,
            sender: Arc::new(Mutex::new(Sender::from_conf(conf)?)),
            url,
        };
        tracks.exec(CREATE).await?;
        Ok(tracks)
    }

    async fn exec(&self, sql: &str) -> anyhow::Result<Value> {
        let res = self
            .http
            .get(format!("{}/exec", self.url))
            .query(&[("query", sql)])
            .send()
            .await?;
        let body: Value = res.json().await?;
        match body["error"].as_str() {
            Some(e) => bail!("questdb: {e}"),
            None => Ok(body),
        }
    }

    /// Stores a rider's pings; returns once QuestDB has them safely.
    pub async fn append(&self, rider: UserId, fixes: &[Fix]) -> anyhow::Result<()> {
        if fixes.is_empty() {
            return Ok(());
        }
        let (sender, fixes) = (self.sender.clone(), fixes.to_vec());
        // The official client blocks while it sends.
        tokio::task::spawn_blocking(move || {
            let mut sender = sender
                .lock()
                .map_err(|_| anyhow!("questdb sender stopped by an earlier panic"))?;
            let id = rider.0.to_string();
            let mut rows = sender.new_buffer();
            for (ts, at, accuracy) in fixes {
                rows.table("rider_pings")?
                    .symbol("rider_id", &id)?
                    .column_f64("lat", at.lat())?
                    .column_f64("lon", at.lon())?;
                if let Some(m) = accuracy {
                    rows.column_f64("accuracy_m", m)?;
                }
                rows.at(TimestampMicros::new(ts.timestamp_micros()))?;
            }
            sender.flush(&mut rows)?;
            Ok(())
        })
        .await?
    }

    /// Where the rider went between two moments, oldest first. New pings show
    /// up a moment after `append`.
    pub async fn route(
        &self,
        rider: UserId,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> anyhow::Result<Vec<LatLon>> {
        // The id and times are ours, never text a person typed.
        let ts = |t: DateTime<Utc>| t.to_rfc3339_opts(SecondsFormat::Micros, true);
        let sql = format!(
            "select lat, lon from rider_pings where rider_id = '{}' \
             and ts between '{}' and '{}' order by ts limit {MAX_POINTS}",
            rider.0,
            ts(from),
            ts(to)
        );
        let body = self.exec(&sql).await?;
        body["dataset"]
            .as_array()
            .context("questdb: no dataset in reply")?
            .iter()
            .map(|row| match (row[0].as_f64(), row[1].as_f64()) {
                (Some(lat), Some(lon)) => LatLon::new(lat, lon).map_err(Into::into),
                _ => bail!("questdb: bad row {row}"),
            })
            .collect()
    }

    /// Cheap round trip for /health.
    pub async fn ping(&self) -> anyhow::Result<()> {
        self.exec("select 1").await.map(|_| ())
    }
}
