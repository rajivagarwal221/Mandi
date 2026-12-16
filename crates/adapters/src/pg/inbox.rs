//! What the inbox and the friends' timeline need from Postgres: who to tell,
//! how far someone has read, and the names to show.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use domain::{ShopId, UserId};
use sqlx::PgPool;
use uuid::Uuid;

use super::RepoError;

/// Everyone who worked at this shop at that moment. The minute allows for
/// Postgres and the API keeping slightly different time.
pub async fn staff_at(
    pool: &PgPool,
    shop: ShopId,
    at: DateTime<Utc>,
) -> Result<Vec<UserId>, RepoError> {
    let rows: Vec<Uuid> = sqlx::query_scalar(
        "select user_id from shop_members where shop_id = $1 \
         and added_at <= $2 + interval '1 minute' order by user_id",
    )
    .bind(shop.0)
    .bind(at)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(UserId).collect())
}

pub async fn seen_at(pool: &PgPool, user: UserId) -> Result<DateTime<Utc>, RepoError> {
    sqlx::query_scalar("select inbox_seen_at from users where id = $1")
        .bind(user.0)
        .fetch_optional(pool)
        .await?
        .ok_or(RepoError::NotFound)
}

/// Marks everything up to `at` as read. Never goes backwards, and never past
/// now, or later notices would count as read before they came.
pub async fn mark_seen(pool: &PgPool, user: UserId, at: DateTime<Utc>) -> Result<(), RepoError> {
    sqlx::query("update users set inbox_seen_at = greatest(inbox_seen_at, $2) where id = $1")
        .bind(user.0)
        .bind(at.min(Utc::now()))
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn people(pool: &PgPool, ids: &[UserId]) -> Result<HashMap<UserId, String>, RepoError> {
    let ids: Vec<Uuid> = ids.iter().map(|i| i.0).collect();
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "select id, display_name from users where id = any($1) and display_name is not null",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(id, n)| (UserId(id), n)).collect())
}

pub async fn shops(pool: &PgPool, ids: &[ShopId]) -> Result<HashMap<ShopId, String>, RepoError> {
    let ids: Vec<Uuid> = ids.iter().map(|i| i.0).collect();
    let rows: Vec<(Uuid, String)> = sqlx::query_as("select id, name from shops where id = any($1)")
        .bind(ids)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(|(id, n)| (ShopId(id), n)).collect())
}

/// This person's friends who are sharing right now: their name, and since
/// when they have been sharing. Orders from an earlier time they shared stay
/// hidden, even if the projector hasn't deleted them yet.
pub async fn sharing_friends(
    pool: &PgPool,
    me: UserId,
) -> Result<HashMap<UserId, (String, DateTime<Utc>)>, RepoError> {
    let rows: Vec<(Uuid, String, DateTime<Utc>)> = sqlx::query_as(
        "select u.id, coalesce(u.display_name, 'Someone'), max(c.at) from friendships f \
         join users u on u.id = case when f.user_a = $1 then f.user_b else f.user_a end \
         join consents c on c.user_id = u.id and c.what = 'share_orders' and c.given \
         where $1 in (f.user_a, f.user_b) and u.share_orders group by u.id",
    )
    .bind(me.0)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, since)| (UserId(id), (name, since)))
        .collect())
}
