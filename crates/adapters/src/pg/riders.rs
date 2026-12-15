//! Riders: people who deliver orders. Any user can sign up as one.

use domain::{Event, RIDER_OFF_DUTY, RIDER_ON_DUTY, UserId};
use serde::Serialize;
use serde_json::json;
use sqlx::PgPool;

use super::{RepoError, orders::write_outbox};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rider {
    pub name: String,
    pub on_duty: bool,
}

/// Makes the user a rider, or renames them if they already are one.
pub async fn register(pool: &PgPool, user: UserId, name: &str) -> Result<(), RepoError> {
    sqlx::query(
        "insert into riders (user_id, name) values ($1, $2) \
         on conflict (user_id) do update set name = excluded.name",
    )
    .bind(user.0)
    .bind(name)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn get(pool: &PgPool, user: UserId) -> Result<Option<Rider>, RepoError> {
    let row: Option<(String, bool)> =
        sqlx::query_as("select name, on_duty from riders where user_id = $1")
            .bind(user.0)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|(name, on_duty)| Rider { name, on_duty }))
}

/// Starts or ends a rider's shift, and says so in an event if that changed
/// anything. Nobody goes off duty holding an offer or an order: they must
/// hand it back or finish it first.
pub async fn set_duty(pool: &PgPool, user: UserId, on: bool) -> Result<(), RepoError> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query(
        "update riders set on_duty = $2 where user_id = $1 and on_duty <> $2 \
         and ($2 or not exists (select 1 from deliveries where rider_id = $1 \
          and status in ('offered','assigned','picked_up')))",
    )
    .bind(user.0)
    .bind(on)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 1 {
        let kind = if on { RIDER_ON_DUTY } else { RIDER_OFF_DUTY };
        let payload = json!({ "rider_id": user });
        write_outbox(&mut tx, &Event::new(kind, user.0, payload)).await?;
        return Ok(tx.commit().await?);
    }
    match get(pool, user).await? {
        Some(r) if r.on_duty == on => Ok(()),
        Some(_) => Err(RepoError::OnDelivery),
        None => Err(RepoError::NotFound),
    }
}
