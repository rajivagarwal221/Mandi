//! RisingWave: live views that keep themselves up to date as events arrive
//! from NATS (design §6 row 12, §7.5). A projection: drop it and it rebuilds
//! itself from the start of the event log.
//!
//! The raw events carry customers' ids and addresses, which don't belong here:
//! the source itself stores nothing, and `facts` keeps only harmless fields.

use anyhow::ensure;
use chrono::{DateTime, Utc};
use domain::ShopId;
use serde::Serialize;
use sqlx::{AssertSqlSafe, PgPool, postgres::PgPoolOptions};
use uuid::Uuid;

/// Minutes after payment at which an undelivered order is late.
pub const LATE_AFTER_MINUTES: i64 = 45;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LateOrder {
    pub order_id: Uuid,
    pub zone_id: Option<Uuid>,
    pub paid_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ZoneDemand {
    pub zone_id: Option<Uuid>,
    /// The start of a 5-minute window.
    pub since: DateTime<Utc>,
    pub orders: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct RidersNow {
    pub free: i64,
    pub busy: i64,
}

#[derive(Clone)]
pub struct Live {
    pool: PgPool,
    schema: String,
}

/// The views, in the order they depend on each other. `{s}` is the schema,
/// `{n}` NATS's address, `{stream}` and `{p}` the stream and subject prefix.
///
/// `{reader}` names our reading position, which NATS remembers. It is new each
/// time the source is created, so rebuilt views start from the first event.
///
/// Every time is the earliest one seen for its kind, so an event sent twice,
/// or before another it should follow, gives the same answer.
const VIEWS: [&str; 7] = [
    "create source if not exists {s}.events (id varchar, kind varchar, occurred_at timestamptz, \
     aggregate_id varchar, payload jsonb) with (connector = 'nats', connect_mode = 'plain', \
     server_url = '{n}', stream = '{stream}', subject = '{p}.>', scan.startup.mode = 'earliest', \
     consumer.durable_name = '{reader}') format plain encode json",
    "create materialized view if not exists {s}.facts as \
     select id, kind, occurred_at, aggregate_id, payload->>'shop_id' as shop_id, \
       payload->>'zone_id' as zone_id, payload->>'rider_id' as rider_id from {s}.events \
     where kind like 'order.%' or kind like 'delivery.%' or kind like 'rider.%'",
    "create materialized view if not exists {s}.order_times as \
     select aggregate_id as order_id, max(shop_id) as shop_id, max(zone_id) as zone_id, \
       min(occurred_at) filter (where kind = 'order.placed') as placed_at, \
       min(occurred_at) filter (where kind = 'order.paid') as paid_at, \
       min(occurred_at) filter (where kind in \
         ('order.delivered', 'order.cancelled', 'order.expired')) as ended_at \
     from {s}.facts where kind like 'order.%' group by aggregate_id",
    "create materialized view if not exists {s}.late_orders as \
     select order_id, shop_id, zone_id, paid_at from {s}.order_times \
     where ended_at is null and paid_at + interval '{late} minutes' < now()",
    "create materialized view if not exists {s}.demand_5m as \
     select zone_id, window_start as since, count(*) as orders \
     from tumble({s}.order_times, placed_at, interval '5 minutes') \
     where placed_at + interval '2 hours' > now() group by zone_id, window_start",
    "create materialized view if not exists {s}.rider_jobs as \
     select j.rider_id from (select aggregate_id, kind, rider_id, \
         row_number() over (partition by aggregate_id order by occurred_at desc) as n \
       from {s}.facts where kind like 'delivery.%') j \
     left join {s}.order_times o on o.order_id = j.aggregate_id \
     where j.n = 1 and j.kind = 'delivery.assigned' and o.ended_at is null",
    "create materialized view if not exists {s}.riders_on_duty as \
     select rider_id from (select aggregate_id as rider_id, kind, \
         row_number() over (partition by aggregate_id order by occurred_at desc) as n \
       from {s}.facts where kind like 'rider.%') d \
     where n = 1 and kind = 'rider.on_duty'",
];

fn id(raw: Option<String>) -> Option<Uuid> {
    raw.as_deref().and_then(|s| Uuid::parse_str(s).ok())
}

impl Live {
    /// Connects and creates whatever views are missing, which takes about 20
    /// seconds the first time. Don't run two of these at once on a fresh
    /// RisingWave: v3.1.2 stalls when views are created in parallel. `nats` is NATS's
    /// address as seen from inside RisingWave's container. The API uses the
    /// schema `live`; tests use a unique one.
    pub async fn connect(
        url: &str,
        nats: &str,
        stream: &str,
        prefix: &str,
        schema: &str,
    ) -> anyhow::Result<Live> {
        for name in [stream, prefix, schema] {
            let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
            ensure!(
                !name.is_empty() && name.chars().all(plain),
                "bad name {name:?}"
            );
        }
        ensure!(!nats.contains('\''), "bad NATS address");
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(std::time::Duration::from_secs(4))
            .connect(url)
            .await?;
        let live = Live {
            pool,
            schema: schema.to_owned(),
        };
        live.run("create schema if not exists {s}".to_owned())
            .await?;
        let reader = format!("{schema}_{}", Uuid::new_v4().simple());
        for view in VIEWS {
            let sql = view
                .replace("{n}", nats)
                .replace("{stream}", stream)
                .replace("{p}", prefix)
                .replace("{reader}", &reader)
                .replace("{late}", &LATE_AFTER_MINUTES.to_string());
            live.run(sql).await?;
        }
        Ok(live)
    }

    /// Runs one of our own statements. Nothing a person typed gets in here:
    /// every name was checked in `connect`.
    async fn run(&self, sql: String) -> anyhow::Result<()> {
        let sql = sql.replace("{s}", &self.schema);
        sqlx::raw_sql(AssertSqlSafe(sql))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    fn sql(&self, sql: &str) -> AssertSqlSafe<String> {
        AssertSqlSafe(sql.replace("{s}", &self.schema))
    }

    /// This shop's late orders, longest wait first.
    pub async fn late_orders(&self, shop: ShopId) -> anyhow::Result<Vec<LateOrder>> {
        let rows: Vec<(String, Option<String>, DateTime<Utc>)> = sqlx::query_as(self.sql(
            "select order_id, zone_id, paid_at from {s}.late_orders \
             where shop_id = $1 order by paid_at limit 100",
        ))
        .bind(shop.0.to_string())
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(order, zone, paid_at)| {
                Some(LateOrder {
                    order_id: id(Some(order))?,
                    zone_id: id(zone),
                    paid_at,
                })
            })
            .collect())
    }

    /// Late orders in each zone, for every shop.
    pub async fn late_by_zone(&self) -> anyhow::Result<Vec<(Option<Uuid>, i64)>> {
        let rows: Vec<(Option<String>, i64)> =
            sqlx::query_as(self.sql("select zone_id, count(*) from {s}.late_orders group by 1"))
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(z, n)| (id(z), n)).collect())
    }

    /// Orders placed in each zone in 5-minute windows, over the last 2 hours.
    pub async fn demand(&self) -> anyhow::Result<Vec<ZoneDemand>> {
        let rows: Vec<(Option<String>, DateTime<Utc>, i64)> = sqlx::query_as(
            self.sql("select zone_id, since, orders from {s}.demand_5m order by since, zone_id"),
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(zone, since, orders)| ZoneDemand {
                zone_id: id(zone),
                since,
                orders,
            })
            .collect())
    }

    pub async fn riders(&self) -> anyhow::Result<RidersNow> {
        let (on_duty, busy): (i64, i64) = sqlx::query_as(self.sql(
            "select (select count(*) from {s}.riders_on_duty), \
             (select count(*) from {s}.riders_on_duty d where d.rider_id in \
               (select rider_id from {s}.rider_jobs))",
        ))
        .fetch_one(&self.pool)
        .await?;
        Ok(RidersNow {
            free: on_duty - busy,
            busy,
        })
    }

    /// Cheap round trip for /health.
    pub async fn ping(&self) -> anyhow::Result<()> {
        sqlx::query("select 1").execute(&self.pool).await?;
        Ok(())
    }

    /// Deletes every view. The next `connect` rebuilds them from the log.
    pub async fn drop_views(&self) -> anyhow::Result<()> {
        self.run("drop schema if exists {s} cascade".to_owned())
            .await
    }
}
