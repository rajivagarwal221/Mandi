//! Friends, verified phones and consent (design §7.7). Postgres decides who
//! may see what; the graph in Neo4j only suggests.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use domain::{
    Event, Phone, SOCIAL_ASKED, SOCIAL_BEFRIENDED, SOCIAL_SHARING, SOCIAL_UNFRIENDED, ShopId,
    UserId, ZoneId,
};
use serde::Serialize;
use serde_json::json;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{RepoError, orders::write_outbox};

/// Days before someone may ask again after being declined.
const QUIET_DAYS: i32 = 30;

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Profile {
    pub display_name: Option<String>,
    pub phone: Option<String>,
    pub discoverable: bool,
    pub share_orders: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Friend {
    pub id: Uuid,
    pub name: String,
    pub since: DateTime<Utc>,
}

/// Someone asking to be friends. They chose to ask, so their email is shown:
/// a name alone is easy to fake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Asking {
    pub id: Uuid,
    pub name: String,
    pub email: String,
}

/// Someone who agreed to be found by their phone number.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Findable {
    pub id: Uuid,
    pub name: String,
    pub phone: String,
}

pub async fn profile(pool: &PgPool, user: UserId) -> Result<Profile, RepoError> {
    sqlx::query_as(
        "select display_name, phone, discoverable, share_orders from users where id = $1",
    )
    .bind(user.0)
    .fetch_optional(pool)
    .await?
    .ok_or(RepoError::NotFound)
}

pub async fn set_name(pool: &PgPool, user: UserId, name: &str) -> Result<(), RepoError> {
    sqlx::query("update users set display_name = $2 where id = $1")
        .bind(user.0)
        .bind(name)
        .execute(pool)
        .await?;
    Ok(())
}

async fn consent(
    tx: &mut Transaction<'_, Postgres>,
    user: UserId,
    what: &str,
    given: bool,
) -> Result<(), RepoError> {
    // The same clock as events, so an order can be told to be before or after.
    sqlx::query("insert into consents (user_id, what, given, at) values ($1, $2, $3, $4)")
        .bind(user.0)
        .bind(what)
        .bind(given)
        .bind(chrono::Utc::now())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Lets friends see which shops this person orders from, or stops it.
pub async fn set_sharing(pool: &PgPool, user: UserId, on: bool) -> Result<(), RepoError> {
    let mut tx = pool.begin().await?;
    let done =
        sqlx::query("update users set share_orders = $2 where id = $1 and share_orders <> $2")
            .bind(user.0)
            .bind(on)
            .execute(&mut *tx)
            .await?;
    if done.rows_affected() == 0 {
        return Ok(());
    }
    consent(&mut tx, user, "share_orders", on).await?;
    let payload = json!({ "user_id": user, "on": on });
    write_outbox(&mut tx, &Event::new(SOCIAL_SHARING, user.0, payload)).await?;
    Ok(tx.commit().await?)
}

/// `NotFound` if they have no verified number to be found by.
pub async fn set_discoverable(pool: &PgPool, user: UserId, on: bool) -> Result<(), RepoError> {
    let mut tx = pool.begin().await?;
    let done =
        sqlx::query("update users set discoverable = $2 where id = $1 and phone is not null")
            .bind(user.0)
            .bind(on)
            .execute(&mut *tx)
            .await?;
    if done.rows_affected() == 0 {
        return Err(RepoError::NotFound);
    }
    consent(&mut tx, user, "discoverable", on).await?;
    Ok(tx.commit().await?)
}

/// Saves a number this person has just proved is theirs. If another account
/// had it, that account loses it: numbers get reissued, and the newest proof
/// is the one that counts.
pub async fn set_phone(
    pool: &PgPool,
    user: UserId,
    phone: &Phone,
    discoverable: bool,
) -> Result<(), RepoError> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "update users set phone = null, phone_verified_at = null, discoverable = false \
         where phone = $1 and id <> $2",
    )
    .bind(phone.as_str())
    .bind(user.0)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "update users set phone = $2, phone_verified_at = now(), discoverable = $3 where id = $1",
    )
    .bind(user.0)
    .bind(phone.as_str())
    .bind(discoverable)
    .execute(&mut *tx)
    .await?;
    consent(&mut tx, user, "discoverable", discoverable).await?;
    Ok(tx.commit().await?)
}

