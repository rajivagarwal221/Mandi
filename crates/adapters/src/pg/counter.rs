//! Sales made at a shop's counter, and turning a finished stock count into
//! stock (design §7.8).

use chrono::{DateTime, Utc};
use domain::{CounterSale, ProductId, ShopId, UserId};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::RepoError;

/// What came of sending one sale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recorded {
    /// Saved. Lists the products Mandi thought the shop had too few of.
    New { short: Vec<String> },
    /// This sale was already here.
    Already,
    /// Another shop's sale has this id.
    IdTaken,
}

/// Saves a counter sale and takes it off the stock, once. The goods have
/// already left the shop, so a sale is never refused for lack of stock:
/// stock stops at zero and the rest is noted as short.
pub async fn record_sale(
    pool: &PgPool,
    shop: ShopId,
    sent_by: UserId,
    sale: &CounterSale,
) -> Result<Recorded, RepoError> {
    let mut tx = pool.begin().await?;
    let new = sqlx::query(
        "insert into counter_sales (id, shop_id, sold_at, paid_by, total_paise, sent_by) \
         values ($1, $2, $3, $4, $5, $6) on conflict (id) do nothing",
    )
    .bind(sale.id)
    .bind(shop.0)
    .bind(sale.sold_at)
    .bind(sale.paid_by.as_str())
    .bind(sale.total_paise())
    .bind(sent_by.0)
    .execute(&mut *tx)
    .await?;
    if new.rows_affected() == 0 {
        let owner: Uuid = sqlx::query_scalar("select shop_id from counter_sales where id = $1")
            .bind(sale.id)
            .fetch_one(&mut *tx)
            .await?;
        return Ok(if owner == shop.0 {
            Recorded::Already
        } else {
            Recorded::IdTaken
        });
    }
    let mut lines: Vec<_> = sale.lines.iter().collect();
    // Everything that locks several stock rows takes them in this order.
    lines.sort_by_key(|l| l.product_id);
    let mut missing = Vec::new();
    for l in lines {
        let row: Option<(i32, Option<DateTime<Utc>>)> = sqlx::query_as(
            "select qty, counted_at from inventory where product_id = $1 and shop_id = $2 \
             for update",
        )
        .bind(l.product_id.0)
        .bind(shop.0)
        .fetch_optional(&mut *tx)
        .await?;
        let (had, counted_at) = row.unwrap_or((0, None));
        let mut short = 0;
        if counted_at.is_none_or(|at| at < sale.sold_at) {
            short = (l.qty - had).max(0);
            sqlx::query(
                "update inventory set qty = greatest(qty - $3, 0) \
                 where product_id = $1 and shop_id = $2",
            )
            .bind(l.product_id.0)
            .bind(shop.0)
            .bind(l.qty)
            .execute(&mut *tx)
            .await?;
        }
        if short > 0 {
            missing.push(l.title.clone());
        }
        sqlx::query(
            "insert into counter_sale_lines (sale_id, product_id, title, price_paise, qty, short) \
             values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(sale.id)
        .bind(l.product_id.0)
        .bind(&l.title)
        .bind(l.price_paise)
        .bind(l.qty)
        .bind(short)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Recorded::New { short: missing })
}

/// Today's counter takings, in Indian time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, FromRow)]
pub struct Takings {
    pub sales: i64,
    pub cash_paise: i64,
    pub upi_paise: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, FromRow)]
pub struct PastSale {
    pub id: Uuid,
    pub sold_at: DateTime<Utc>,
    pub paid_by: String,
    pub total_paise: i64,
    /// "Red roses × 2, Lilies × 1"
    pub items: String,
    /// The products Mandi thought the shop had too few of.
    pub short: Option<String>,
}

pub async fn takings_today(pool: &PgPool, shop: ShopId) -> Result<Takings, RepoError> {
    Ok(sqlx::query_as(
        "select count(*) as sales, \
           coalesce(sum(total_paise) filter (where paid_by = 'cash'), 0)::bigint as cash_paise, \
           coalesce(sum(total_paise) filter (where paid_by = 'upi'), 0)::bigint as upi_paise \
         from counter_sales where shop_id = $1 and sold_at >= \
           date_trunc('day', now() at time zone 'Asia/Kolkata') at time zone 'Asia/Kolkata'",
    )
    .bind(shop.0)
    .fetch_one(pool)
    .await?)
}

/// The shop's 20 latest counter sales.
pub async fn latest(pool: &PgPool, shop: ShopId) -> Result<Vec<PastSale>, RepoError> {
    Ok(sqlx::query_as(
        "select s.id, s.sold_at, s.paid_by, s.total_paise, \
           string_agg(l.title || ' × ' || l.qty, ', ' order by l.title) as items, \
           string_agg(l.title, ', ' order by l.title) filter (where l.short > 0) as short \
         from (select * from counter_sales where shop_id = $1 \
               order by sold_at desc, id desc limit 20) s \
         join counter_sale_lines l on l.sale_id = s.id \
         group by s.id, s.sold_at, s.paid_by, s.total_paise order by s.sold_at desc, s.id desc",
    )
    .bind(shop.0)
    .fetch_all(pool)
    .await?)
}

/// What the counters found of one product, all together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub product: ProductId,
    pub title: String,
    pub qty: i64,
    /// When the first of them looked.
    pub at: DateTime<Utc>,
}

