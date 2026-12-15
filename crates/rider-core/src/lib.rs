//! What the rider app does, minus the phone: the session, the calls to the
//! Mandi API, and a SQLite buffer that keeps GPS pings until the API has
//! them (design §7.8).

use std::{path::Path, sync::Mutex, time::Duration};

use chrono::{DateTime, Utc};
use domain::{DeliveryStatus, LatLon, Ping};
use reqwest::{Client, Method, Response, StatusCode, header};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

/// Pings per upload. The API takes at most 500.
const BATCH: i64 = 200;
/// The API ignores pings older than a day, so there's no point keeping them.
const KEEP_HOURS: i64 = 24;

#[derive(Debug, thiserror::Error)]
pub enum Fail {
    #[error("Please log in.")]
    LoggedOut,
    #[error("Can't reach Mandi. Your position is saved and will be sent later.")]
    Offline,
    /// The API said no, in words fit to show the rider.
    #[error("{0}")]
    Refused(String),
    #[error("The app's storage failed: {0}")]
    Storage(#[from] rusqlite::Error),
}

type Result<T> = std::result::Result<T, Fail>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DropOff {
    pub address: String,
    pub at: LatLon,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub order_id: String,
    pub status: DeliveryStatus,
    pub shop_name: String,
    pub shop: LatLon,
    pub trip_m: f64,
    pub fee_paise: i64,
    pub drop_off: Option<DropOff>,
    pub answer_within_secs: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Me {
    pub name: String,
    pub on_duty: bool,
    pub earned_paise: Option<i64>,
    pub job: Option<Job>,
}

pub struct Rider {
    db: Mutex<Connection>,
    http: Client,
    base: String,
}

impl Rider {
    /// `db` is a file in the app's private storage.
    pub fn open(db: &Path, api: &str) -> Result<Rider> {
        Self::with(Connection::open(db)?, api)
    }

    pub fn in_memory(api: &str) -> Result<Rider> {
        Self::with(Connection::open_in_memory()?, api)
    }

    fn with(db: Connection, api: &str) -> Result<Rider> {
        db.execute_batch(
            "create table if not exists settings (key text primary key, value text not null);
             create table if not exists pings (
               id integer primary key autoincrement, at_ms integer not null,
               lat real not null, lon real not null, accuracy_m real);",
        )?;
        let http = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| Fail::Offline)?;
        Ok(Rider {
            db: Mutex::new(db),
            http,
            base: api.trim_end_matches('/').to_owned(),
        })
    }

    /// Runs `f` with the database. Nothing here panics while holding it, so a
    /// poisoned lock still guards a sound connection.
    fn db<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        let db = self.db.lock().unwrap_or_else(|e| e.into_inner());
        Ok(f(&db)?)
    }

    fn setting(&self, key: &str) -> Result<Option<String>> {
        self.db(|db| {
            db.query_row("select value from settings where key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()
        })
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.db(|db| {
            db.execute(
                "insert or replace into settings values (?1, ?2)",
                [key, value],
            )
        })?;
        Ok(())
    }

    fn forget_session(&self) -> Result<()> {
        self.db(|db| db.execute("delete from settings where key = 'token'", []))?;
        Ok(())
    }

    pub fn logged_in(&self) -> Result<bool> {
        Ok(self.setting("token")?.is_some())
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Response> {
        let token = self.setting("token")?.ok_or(Fail::LoggedOut)?;
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token);
        if let Some(b) = body {
            req = req.json(&b);
        }
        let res = req.send().await.map_err(|_| Fail::Offline)?;
        if res.status() == StatusCode::UNAUTHORIZED {
            self.forget_session()?;
            return Err(Fail::LoggedOut);
        }
        Ok(res)
    }

    pub async fn login(&self, email: &str, password: &str) -> Result<()> {
        let res = self
            .http
            .post(format!("{}/auth/login", self.base))
            .json(&json!({ "email": email, "password": password }))
            .send()
            .await
            .map_err(|_| Fail::Offline)?;
        if !res.status().is_success() {
            return Err(refusal(res).await);
        }
        let token = res
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("mandi_session="))
            .and_then(|v| v.split(';').next())
            .ok_or_else(|| Fail::Refused("Mandi sent no session. Try again.".to_owned()))?
            .to_owned();
        let email = email.trim().to_lowercase();
        if self.setting("email")?.as_deref() != Some(&email) {
            self.db(|db| db.execute("delete from pings", []))?;
        }
        self.set("email", &email)?;
        self.set("token", &token)
    }

