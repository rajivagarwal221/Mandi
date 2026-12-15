//! Refunds still to send. Writing the debt down first, in the same
//! transaction as the cancellation, means a crash or a Razorpay outage delays
//! a refund but never loses it.

use domain::OrderId;
use sqlx::PgPool;

use super::RepoError;

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Refund {
    pub payment_id: String,
    pub amount_paise: i64,
}

/// Notes that this payment must go back. `false` if it was already noted.
pub async fn queue(
    pool: &PgPool,
    order: OrderId,
    payment_id: &str,
    amount_paise: i64,
) -> Result<bool, RepoError> {
    let done = sqlx::query(
        "insert into refunds (payment_id, order_id, amount_paise) values ($1, $2, $3) \
         on conflict (payment_id) do nothing",
    )
    .bind(payment_id)
    .bind(order.0)
    .bind(amount_paise)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Takes refunds that are due, and sets when to try each again in case this
/// attempt dies: 1, 2, 4… up to 60 minutes. Two callers never get the same one.
pub async fn take_due(pool: &PgPool) -> Result<Vec<Refund>, RepoError> {
    Ok(sqlx::query_as(
        "update refunds set attempts = attempts + 1, \
         next_try = now() + make_interval(mins => least(60, 1 << least(attempts, 6))) \
         where payment_id in (select payment_id from refunds \
           where refunded_at is null and next_try <= now() \
           order by next_try limit 20 for update skip locked) \
         returning payment_id, amount_paise",
    )
    .fetch_all(pool)
    .await?)
}

pub async fn mark_done(pool: &PgPool, payment_id: &str) -> Result<(), RepoError> {
    sqlx::query("update refunds set refunded_at = now() where payment_id = $1")
        .bind(payment_id)
        .execute(pool)
        .await?;
    Ok(())
}