/// What a finished count did to one product's stock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub product_id: ProductId,
    pub title: String,
    pub counted: i64,
    /// Counted, but already promised to online orders.
    pub reserved: i64,
    /// Sold at a counter after it was counted.
    pub sold_since: i64,
    pub before: i32,
    pub after: i32,
    /// The stock was set by someone after this was counted, so it was left alone.
    pub outdated: bool,
}

/// One shop's stock counts, locked: everyone else waits until `commit`.
pub struct Counts {
    tx: Transaction<'static, Postgres>,
    shop: ShopId,
}

impl Counts {
    pub async fn lock(pool: &PgPool, shop: ShopId) -> Result<Counts, RepoError> {
        let mut tx = pool.begin().await?;
        sqlx::query("select 1 from shops where id = $1 for no key update")
            .bind(shop.0)
            .execute(&mut *tx)
            .await?;
        Ok(Counts { tx, shop })
    }

    /// The count going on now, if any.
    pub async fn open(&mut self) -> Result<Option<Uuid>, RepoError> {
        Ok(sqlx::query_scalar(
            "select id from stock_counts where shop_id = $1 and finished_at is null",
        )
        .bind(self.shop.0)
        .fetch_optional(&mut *self.tx)
        .await?)
    }

    pub async fn start(&mut self) -> Result<Uuid, RepoError> {
        let id = Uuid::now_v7();
        sqlx::query("insert into stock_counts (id, shop_id) values ($1, $2)")
            .bind(id)
            .bind(self.shop.0)
            .execute(&mut *self.tx)
            .await?;
        Ok(id)
    }

    /// `Some(None)` while the count goes on, `Some(Some(result))` once it's
    /// finished, `None` if this shop has no such count.
    pub async fn result(&mut self, id: Uuid) -> Result<Option<Option<Vec<Change>>>, RepoError> {
        let row: Option<Option<sqlx::types::Json<Vec<Change>>>> =
            sqlx::query_scalar("select result from stock_counts where id = $1 and shop_id = $2")
                .bind(id)
                .bind(self.shop.0)
                .fetch_optional(&mut *self.tx)
                .await?;
        Ok(row.map(|r| r.map(|json| json.0)))
    }

    /// Closes the count and sets the stock of every product somebody counted.
    pub async fn finish(
        &mut self,
        id: Uuid,
        by: UserId,
        found: &[Found],
    ) -> Result<Vec<Change>, RepoError> {
        let mut found: Vec<&Found> = found.iter().collect();
        found.sort_by_key(|f| f.product);
        let mut changes = Vec::with_capacity(found.len());
        for f in found {
            changes.push(self.set(f).await?);
        }
        sqlx::query(
            "update stock_counts set finished_at = now(), finished_by = $2, result = $3 \
             where id = $1",
        )
        .bind(id)
        .bind(by.0)
        .bind(sqlx::types::Json(&changes))
        .execute(&mut *self.tx)
        .await?;
        Ok(changes)
    }

    async fn set(&mut self, f: &Found) -> Result<Change, RepoError> {
        sqlx::query(
            "insert into inventory (product_id, shop_id, qty) values ($1, $2, 0) \
             on conflict (product_id) do nothing",
        )
        .bind(f.product.0)
        .bind(self.shop.0)
        .execute(&mut *self.tx)
        .await?;
        // Holding this row keeps checkouts, cancellations and counter sales of
        // this product waiting, so the sums below can't change under us.
        let (before, counted_at): (i32, Option<DateTime<Utc>>) = sqlx::query_as(
            "select qty, counted_at from inventory where product_id = $1 and shop_id = $2 \
             for update",
        )
        .bind(f.product.0)
        .bind(self.shop.0)
        .fetch_one(&mut *self.tx)
        .await?;
        // Ordered online, and still on the shelf when it was counted.
        let reserved: i64 = sqlx::query_scalar(
            "select coalesce(sum(l.qty), 0)::bigint from order_lines l \
             join orders o on o.id = l.order_id left join deliveries d on d.order_id = o.id \
             where l.product_id = $1 and o.shop_id = $2 and (\
               o.status in ('held', 'awaiting_payment', 'paid') \
               or (o.status in ('out_for_delivery', 'delivered') \
                   and coalesce(d.picked_up_at, o.updated_at) > $3))",
        )
        .bind(f.product.0)
        .bind(self.shop.0)
        .bind(f.at)
        .fetch_one(&mut *self.tx)
        .await?;
        let sold_since: i64 = sqlx::query_scalar(
            "select coalesce(sum(l.qty), 0)::bigint from counter_sale_lines l \
             join counter_sales s on s.id = l.sale_id \
             where l.product_id = $1 and s.shop_id = $2 and s.sold_at > $3",
        )
        .bind(f.product.0)
        .bind(self.shop.0)
        .bind(f.at)
        .fetch_one(&mut *self.tx)
        .await?;
        let outdated = counted_at.is_some_and(|at| at > f.at);
        let after = if outdated {
            before
        } else {
            (f.qty - reserved - sold_since).clamp(0, i64::from(i32::MAX)) as i32
        };
        if !outdated {
            sqlx::query("update inventory set qty = $2, counted_at = $3 where product_id = $1")
                .bind(f.product.0)
                .bind(after)
                .bind(f.at)
                .execute(&mut *self.tx)
                .await?;
        }
        Ok(Change {
            product_id: f.product,
            title: f.title.clone(),
            counted: f.qty,
            reserved,
            sold_since,
            before,
            after,
            outdated,
        })
    }

    pub async fn commit(self) -> Result<(), RepoError> {
        Ok(self.tx.commit().await?)
    }
}
