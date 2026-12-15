//! Riders: people who deliver orders. Any user can sign up as one.

use domain::UserId;
use serde::Serialize;
use sqlx::PgPool;

use super::RepoError;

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

/// Starts or ends a rider's shift. Nobody goes off duty holding an offer or
/// an order: they must hand it back or finish it first.
pub async fn set_duty(pool: &PgPool, user: UserId, on: bool) -> Result<(), RepoError> {
    let done = sqlx::query(
        "update riders set on_duty = $2 where user_id = $1 and ($2 or not exists \
         (select 1 from deliveries where rider_id = $1 \
          and status in ('offered','assigned','picked_up')))",
    )
    .bind(user.0)
    .bind(on)
    .execute(pool)
    .await?;
    if done.rows_affected() == 1 {
        return Ok(());
    }
    match get(pool, user).await? {
        Some(_) => Err(RepoError::OnDelivery),
        None => Err(RepoError::NotFound),
    }
}