pub async fn remove_phone(pool: &PgPool, user: UserId) -> Result<(), RepoError> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query(
        "update users set phone = null, phone_verified_at = null, discoverable = false \
         where id = $1 and phone is not null",
    )
    .bind(user.0)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 1 {
        consent(&mut tx, user, "discoverable", false).await?;
    }
    Ok(tx.commit().await?)
}

/// Everyone `user` could be matched with: people who agreed to be found, and
/// aren't already their friend.
pub async fn findable(pool: &PgPool, user: UserId) -> Result<Vec<Findable>, RepoError> {
    Ok(sqlx::query_as(
        "select id, display_name as name, phone from users u \
         where discoverable and phone is not null and display_name is not null and id <> $1 \
         and not exists (select 1 from friendships f \
           where (f.user_a, f.user_b) in ((u.id, $1), ($1, u.id)))",
    )
    .bind(user.0)
    .fetch_all(pool)
    .await?)
}

/// Locks both people, in a fixed order, so that two changes to the same pair
/// happen one after the other.
async fn lock_pair(
    tx: &mut Transaction<'_, Postgres>,
    a: UserId,
    b: UserId,
) -> Result<bool, RepoError> {
    let found: Vec<Uuid> =
        sqlx::query_scalar("select id from users where id = any($1) order by id for no key update")
            .bind(vec![a.0, b.0])
            .fetch_all(&mut **tx)
            .await?;
    Ok(found.len() == 2)
}

async fn befriend(
    tx: &mut Transaction<'_, Postgres>,
    a: UserId,
    b: UserId,
) -> Result<(), RepoError> {
    let (first, second) = (a.0.min(b.0), a.0.max(b.0));
    sqlx::query("delete from friend_requests where (from_user, to_user) in (($1, $2), ($2, $1))")
        .bind(first)
        .bind(second)
        .execute(&mut **tx)
        .await?;
    sqlx::query("insert into friendships (user_a, user_b) values ($1, $2)")
        .bind(first)
        .bind(second)
        .execute(&mut **tx)
        .await?;
    let payload = json!({ "user_a": first, "user_b": second });
    write_outbox(tx, &Event::new(SOCIAL_BEFRIENDED, first, payload)).await
}

async fn are_friends(
    tx: &mut Transaction<'_, Postgres>,
    a: UserId,
    b: UserId,
) -> Result<bool, RepoError> {
    Ok(sqlx::query_scalar(
        "select exists (select 1 from friendships where user_a = $1 and user_b = $2)",
    )
    .bind(a.0.min(b.0))
    .bind(a.0.max(b.0))
    .fetch_one(&mut **tx)
    .await?)
}

