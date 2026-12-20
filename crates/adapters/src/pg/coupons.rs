//! Coupons Mandi's admins make and Mandi pays for.

use chrono::{DateTime, Utc};
use domain::{Coupon, CouponCode, UserId};
use serde::Serialize;
use sqlx::PgPool;

use super::RepoError;

/// A coupon as admins and customers see it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Listed {
    #[serde(flatten)]
    pub coupon: Coupon,
    pub ends_at: DateTime<Utc>,
    pub active: bool,
    /// Orders that used it and weren't cancelled or left unpaid.
    pub uses: i64,
}

#[derive(sqlx::FromRow)]
struct Row {
    code: String,
    percent_off: i16,
    max_off_paise: i64,
    min_subtotal_paise: i64,
    free_delivery: bool,
    ends_at: DateTime<Utc>,
    active: bool,
    uses: i64,
}

impl Row {
    fn into_listed(self) -> Result<Listed, RepoError> {
        let bad = || {
            RepoError::Db(sqlx::Error::Decode(
                format!("bad coupon {:?}", self.code).into(),
            ))
        };
        let code = CouponCode::new(&self.code).map_err(|_| bad())?;
        let coupon = Coupon::new(
            code,
            self.percent_off,
            self.max_off_paise,
            self.min_subtotal_paise,
            self.free_delivery,
        )
        .map_err(|_| bad())?;
        Ok(Listed {
            coupon,
            ends_at: self.ends_at,
            active: self.active,
            uses: self.uses,
        })
    }
}

/// The select every coupon query starts with, as a literal so the SQL stays static.
macro_rules! select {
    () => {
        "select c.code, c.percent_off, c.max_off_paise, c.min_subtotal_paise, \
     c.free_delivery, c.ends_at, c.active, \
     (select count(*) from orders o where o.coupon_code = c.code \
        and o.status not in ('cancelled', 'expired')) as uses \
     from coupons c"
    };
}

/// `CouponTaken` when the code is in use.
pub async fn create(
    pool: &PgPool,
    coupon: &Coupon,
    ends_at: DateTime<Utc>,
    by: UserId,
) -> Result<(), RepoError> {
    sqlx::query(
        "insert into coupons (code, percent_off, max_off_paise, min_subtotal_paise, \
         free_delivery, ends_at, created_by) values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(coupon.code.as_str())
    .bind(coupon.percent_off)
    .bind(coupon.max_off_paise)
    .bind(coupon.min_subtotal_paise)
    .bind(coupon.free_delivery)
    .bind(ends_at)
    .bind(by.0)
    .execute(pool)
    .await?;
    Ok(())
}

/// Every coupon, newest first, for admins.
pub async fn all(pool: &PgPool) -> Result<Vec<Listed>, RepoError> {
    let rows: Vec<Row> = sqlx::query_as(concat!(select!(), " order by c.created_at desc"))
        .fetch_all(pool)
        .await?;
    rows.into_iter().map(Row::into_listed).collect()
}

/// The coupons customers can use right now, soonest to end first.
pub async fn running(pool: &PgPool, now: DateTime<Utc>) -> Result<Vec<Listed>, RepoError> {
    let rows: Vec<Row> = sqlx::query_as(concat!(
        select!(),
        " where c.active and c.ends_at > $1 order by c.ends_at, c.code"
    ))
    .bind(now)
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(Row::into_listed).collect()
}

/// The coupon if it is switched on and hasn't ended.
pub async fn usable(
    pool: &PgPool,
    code: &CouponCode,
    now: DateTime<Utc>,
) -> Result<Option<Coupon>, RepoError> {
    let row: Option<Row> = sqlx::query_as(concat!(
        select!(),
        " where c.code = $1 and c.active and c.ends_at > $2"
    ))
    .bind(code.as_str())
    .bind(now)
    .fetch_optional(pool)
    .await?;
    row.map(|r| r.into_listed().map(|l| l.coupon)).transpose()
}

/// Whether this customer has an order with it that wasn't cancelled or left
/// unpaid. Checkout is still guarded by a unique index; this is for the cart.
pub async fn used_by(
    pool: &PgPool,
    code: &CouponCode,
    customer: UserId,
) -> Result<bool, RepoError> {
    Ok(sqlx::query_scalar(
        "select exists (select 1 from orders where coupon_code = $1 and customer_id = $2 \
         and status not in ('cancelled', 'expired'))",
    )
    .bind(code.as_str())
    .bind(customer.0)
    .fetch_one(pool)
    .await?)
}

/// Switches a coupon on or off. `false` if there is no such coupon.
pub async fn set_active(pool: &PgPool, code: &CouponCode, active: bool) -> Result<bool, RepoError> {
    let done = sqlx::query("update coupons set active = $2 where code = $1")
        .bind(code.as_str())
        .bind(active)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() == 1)
}
