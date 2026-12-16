//! Flagged accounts, and orders held for an admin to look at (design §7.6).

use chrono::{DateTime, Utc};
use domain::{CUSTOMER_LINKED, Event, OrderId, OrderStatus, USER_FLAGGED, USER_UNFLAGGED, UserId};
use serde::Serialize;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::{
    RepoError,
    orders::{self, Order, Pending, write_outbox},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Flag {
    pub user_id: Uuid,
    pub email: String,
    pub reason: String,
    pub flagged_at: DateTime<Utc>,
}

/// An order waiting for an admin's decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Held {
    pub order_id: Uuid,
    pub email: String,
    pub shop_name: String,
    pub total_paise: i64,
    pub reason: String,
    pub created_at: DateTime<Utc>,
}

/// Flags an account, or updates why it is flagged.
pub async fn flag(pool: &PgPool, user: UserId, reason: &str, by: UserId) -> Result<(), RepoError> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "insert into user_flags (user_id, reason, flagged_by) values ($1, $2, $3) \
         on conflict (user_id) do update set reason = excluded.reason",
    )
    .bind(user.0)
    .bind(reason)
    .bind(by.0)
    .execute(&mut *tx)
    .await?;
    let payload = json!({ "customer_id": user });
    write_outbox(&mut tx, &Event::new(USER_FLAGGED, user.0, payload)).await?;
    Ok(tx.commit().await?)
}

/// `false` if the account wasn't flagged.
pub async fn unflag(pool: &PgPool, user: UserId) -> Result<bool, RepoError> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query("delete from user_flags where user_id = $1")
        .bind(user.0)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    let payload = json!({ "customer_id": user });
    write_outbox(&mut tx, &Event::new(USER_UNFLAGGED, user.0, payload)).await?;
    tx.commit().await?;
    Ok(true)
}

pub async fn flags(pool: &PgPool) -> Result<Vec<Flag>, RepoError> {
    Ok(sqlx::query_as(
        "select f.user_id, u.email, f.reason, f.flagged_at from user_flags f \
         join users u on u.id = f.user_id order by f.flagged_at desc limit 200",
    )
    .fetch_all(pool)
    .await?)
}

/// Why this account is flagged, if it is.
pub async fn flag_reason(pool: &PgPool, user: UserId) -> Result<Option<String>, RepoError> {
    Ok(
        sqlx::query_scalar("select reason from user_flags where user_id = $1")
            .bind(user.0)
            .fetch_optional(pool)
            .await?,
    )
}

/// Tells the fraud graph, through an event, that an account used these
/// traits (already hashed).
pub async fn link(pool: &PgPool, user: UserId, traits: &[String]) -> Result<(), RepoError> {
    if traits.is_empty() {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    write_outbox(&mut tx, &linked(user, traits)).await?;
    Ok(tx.commit().await?)
}

pub(super) fn linked(user: UserId, traits: &[String]) -> Event<serde_json::Value> {
    let payload = json!({ "customer_id": user, "traits": traits });
    Event::new(CUSTOMER_LINKED, user.0, payload)
}

/// What this customer has ordered in the last 24 hours, in paise, leaving out
/// orders that came to nothing.
pub async fn spent_today(pool: &PgPool, user: UserId) -> Result<i64, RepoError> {
    Ok(sqlx::query_scalar(
        "select coalesce(sum(total_paise), 0)::bigint from orders where customer_id = $1 \
         and created_at > now() - interval '1 day' and status not in ('cancelled', 'expired')",
    )
    .bind(user.0)
    .fetch_one(pool)
    .await?)
}

/// Orders waiting for a decision, longest wait first.
pub async fn waiting(pool: &PgPool) -> Result<Vec<Held>, RepoError> {
    Ok(sqlx::query_as(
        "select o.id as order_id, u.email, s.name as shop_name, o.total_paise, h.reason, \
         h.created_at from orders o join order_holds h on h.order_id = o.id \
         join users u on u.id = o.customer_id join shops s on s.id = o.shop_id \
         where o.status = 'held' order by h.created_at limit 200",
    )
    .fetch_all(pool)
    .await?)
}

/// Records an admin's decision on a held order. The order stays locked until
/// the caller commits, so two admins (or an expiry) can't both decide.
/// `None` if it isn't held any more.
async fn decide(
    pool: &PgPool,
    order: OrderId,
    admin: UserId,
    approved: bool,
) -> Result<Option<Pending>, RepoError> {
    let to = if approved {
        OrderStatus::AwaitingPayment
    } else {
        OrderStatus::Cancelled
    };
    let Some(mut p) = orders::start_transition(pool, order, &[OrderStatus::Held], to).await? else {
        return Ok(None);
    };
    sqlx::query(
        "update order_holds set decided_by = $2, decided_at = now(), approved = $3 \
         where order_id = $1",
    )
    .bind(order.0)
    .bind(admin.0)
    .bind(approved)
    .execute(p.conn())
    .await?;
    sqlx::query("update orders set payable_since = now() where id = $1")
        .bind(order.0)
        .execute(p.conn())
        .await?;
    Ok(Some(p))
}

/// The caller opens the payment page, then calls `finish_approval`. Dropping
/// the guard leaves the order held.
pub async fn start_approval(
    pool: &PgPool,
    order: OrderId,
    admin: UserId,
) -> Result<Option<Pending>, RepoError> {
    decide(pool, order, admin, true).await
}

pub async fn finish_approval(mut p: Pending, link: &str, url: &str) -> Result<Order, RepoError> {
    let id = p.order().id;
    sqlx::query("update orders set payment_link_id = $2, payment_url = $3 where id = $1")
        .bind(id.0)
        .bind(link)
        .bind(url)
        .execute(p.conn())
        .await?;
    p.commit().await
}

/// Turns the order down: it is cancelled and its stock goes back.
pub async fn reject(
    pool: &PgPool,
    order: OrderId,
    admin: UserId,
) -> Result<Option<Order>, RepoError> {
    match decide(pool, order, admin, false).await? {
        Some(p) => p.commit().await.map(Some),
        None => Ok(None),
    }
}