/// Asks `to` to be friends. If they have already asked `from`, that's a yes
/// from both. Says nothing about what happened, because the person asking
/// isn't told either.
pub async fn ask(pool: &PgPool, from: UserId, to: UserId) -> Result<(), RepoError> {
    if from == to {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    if !lock_pair(&mut tx, from, to).await? || are_friends(&mut tx, from, to).await? {
        return Ok(());
    }
    let they_asked: bool = sqlx::query_scalar(
        "select exists (select 1 from friend_requests \
         where from_user = $1 and to_user = $2 and declined_at is null)",
    )
    .bind(to.0)
    .bind(from.0)
    .fetch_one(&mut *tx)
    .await?;
    if they_asked {
        befriend(&mut tx, from, to).await?;
    } else {
        let sent = sqlx::query(
            "insert into friend_requests as r (from_user, to_user) values ($1, $2) \
             on conflict (from_user, to_user) do update \
             set declined_at = null, created_at = now() \
             where r.declined_at < now() - make_interval(days => $3)",
        )
        .bind(from.0)
        .bind(to.0)
        .bind(QUIET_DAYS)
        .execute(&mut *tx)
        .await?;
        // Asking again while it's waiting, or soon after a no, isn't news.
        if sent.rows_affected() == 1 {
            let payload = json!({ "from": from, "to": to });
            write_outbox(&mut tx, &Event::new(SOCIAL_ASKED, to.0, payload)).await?;
        }
    }
    Ok(tx.commit().await?)
}

/// `false` if `from` isn't asking (any more).
pub async fn accept(pool: &PgPool, me: UserId, from: UserId) -> Result<bool, RepoError> {
    let mut tx = pool.begin().await?;
    if !lock_pair(&mut tx, me, from).await? {
        return Ok(false);
    }
    let asking: bool = sqlx::query_scalar(
        "select exists (select 1 from friend_requests \
         where from_user = $1 and to_user = $2 and declined_at is null)",
    )
    .bind(from.0)
    .bind(me.0)
    .fetch_one(&mut *tx)
    .await?;
    if asking {
        befriend(&mut tx, me, from).await?;
        tx.commit().await?;
    }
    Ok(asking)
}

pub async fn decline(pool: &PgPool, me: UserId, from: UserId) -> Result<bool, RepoError> {
    let done = sqlx::query(
        "update friend_requests set declined_at = now() \
         where from_user = $1 and to_user = $2 and declined_at is null",
    )
    .bind(from.0)
    .bind(me.0)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn unfriend(pool: &PgPool, me: UserId, other: UserId) -> Result<bool, RepoError> {
    let (first, second) = (me.0.min(other.0), me.0.max(other.0));
    let mut tx = pool.begin().await?;
    let done = sqlx::query("delete from friendships where user_a = $1 and user_b = $2")
        .bind(first)
        .bind(second)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    let payload = json!({ "user_a": first, "user_b": second });
    write_outbox(&mut tx, &Event::new(SOCIAL_UNFRIENDED, first, payload)).await?;
    tx.commit().await?;
    Ok(true)
}

pub async fn friends(pool: &PgPool, me: UserId) -> Result<Vec<Friend>, RepoError> {
    Ok(sqlx::query_as(
        "select u.id, coalesce(u.display_name, 'Someone') as name, f.since from friendships f \
         join users u on u.id = case when f.user_a = $1 then f.user_b else f.user_a end \
         where $1 in (f.user_a, f.user_b) order by name, u.id",
    )
    .bind(me.0)
    .fetch_all(pool)
    .await?)
}

/// Requests waiting for an answer, oldest first.
pub async fn asking(pool: &PgPool, me: UserId) -> Result<Vec<Asking>, RepoError> {
    Ok(sqlx::query_as(
        "select u.id, coalesce(u.display_name, 'Someone') as name, u.email \
         from friend_requests r join users u on u.id = r.from_user \
         where r.to_user = $1 and r.declined_at is null order by r.created_at limit 100",
    )
    .bind(me.0)
    .fetch_all(pool)
    .await?)
}

/// Of these people, the ones sharing their orders right now.
pub async fn still_sharing(pool: &PgPool, people: &[UserId]) -> Result<Vec<UserId>, RepoError> {
    let ids: Vec<Uuid> = people.iter().map(|p| p.0).collect();
    let rows: Vec<Uuid> =
        sqlx::query_scalar("select id from users where id = any($1) and share_orders")
            .bind(ids)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().map(UserId).collect())
}

/// The zone of this person's latest order.
pub async fn last_zone(pool: &PgPool, user: UserId) -> Result<Option<ZoneId>, RepoError> {
    let zone: Option<Uuid> = sqlx::query_scalar(
        "select zone_id from orders where customer_id = $1 and zone_id is not null \
         order by created_at desc limit 1",
    )
    .bind(user.0)
    .fetch_optional(pool)
    .await?;
    Ok(zone.map(ZoneId))
}

/// Names of these shops, leaving out any that don't deliver in `zone`.
pub async fn shop_names(
    pool: &PgPool,
    shops: &[ShopId],
    zone: Option<ZoneId>,
) -> Result<HashMap<ShopId, String>, RepoError> {
    let ids: Vec<Uuid> = shops.iter().map(|s| s.0).collect();
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "select s.id, s.name from shops s where s.id = any($1) and s.location is not null \
         and ($2::uuid is null or exists (select 1 from delivery_zones z \
           where z.id = $2 and st_contains(z.area, s.location)))",
    )
    .bind(ids)
    .bind(zone.map(|z| z.0))
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(id, n)| (ShopId(id), n)).collect())
}
