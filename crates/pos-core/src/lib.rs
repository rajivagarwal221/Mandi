//! What the counter app does, minus the window: it keeps sales, prices and the
//! stock count in SQLite, so the shop keeps working with no internet, and
//! sends everything to Mandi when it can (design §7.8).

mod store;

use std::{path::Path, sync::Mutex, time::Duration};

use chrono::{DateTime, TimeDelta, Utc};
use domain::{CounterSale, PaidBy, ProductId, SaleLine};
use reqwest::{Client, Method, Response, StatusCode, header};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use stockcount::{CountError, Entry};
use uuid::Uuid;

use store::Store;

/// Sales per upload. The API takes at most 50.
const BATCH: usize = 50;
/// Differences smaller than this are the network, not a wrong clock.
const CLOCK_SLACK_MS: i64 = 2_000;

#[derive(Debug, Clone, thiserror::Error)]
pub enum Fail {
    #[error("Please log in.")]
    LoggedOut,
    #[error("Can't reach Mandi. Keep selling: everything is saved here and sent later.")]
    Offline,
    /// Why not, in words fit to show the shop.
    #[error("{0}")]
    Refused(String),
    #[error("Mandi Counter is already open on this computer.")]
    AlreadyOpen,
    #[error("This computer couldn't save that: {0}")]
    Storage(String),
}

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Fail {
        match e.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseBusy) => Fail::AlreadyOpen,
            _ => Fail::Storage(e.to_string()),
        }
    }
}

impl From<CountError> for Fail {
    fn from(e: CountError) -> Fail {
        Fail::Refused(match e {
            CountError::BadQuantity => "Count 0 to 1,00,000 of each product.".to_owned(),
            CountError::NotACount => "The stock count couldn't be read.".to_owned(),
        })
    }
}

fn refused(why: &str) -> Fail {
    Fail::Refused(why.to_owned())
}

