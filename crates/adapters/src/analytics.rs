//! ClickHouse: sales facts for reports (design §6 row 7, §7.5). A projection:
//! it can be emptied and rebuilt from the event log.
//!
//! It knows what was sold, where and when, but nothing about who bought it.

use chrono::{DateTime, NaiveDate, Utc};
use clickhouse::{Client, Row};
use domain::{OrderId, ProductId, ShopId, ZoneId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// One row per order line. The same delivery recorded twice has the same key,
/// so `final` counts it once.
const CREATE: &str = "create table if not exists sale_lines (\
    shop_id UUID, delivered_at DateTime64(3, 'Asia/Kolkata'), order_id UUID, product_id UUID, \
    title String, zone_id Nullable(UUID), qty UInt32, paise Int64\
    ) engine = ReplacingMergeTree partition by toYYYYMM(delivered_at) \
    order by (shop_id, delivered_at, order_id, product_id)";
/// Products listed in a report.
const TOP_PRODUCTS: u32 = 10;

#[derive(Debug, Clone, PartialEq)]
pub struct SoldLine {
    pub product: ProductId,
    pub title: String,
    pub qty: u32,
    pub price_paise: i64,
}

/// A delivered order, without its customer.
#[derive(Debug, Clone, PartialEq)]
pub struct Sale {
    pub order: OrderId,
    pub shop: ShopId,
    pub zone: Option<ZoneId>,
    pub delivered_at: DateTime<Utc>,
    pub lines: Vec<SoldLine>,
}

#[derive(Row, Serialize, Deserialize)]
struct LineRow {
    #[serde(with = "clickhouse::serde::uuid")]
    shop_id: Uuid,
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis")]
    delivered_at: DateTime<Utc>,
    #[serde(with = "clickhouse::serde::uuid")]
    order_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    product_id: Uuid,
    title: String,
    #[serde(with = "clickhouse::serde::uuid::option")]
    zone_id: Option<Uuid>,
    qty: u32,
    paise: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Row, Serialize, Deserialize)]
pub struct Totals {
    pub orders: u64,
    /// Item prices only, before Mandi's commission.
    pub paise: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Row, Serialize, Deserialize)]
pub struct HourSales {
    /// 0 to 23, in India.
    pub hour: u8,
    pub paise: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Row, Serialize, Deserialize)]
pub struct ZoneSales {
    #[serde(with = "clickhouse::serde::uuid::option")]
    pub zone_id: Option<Uuid>,
    pub orders: u64,
    pub paise: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Row, Serialize, Deserialize)]
pub struct ProductSales {
    /// The name it was last sold under.
    pub title: String,
    pub qty: u64,
    pub paise: i64,
}

/// One shop's sales between two days, both included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub totals: Totals,
    /// Only hours with sales, earliest first.
    pub by_hour: Vec<HourSales>,
    /// Most money first.
    pub by_zone: Vec<ZoneSales>,
    pub by_product: Vec<ProductSales>,
}

/// The part every report query shares: one shop, whole days in India.
macro_rules! report_sql {
    ($select:literal, $rest:literal) => {
        concat!(
            "select ",
            $select,
            " from sale_lines final where shop_id = ? \
             and delivered_at >= toDateTime64(?, 3, 'Asia/Kolkata') \
             and delivered_at < toDateTime64(?, 3, 'Asia/Kolkata') ",
            $rest
        )
    };
}

#[derive(Clone)]
pub struct Analytics {
    client: Client,
}

impl Analytics {
    /// Creates the database and table if they are missing.
    pub async fn connect(
        url: &str,
        user: &str,
        password: &str,
        database: &str,
    ) -> anyhow::Result<Analytics> {
        let server = Client::default()
            .with_url(url)
            .with_user(user)
            .with_password(password);
        server
            .query("create database if not exists ?")
            .bind(clickhouse::sql::Identifier(database))
            .execute()
            .await?;
        let client = server.with_database(database);
        client.query(CREATE).execute().await?;
        Ok(Analytics { client })
    }

    /// Records a delivered order. Recording it again changes nothing.
    pub async fn record(&self, sale: &Sale) -> anyhow::Result<()> {
        self.record_all(std::slice::from_ref(sale)).await
    }

    pub async fn record_all(&self, sales: &[Sale]) -> anyhow::Result<()> {
        let mut insert = self.client.insert::<LineRow>("sale_lines").await?;
        for sale in sales {
            for l in &sale.lines {
                insert
                    .write(&LineRow {
                        shop_id: sale.shop.0,
                        delivered_at: sale.delivered_at,
                        order_id: sale.order.0,
                        product_id: l.product.0,
                        title: l.title.clone(),
                        zone_id: sale.zone.map(|z| z.0),
                        qty: l.qty,
                        paise: l.price_paise * i64::from(l.qty),
                    })
                    .await?;
            }
        }
        insert.end().await?;
        Ok(())
    }

    /// Runs one report query for this shop and these days.
    fn ask(
        &self,
        sql: &str,
        shop: ShopId,
        from: NaiveDate,
        to: NaiveDate,
    ) -> clickhouse::query::Query {
        let midnight = |d: NaiveDate| format!("{d} 00:00:00");
        self.client
            .query(sql)
            .bind(shop.0)
            .bind(midnight(from))
            .bind(midnight(to.succ_opt().unwrap_or(to)))
    }

    pub async fn report(
        &self,
        shop: ShopId,
        from: NaiveDate,
        to: NaiveDate,
    ) -> anyhow::Result<Report> {
        const TOTALS: &str = report_sql!("uniqExact(order_id) as orders, sum(paise) as paise", "");
        const BY_HOUR: &str = report_sql!(
            "toHour(delivered_at) as hour, sum(paise) as paise",
            "group by hour order by hour"
        );
        const BY_ZONE: &str = report_sql!(
            "zone_id, uniqExact(order_id) as orders, sum(paise) as paise",
            "group by zone_id order by paise desc, zone_id"
        );
        const BY_PRODUCT: &str = report_sql!(
            "argMax(title, delivered_at) as title, sum(qty) as qty, sum(paise) as paise",
            "group by product_id order by paise desc, product_id limit ?"
        );
        Ok(Report {
            totals: self.ask(TOTALS, shop, from, to).fetch_one().await?,
            by_hour: self.ask(BY_HOUR, shop, from, to).fetch_all().await?,
            by_zone: self.ask(BY_ZONE, shop, from, to).fetch_all().await?,
            by_product: self
                .ask(BY_PRODUCT, shop, from, to)
                .bind(TOP_PRODUCTS)
                .fetch_all()
                .await?,
        })
    }

    /// Empties the table, before a rebuild.
    pub async fn clear(&self) -> anyhow::Result<()> {
        self.client
            .query("truncate table sale_lines")
            .execute()
            .await?;
        Ok(())
    }

    /// Cheap round trip for /health.
    pub async fn ping(&self) -> anyhow::Result<()> {
        self.client.query("select 1").fetch_one::<u8>().await?;
        Ok(())
    }

    /// Deletes the whole database. Tests give each run its own.
    pub async fn drop_database(&self, database: &str) -> anyhow::Result<()> {
        self.client
            .query("drop database if exists ?")
            .bind(clickhouse::sql::Identifier(database))
            .execute()
            .await?;
        Ok(())
    }
}
