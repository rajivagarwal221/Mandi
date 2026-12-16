//! The counter's SQLite file.

use std::path::Path;

use chrono::{DateTime, SubsecRound, TimeDelta, Utc};
use domain::{CounterSale, PaidBy};
use rusqlite::{Connection, OptionalExtension, params, types::Type};
use serde::{Deserialize, de::DeserializeOwned};
use stockcount::{Count, Entry};
use uuid::Uuid;

use crate::{Change, Fail, Finished, PastSale, Product, Result, SaleState, Screen, Shop, Today};

/// Sent sales stay this long, to look back at.
const KEEP_DAYS: i64 = 7;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Indian time is 5½ hours ahead of UTC all year.
const INDIA_AHEAD_MS: i64 = 330 * 60 * 1000;

pub(crate) struct Store {
    db: Connection,
    /// Tells this computer's numbers apart in a shared count.
    counter: Uuid,
}

/// A product as the shop's public page lists it.
#[derive(Deserialize)]
pub(crate) struct Listed {
    id: Uuid,
    title: String,
    price_paise: i64,
    stock: i64,
}

pub(crate) struct LocalCount {
    pub id: Option<Uuid>,
    pub doc: Count,
    pub sent: bool,
}

fn bad(e: impl std::error::Error + Send + Sync + 'static) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(e))
}

fn uuid(text: String) -> rusqlite::Result<Uuid> {
    text.parse().map_err(bad)
}

fn from_json<T: DeserializeOwned>(text: String) -> rusqlite::Result<T> {
    serde_json::from_str(&text).map_err(bad)
}

fn to_json<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|e| Fail::Storage(e.to_string()))
}

fn shop_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Shop> {
    Ok(Shop {
        id: uuid(r.get(0)?)?,
        name: r.get(1)?,
    })
}

impl Store {
    pub fn open(file: &Path) -> Result<Store> {
        let db = Connection::open(file)?;
        // Exclusive: keeps the file to ourselves until we close. A second
        // window would overwrite this one's count.
        db.execute_batch(
            "pragma locking_mode = exclusive;
             pragma synchronous = full;
             begin exclusive;
             create table if not exists settings (key text primary key, value text not null);
             create table if not exists shops (
               id text primary key, name text not null, allowed integer not null);
             create table if not exists products (
               shop text not null, id text not null, title text not null,
               price_paise integer not null, stock integer not null, primary key (shop, id));
             create table if not exists sales (
               id text primary key, shop text not null, sold_at_ms integer not null,
               sale text not null, state text not null default 'waiting',
               short text not null default '[]');
             create index if not exists sales_waiting on sales (shop, id)
               where state = 'waiting';
             create table if not exists counts (
               shop text primary key, count_id text, doc blob not null,
               sent integer not null, last text);
             commit;",
        )?;
        let mut store = Store {
            db,
            counter: Uuid::nil(),
        };
        store.counter = match store.setting("counter")? {
            Some(id) => uuid(id)?,
            None => {
                let id = Uuid::now_v7();
                store.set("counter", &id.to_string())?;
                id
            }
        };
        Ok(store)
    }

    pub fn counter(&self) -> Uuid {
        self.counter
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("select value from settings where key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn set(&self, key: &str, value: &str) -> Result<()> {
        self.db.execute(
            "insert or replace into settings values (?1, ?2)",
            [key, value],
        )?;
        Ok(())
    }

    pub fn forget(&self, key: &str) -> Result<()> {
        self.db
            .execute("delete from settings where key = ?1", [key])?;
        Ok(())
    }

    /// How far Mandi's clock is ahead of this computer's.
    pub fn clock_ms(&self) -> Result<i64> {
        Ok(self
            .setting("clock_ms")?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0))
    }

    /// Now, by Mandi's clock.
    pub fn now(&self) -> Result<DateTime<Utc>> {
        Ok((Utc::now() + TimeDelta::milliseconds(self.clock_ms()?)).trunc_subsecs(3))
    }