    /// Ends the session here even if the API can't be told.
    pub async fn logout(&self) -> Result<()> {
        let told = self.call(Method::POST, "/auth/logout", None).await;
        self.forget_session()?;
        match told {
            Ok(_) | Err(Fail::Offline | Fail::LoggedOut) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// `None` if this account hasn't signed up as a rider.
    pub async fn me(&self) -> Result<Option<Me>> {
        let res = self.call(Method::GET, "/riders/me", None).await?;
        if res.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        read(res).await.map(Some)
    }

    pub async fn register(&self, name: &str) -> Result<Me> {
        let body = json!({ "name": name });
        read(self.call(Method::POST, "/riders/me", Some(body)).await?).await
    }

    pub async fn set_duty(&self, on: bool) -> Result<Me> {
        let body = json!({ "on": on });
        read(
            self.call(Method::PUT, "/riders/me/duty", Some(body))
                .await?,
        )
        .await
    }

    /// `step` is accept, decline or pickup. Safe to send again.
    pub async fn step(&self, order: &str, step: &str) -> Result<Me> {
        let path = format!("/deliveries/{order}/{step}");
        read(self.call(Method::POST, &path, None).await?).await
    }

    /// Hands the order over, with the code the customer read out.
    pub async fn deliver(&self, order: &str, code: &str) -> Result<Me> {
        let path = format!("/deliveries/{order}/deliver");
        let body = json!({ "code": code });
        read(self.call(Method::POST, &path, Some(body)).await?).await
    }

    pub fn save_ping(&self, p: &Ping) -> Result<()> {
        self.db(|db| {
            db.execute(
                "insert into pings (at_ms, lat, lon, accuracy_m) values (?1, ?2, ?3, ?4)",
                params![p.at.timestamp_millis(), p.lat, p.lon, p.accuracy_m],
            )
        })?;
        Ok(())
    }

    /// Pings not sent yet.
    pub fn waiting(&self) -> Result<i64> {
        self.db(|db| db.query_row("select count(*) from pings", [], |r| r.get(0)))
    }

    /// Sends every waiting ping, oldest first, deleting each batch only once
    /// the API has it. Returns how many were sent.
    pub async fn upload(&self) -> Result<usize> {
        let oldest = (Utc::now() - chrono::Duration::hours(KEEP_HOURS)).timestamp_millis();
        self.db(|db| db.execute("delete from pings where at_ms < ?1", [oldest]))?;
        let mut sent = 0;
        loop {
            let batch = self.db(|db| {
                db.prepare(
                    "select id, at_ms, lat, lon, accuracy_m from pings order by id limit ?1",
                )?
                .query_map([BATCH], |r| {
                    let at = DateTime::from_timestamp_millis(r.get(1)?).unwrap_or_default();
                    let ping = Ping {
                        at,
                        lat: r.get(2)?,
                        lon: r.get(3)?,
                        accuracy_m: r.get(4)?,
                    };
                    Ok((r.get(0)?, ping))
                })?
                .collect::<rusqlite::Result<Vec<(i64, Ping)>>>()
            })?;
            let Some(&(last, _)) = batch.last() else {
                return Ok(sent);
            };
            let pings: Vec<&Ping> = batch.iter().map(|(_, p)| p).collect();
            let body = json!({ "pings": pings });
            let res = self
                .call(Method::POST, "/riders/me/pings", Some(body))
                .await?;
            if !res.status().is_success() {
                return Err(refusal(res).await);
            }
            self.db(|db| db.execute("delete from pings where id <= ?1", [last]))?;
            sent += batch.len();
        }
    }
}

async fn read<T: DeserializeOwned>(res: Response) -> Result<T> {
    if !res.status().is_success() {
        return Err(refusal(res).await);
    }
    res.json().await.map_err(|_| Fail::Offline)
}

async fn refusal(res: Response) -> Fail {
    let status = res.status();
    let said = res.json::<Value>().await.ok();
    Fail::Refused(match said.as_ref().and_then(|b| b["message"].as_str()) {
        Some(m) => m.to_owned(),
        None => format!("Something went wrong ({}). Try again.", status.as_u16()),
    })
}