type Result<T> = std::result::Result<T, Fail>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shop {
    pub id: Uuid,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Product {
    pub id: Uuid,
    pub title: String,
    pub price_paise: i64,
    /// Mandi's last known stock, minus sales it hasn't heard about yet.
    pub stock: i64,
    /// What this counter counted.
    pub mine: Option<i64>,
    /// What the other counters counted, as far as we've heard.
    pub others: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SaleState {
    Waiting,
    Sent,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PastSale {
    pub id: Uuid,
    pub sold_at: DateTime<Utc>,
    pub paid_by: PaidBy,
    pub total_paise: i64,
    /// "Red roses × 2, Lilies × 1"
    pub items: String,
    pub state: SaleState,
    /// Products Mandi thought the shop had too few of.
    pub short: Vec<String>,
}

/// What a finished count did to one product.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub product_id: Uuid,
    pub title: String,
    pub counted: i64,
    pub reserved: i64,
    pub sold_since: i64,
    pub before: i64,
    pub after: i64,
    pub outdated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finished {
    pub changes: Vec<Change>,
    /// Counted here, but too late to be used.
    pub unused: Vec<String>,
}

/// What this counter sold since midnight in India.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Today {
    pub sales: i64,
    pub cash_paise: i64,
    pub upi_paise: i64,
}

/// Everything the window shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Screen {
    pub logged_in: bool,
    pub shop: Option<Shop>,
    /// The shops this account may choose from.
    pub shops: Vec<Shop>,
    pub products: Vec<Product>,
    /// Sales Mandi hasn't received yet, from every shop on this computer.
    pub waiting: i64,
    /// This counter's numbers have all reached Mandi.
    pub count_sent: bool,
    pub last_count: Option<Finished>,
    pub today: Today,
    /// Newest first, at most 200.
    pub sales: Vec<PastSale>,
    /// Why the last try to reach Mandi failed, if it did.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Item {
    pub product_id: Uuid,
    pub qty: i32,
}

#[derive(Deserialize)]
struct SaleAnswer {
    id: Uuid,
    result: String,
    short: Vec<String>,
}

#[derive(Deserialize)]
struct CountAnswer {
    count_id: Option<Uuid>,
    doc: String,
    result: Option<Vec<Change>>,
}

pub struct Pos {
    store: Mutex<Store>,
    problem: Mutex<Option<String>>,
    /// Held for a whole exchange with Mandi, so two never overlap.
    syncing: tokio::sync::Mutex<()>,
    http: Client,
    base: String,
}

impl Pos {
    /// `db` is a file in the app's private storage.
    pub fn open(db: &Path, api: &str) -> Result<Pos> {
        let http = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| Fail::Offline)?;
        Ok(Pos {
            store: Mutex::new(Store::open(db)?),
            problem: Mutex::new(None),
            syncing: tokio::sync::Mutex::new(()),
            http,
            base: api.trim_end_matches('/').to_owned(),
        })
    }

    /// Runs `f` with the storage. Every change is written in one transaction,
    /// so a poisoned lock still guards sound data.
    fn store<T>(&self, f: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        f(&mut self.store.lock().unwrap_or_else(|e| e.into_inner()))
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Response> {
        let token = self.store(|s| s.setting("token"))?.ok_or(Fail::LoggedOut)?;
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token);
        if let Some(b) = body {
            req = req.json(&b);
        }
        let res = req.send().await.map_err(|_| Fail::Offline)?;
        self.set_clock(&res)?;
        if res.status() == StatusCode::UNAUTHORIZED {
            self.store(|s| s.forget("token"))?;
            return Err(Fail::LoggedOut);
        }
        Ok(res)
    }

    /// Shop computers have wrong clocks, and a sale's time decides whether a
    /// count already included it. So go by Mandi's clock.
    fn set_clock(&self, res: &Response) -> Result<()> {
        let Some(ahead) = res
            .headers()
            .get(header::DATE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| clock_error(v, Utc::now()))
        else {
            return Ok(());
        };
        self.store(|s| {
            if (s.clock_ms()? - ahead).abs() > CLOCK_SLACK_MS / 2 {
                s.set("clock_ms", &ahead.to_string())?;
            }
            Ok(())
        })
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
            .ok_or_else(|| refused("Mandi sent no session. Try again."))?
            .to_owned();
        self.store(|s| s.set("token", &token))?;
        let shops: Vec<Shop> = read(self.call(Method::GET, "/shops", None).await?).await?;
        self.store(|s| s.set_shops(&shops))
    }

    /// Ends the session here even if Mandi can't be told. Unsent sales and
    /// counts stay, and go out after the next login.
    pub async fn logout(&self) -> Result<()> {
        let told = self.call(Method::POST, "/auth/logout", None).await;
        self.store(|s| {
            s.forget("token")?;
            s.leave_shop()
        })?;
        match told {
            Ok(_) | Err(Fail::Offline | Fail::LoggedOut) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Picks the shop this computer sells for, and fetches its products.
    pub async fn choose_shop(&self, shop: Uuid) -> Result<()> {
        let _one = self.syncing.lock().await;
        self.refresh_products(shop).await?;
        self.store(|s| s.choose_shop(shop))
    }

    pub fn screen(&self) -> Result<Screen> {
        let problem = self.problem.lock().map_or(None, |p| p.clone());
        self.store(|s| s.screen(problem))
    }

    /// Saves a sale. `total_paise` is what the customer was asked for; if
    /// prices have changed since it was shown, nothing is sold.
    pub fn sell(&self, items: &[Item], paid_by: PaidBy, total_paise: i64) -> Result<()> {
        self.store(|s| {
            let shop = s.shop()?.ok_or_else(|| refused("Choose a shop first."))?;
            let mut lines = Vec::with_capacity(items.len());
            for i in items {
                let (title, price_paise) = s
                    .price(shop.id, i.product_id)?
                    .ok_or_else(|| refused("The shop no longer sells one of these."))?;
                lines.push(SaleLine {
                    product_id: ProductId(i.product_id),
                    title,
                    price_paise,
                    qty: i.qty,
                });
            }
            let sale = CounterSale {
                id: Uuid::now_v7(),
                sold_at: s.now()?,
                paid_by,
                lines,
            };
            if !sale.is_valid() {
                return Err(refused("Sell 1 to 999 each of up to 100 products."));
            }
            if sale.total_paise() != total_paise {
                return Err(refused("A price has just changed. Check the total again."));
            }
            s.save_sale(shop.id, &sale)
        })
    }

    /// Notes how many of a product this counter found; `None` takes it back.
    pub fn set_counted(&self, product: Uuid, qty: Option<i64>) -> Result<()> {
        self.store(|s| {
            let shop = s.shop()?.ok_or_else(|| refused("Choose a shop first."))?;
            let counter = s.counter();
            let at_ms = s.now()?.timestamp_millis();
            let mut count = s.load_count(shop.id)?;
            match qty {
                Some(qty) => count.doc.set(&Entry {
                    product,
                    counter,
                    qty,
                    at_ms,
                })?,
                None => count.doc.remove(product, counter)?,
            }
            count.sent = false;
            s.save_count(shop.id, count)
        })
    }

    /// Sends what Mandi hasn't got and fetches what we haven't. Call it every
    /// few seconds; `screen` shows how the last one went.
    pub async fn sync(&self) -> Result<()> {
        let _one = self.syncing.lock().await;
        let result = self.exchange().await;
        if let Ok(mut p) = self.problem.lock() {
            *p = result.as_ref().err().map(|e| e.to_string());
        }
        result
    }

    /// One part failing doesn't stop the others; the first failure is told.
    async fn exchange(&self) -> Result<()> {
        let mut first = self.send_all_sales().await;
        if let Err(Fail::Offline | Fail::LoggedOut) = first {
            return first;
        }
        if let Some(shop) = self.store(|s| s.shop())? {
            first = first.and(self.refresh_products(shop.id).await);
            first = first.and(self.sync_count(shop.id).await);
        }
        first
    }

    async fn send_all_sales(&self) -> Result<()> {
        let mut first = Ok(());
        for shop in self.store(|s| s.shops_with_unsent_sales())? {
            match self.send_sales(&shop).await {
                Err(e @ (Fail::Offline | Fail::LoggedOut)) => return Err(e),
                sent => first = first.and(sent),
            }
        }
        first
    }

    async fn send_sales(&self, shop: &Shop) -> Result<()> {
        #[derive(Deserialize)]
        struct Answers {
            results: Vec<SaleAnswer>,
        }
        loop {
            let sales = self.store(|s| s.unsent(shop.id, BATCH))?;
            if sales.is_empty() {
                return Ok(());
            }
            let path = format!("/shops/{}/pos/sales", shop.id);
            let body = json!({ "sales": sales });
            let res = self.call(Method::POST, &path, Some(body)).await?;
            if matches!(res.status(), StatusCode::NOT_FOUND | StatusCode::FORBIDDEN) {
                return Err(Fail::Refused(format!(
                    "This account can't send sales for {}. They stay saved here until someone \
                     from that shop logs in.",
                    shop.name
                )));
            }
            let answers: Answers = read(res).await?;
            let mut settled = 0;
            for a in answers.results {
                // A reply about anything we didn't send is ignored.
                let Some(sale) = sales.iter().find(|s| s.id == a.id) else {
                    continue;
                };
                let state = match a.result.as_str() {
                    "recorded" | "already" => SaleState::Sent,
                    "refused" => SaleState::Refused,
                    _ => continue,
                };
                self.store(|s| s.settle(shop.id, sale, state, &a.short))?;
                settled += 1;
            }
            if settled == 0 {
                return Err(refused("Mandi's answer made no sense. Trying again soon."));
            }
        }
    }

    async fn refresh_products(&self, shop: Uuid) -> Result<()> {
        #[derive(Deserialize)]
        struct Page {
            products: Vec<store::Listed>,
        }
        let path = format!("/shops/{shop}/catalog");
        let page: Page = read(self.call(Method::GET, &path, None).await?).await?;
        self.store(|s| s.set_products(shop, &page.products))
    }

    async fn sync_count(&self, shop: Uuid) -> Result<()> {
        let (count_id, doc) = self.store(|s| {
            let mut c = s.load_count(shop)?;
            Ok((c.id, c.doc.save()))
        })?;
        let body = json!({ "count_id": count_id, "doc": hex::encode(doc) });
        let path = format!("/shops/{shop}/pos/count");
        let answer = read(self.call(Method::POST, &path, Some(body)).await?).await?;
        self.take_count(shop, answer)
    }

    /// Merges Mandi's copy into ours, which may have changed while we waited.
    fn take_count(&self, shop: Uuid, answer: CountAnswer) -> Result<()> {
        let theirs = hex::decode(&answer.doc).map_err(|_| CountError::NotACount)?;
        self.store(|s| match answer.result {
            Some(changes) => s.close_count(shop, &theirs, changes),
            None => s.merge_count(shop, answer.count_id, &theirs),
        })
    }

    /// Sets the shop's stock to what all counters counted. Needs a connection.
    pub async fn finish_count(&self) -> Result<()> {
        let _one = self.syncing.lock().await;
        let shop = self
            .store(|s| s.shop())?
            .ok_or_else(|| refused("Choose a shop first."))?
            .id;
        // Sales first, so the count can allow for them.
        self.send_all_sales().await?;
        let joined = self.store(|s| Ok(s.load_count(shop)?.id))?.is_some();
        self.sync_count(shop).await?;
        let Some(id) = self.store(|s| Ok(s.load_count(shop)?.id))? else {
            return if joined {
                // Another counter finished it first; the result is on screen.
                Ok(())
            } else {
                Err(refused("Nobody has counted anything yet."))
            };
        };
        let path = format!("/shops/{shop}/pos/count/{id}/finish");
        let answer = read(self.call(Method::POST, &path, None).await?).await?;
        self.take_count(shop, answer)?;
        self.refresh_products(shop).await
    }
}

/// How many milliseconds Mandi's clock (an HTTP `Date`) is ahead of ours.
fn clock_error(date: &str, ours: DateTime<Utc>) -> Option<i64> {
    let theirs = DateTime::parse_from_rfc2822(date).ok()?;
    // `Date` drops the fraction of a second; half of one is the best guess.
    let ahead = (theirs.to_utc() + TimeDelta::milliseconds(500) - ours).num_milliseconds();
    Some(if ahead.abs() < CLOCK_SLACK_MS {
        0
    } else {
        ahead
    })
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
    match said.as_ref().and_then(|b| b["message"].as_str()) {
        Some(m) => Fail::Refused(m.to_owned()),
        // Something between us and Mandi answered instead of it.
        None if status.is_server_error() => Fail::Offline,
        None => Fail::Refused(format!(
            "Something went wrong ({}). Try again.",
            status.as_u16()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_clock_is_noticed_and_a_slow_network_is_not() {
        let date = "Wed, 16 Dec 2026 10:00:00 GMT";
        let ours = |s: &str| format!("2026-12-16T{s}Z").parse().unwrap();
        assert_eq!(clock_error(date, ours("10:00:01")), Some(0));
        assert_eq!(clock_error(date, ours("09:00:00.500")), Some(3_600_000));
        assert_eq!(clock_error(date, ours("10:10:00.500")), Some(-600_000));
        assert_eq!(clock_error("soon", ours("10:00:00")), None);
    }
}