    /// The shops the account that just logged in works at. If the shop this
    /// computer was selling for isn't one of them, it stops selling for it.
    pub fn set_shops(&mut self, shops: &[Shop]) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute("update shops set allowed = 0", [])?;
        for s in shops {
            tx.execute(
                "insert or replace into shops values (?1, ?2, 1)",
                [&s.id.to_string(), &s.name],
            )?;
        }
        tx.execute(
            "delete from settings where key = 'shop' \
             and value not in (select id from shops where allowed)",
            [],
        )?;
        Ok(tx.commit()?)
    }

    pub fn choose_shop(&self, shop: Uuid) -> Result<()> {
        self.set("shop", &shop.to_string())
    }

    pub fn leave_shop(&self) -> Result<()> {
        self.forget("shop")
    }

    pub fn shop(&self) -> Result<Option<Shop>> {
        Ok(self
            .db
            .query_row(
                "select id, name from shops \
                 where id = (select value from settings where key = 'shop')",
                [],
                shop_row,
            )
            .optional()?)
    }

    fn allowed_shops(&self) -> Result<Vec<Shop>> {
        Ok(self
            .db
            .prepare("select id, name from shops where allowed order by name")?
            .query_map([], shop_row)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_products(&mut self, shop: Uuid, products: &[Listed]) -> Result<()> {
        let shop = shop.to_string();
        let tx = self.db.transaction()?;
        tx.execute("delete from products where shop = ?1", [&shop])?;
        for p in products {
            tx.execute(
                "insert into products values (?1, ?2, ?3, ?4, ?5)",
                params![shop, p.id.to_string(), p.title, p.price_paise, p.stock],
            )?;
        }
        Ok(tx.commit()?)
    }

    /// A product's title and price, as last heard from Mandi.
    pub fn price(&self, shop: Uuid, product: Uuid) -> Result<Option<(String, i64)>> {
        Ok(self
            .db
            .query_row(
                "select title, price_paise from products where shop = ?1 and id = ?2",
                [shop.to_string(), product.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn save_sale(&self, shop: Uuid, sale: &CounterSale) -> Result<()> {
        self.db.execute(
            "insert into sales (id, shop, sold_at_ms, sale) values (?1, ?2, ?3, ?4)",
            params![
                sale.id.to_string(),
                shop.to_string(),
                sale.sold_at.timestamp_millis(),
                to_json(sale)?
            ],
        )?;
        Ok(())
    }

    /// Includes shops this account can't sell for: whoever can will send them.
    pub fn shops_with_unsent_sales(&self) -> Result<Vec<Shop>> {
        Ok(self
            .db
            .prepare(
                "select id, name from shops \
                 where id in (select shop from sales where state = 'waiting') order by name",
            )?
            .query_map([], shop_row)?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The oldest sales Mandi hasn't got.
    pub fn unsent(&self, shop: Uuid, limit: usize) -> Result<Vec<CounterSale>> {
        Ok(self
            .db
            .prepare(
                "select sale from sales where shop = ?1 and state = 'waiting' \
                 order by id limit ?2",
            )?
            .query_map(params![shop.to_string(), limit as i64], |r| {
                from_json(r.get(0)?)
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Notes Mandi's answer about a sale. One it took comes off our copy of
    /// the stock, until the next copy arrives.
    pub fn settle(
        &mut self,
        shop: Uuid,
        sale: &CounterSale,
        state: SaleState,
        short: &[String],
    ) -> Result<()> {
        let old = (self.now()? - TimeDelta::days(KEEP_DAYS)).timestamp_millis();
        let tx = self.db.transaction()?;
        let state_text = match state {
            SaleState::Waiting => "waiting",
            SaleState::Sent => "sent",
            SaleState::Refused => "refused",
        };
        tx.execute(
            "update sales set state = ?2, short = ?3 where id = ?1",
            params![sale.id.to_string(), state_text, to_json(&short)?],
        )?;
        if state == SaleState::Sent {
            for l in &sale.lines {
                tx.execute(
                    "update products set stock = max(stock - ?3, 0) where shop = ?1 and id = ?2",
                    params![shop.to_string(), l.product_id.0.to_string(), l.qty],
                )?;
            }
        }
        tx.execute(
            "delete from sales where state = 'sent' and sold_at_ms < ?1",
            [old],
        )?;
        Ok(tx.commit()?)
    }

    pub fn load_count(&self, shop: Uuid) -> Result<LocalCount> {
        let row: Option<(Option<String>, Vec<u8>, bool)> = self
            .db
            .query_row(
                "select count_id, doc, sent from counts where shop = ?1",
                [shop.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (id, doc, sent) = row.unwrap_or((None, Vec::new(), true));
        Ok(LocalCount {
            id: id.map(uuid).transpose()?,
            doc: Count::load(&doc)?,
            sent,
        })
    }

    pub fn save_count(&self, shop: Uuid, mut count: LocalCount) -> Result<()> {
        self.db.execute(
            "insert into counts (shop, count_id, doc, sent) values (?1, ?2, ?3, ?4) \
             on conflict (shop) do update set count_id = excluded.count_id, \
             doc = excluded.doc, sent = excluded.sent",
            params![
                shop.to_string(),
                count.id.map(|id| id.to_string()),
                count.doc.save(),
                count.sent
            ],
        )?;
        Ok(())
    }

    fn mine(&self, count: &Count) -> Vec<Entry> {
        let mut all = count.entries();
        all.retain(|e| e.counter == self.counter);
        all
    }

    pub fn merge_count(&self, shop: Uuid, id: Option<Uuid>, theirs: &[u8]) -> Result<()> {
        let mut count = self.load_count(shop)?;
        let sent = self.mine(&Count::load(theirs)?) == self.mine(&count.doc);
        let new = count.doc.merge(theirs)?;
        if new || count.id != id || count.sent != sent {
            count.id = id;
            count.sent = sent;
            self.save_count(shop, count)?;
        }
        Ok(())
    }

    /// The count is over. Ours starts empty again, and numbers that came too
    /// late are named so they can be counted next time.
    pub fn close_count(&self, shop: Uuid, theirs: &[u8], changes: Vec<Change>) -> Result<()> {
        let used = self.mine(&Count::load(theirs)?);
        let mut unused = Vec::new();
        for e in self.mine(&self.load_count(shop)?.doc) {
            if !used.contains(&e) {
                let title = self.price(shop, e.product)?.map(|(title, _)| title);
                unused.push(title.unwrap_or_else(|| "A deleted product".to_owned()));
            }
        }
        let last = to_json(&Finished { changes, unused })?;
        self.db.execute(
            "insert or replace into counts (shop, count_id, doc, sent, last) \
             values (?1, null, x'', 1, ?2)",
            [shop.to_string(), last],
        )?;
        Ok(())
    }

    fn last_count(&self, shop: Uuid) -> Result<Option<Finished>> {
        let last: Option<Option<String>> = self
            .db
            .query_row(
                "select last from counts where shop = ?1",
                [shop.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(last.flatten().map(from_json).transpose()?)
    }

    fn products(&self, shop: Uuid, count: &Count) -> Result<Vec<Product>> {
        let waiting = self.unsent(shop, i64::MAX as usize)?;
        let entries = count.entries();
        let counted = |product: Uuid, mine: bool| {
            entries
                .iter()
                .filter(|e| e.product == product && (e.counter == self.counter) == mine)
                .map(|e| e.qty)
                .reduce(|a, b| a + b)
        };
        Ok(self
            .db
            .prepare(
                "select id, title, price_paise, stock from products \
                 where shop = ?1 order by title collate nocase, id",
            )?
            .query_map([shop.to_string()], |r| {
                let id = uuid(r.get(0)?)?;
                let unsent: i64 = waiting
                    .iter()
                    .flat_map(|s| &s.lines)
                    .filter(|l| l.product_id.0 == id)
                    .map(|l| i64::from(l.qty))
                    .sum();
                Ok(Product {
                    id,
                    title: r.get(1)?,
                    price_paise: r.get(2)?,
                    stock: (r.get::<_, i64>(3)? - unsent).max(0),
                    mine: counted(id, true),
                    others: counted(id, false),
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn sales(&self, shop: Uuid) -> Result<Vec<PastSale>> {
        Ok(self
            .db
            .prepare(
                "select sale, state, short from sales where shop = ?1 \
                 order by sold_at_ms desc, id desc limit 200",
            )?
            .query_map([shop.to_string()], |r| {
                let sale: CounterSale = from_json(r.get(0)?)?;
                let items: Vec<String> = sale
                    .lines
                    .iter()
                    .map(|l| format!("{} × {}", l.title, l.qty))
                    .collect();
                Ok(PastSale {
                    id: sale.id,
                    sold_at: sale.sold_at,
                    paid_by: sale.paid_by,
                    total_paise: sale.total_paise(),
                    items: items.join(", "),
                    state: match r.get::<_, String>(1)?.as_str() {
                        "sent" => SaleState::Sent,
                        "refused" => SaleState::Refused,
                        _ => SaleState::Waiting,
                    },
                    short: from_json(r.get(2)?)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn today(&self, shop: Uuid) -> Result<Today> {
        let now = self.now()?.timestamp_millis() + INDIA_AHEAD_MS;
        let midnight = now - now.rem_euclid(DAY_MS) - INDIA_AHEAD_MS;
        let mut today = Today::default();
        let mut query = self
            .db
            .prepare("select sale from sales where shop = ?1 and sold_at_ms >= ?2")?;
        let sales = query.query_map(params![shop.to_string(), midnight], |r| {
            from_json::<CounterSale>(r.get(0)?)
        })?;
        for sale in sales {
            let sale = sale?;
            today.sales += 1;
            *match sale.paid_by {
                PaidBy::Cash => &mut today.cash_paise,
                PaidBy::Upi => &mut today.upi_paise,
            } += sale.total_paise();
        }
        Ok(today)
    }

    pub fn screen(&self, problem: Option<String>) -> Result<Screen> {
        let shop = self.shop()?;
        let mut screen = Screen {
            logged_in: self.setting("token")?.is_some(),
            shop: shop.clone(),
            shops: self.allowed_shops()?,
            products: Vec::new(),
            waiting: self.db.query_row(
                "select count(*) from sales where state = 'waiting'",
                [],
                |r| r.get(0),
            )?,
            count_sent: true,
            last_count: None,
            today: Today::default(),
            sales: Vec::new(),
            problem,
        };
        if let Some(shop) = shop {
            let count = self.load_count(shop.id)?;
            screen.count_sent = count.sent;
            screen.products = self.products(shop.id, &count.doc)?;
            screen.last_count = self.last_count(shop.id)?;
            screen.today = self.today(shop.id)?;
            screen.sales = self.sales(shop.id)?;
        }
        Ok(screen)
    }
}
