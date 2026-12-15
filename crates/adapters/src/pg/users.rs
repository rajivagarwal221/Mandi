use domain::{Email, UserId};
use sqlx::PgPool;
use uuid::Uuid;

use super::RepoError;

/// A stored user, including the password hash. Never send this to a client.
#[derive(Debug, Clone)]
pub struct UserRecord {
    pub id: UserId,
    pub email: String,
    pub password_hash: String,
}

#[derive(sqlx::FromRow)]
struct UserRow {
    id: Uuid,
    email: String,
    password_hash: String,
}

impl From<UserRow> for UserRecord {
    fn from(row: UserRow) -> Self {
        UserRecord {
            id: UserId(row.id),
            email: row.email,
            password_hash: row.password_hash,
        }
    }
}

pub async fn create(
    pool: &PgPool,
    email: &Email,
    password_hash: &str,
) -> Result<UserId, RepoError> {
    let id = UserId::new();
    sqlx::query("insert into users (id, email, password_hash) values ($1, $2, $3)")
        .bind(id.0)
        .bind(email.as_str())
        .bind(password_hash)
        .execute(pool)
        .await?;
    Ok(id)
}

pub async fn find_by_email(pool: &PgPool, email: &Email) -> Result<Option<UserRecord>, RepoError> {
    let row =
        sqlx::query_as::<_, UserRow>("select id, email, password_hash from users where email = $1")
            .bind(email.as_str())
            .fetch_optional(pool)
            .await?;
    Ok(row.map(Into::into))
}

/// Makes this user a platform admin. `false` if no account uses the email.
pub async fn make_admin(pool: &PgPool, email: &Email) -> Result<bool, RepoError> {
    let done = sqlx::query("update users set is_admin = true where email = $1")
        .bind(email.as_str())
        .execute(pool)
        .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn is_admin(pool: &PgPool, id: UserId) -> Result<bool, RepoError> {
    let admin: Option<bool> = sqlx::query_scalar("select is_admin from users where id = $1")
        .bind(id.0)
        .fetch_optional(pool)
        .await?;
    Ok(admin.unwrap_or(false))
}

pub async fn find_by_id(pool: &PgPool, id: UserId) -> Result<Option<UserRecord>, RepoError> {
    let row =
        sqlx::query_as::<_, UserRow>("select id, email, password_hash from users where id = $1")
            .bind(id.0)
            .fetch_optional(pool)
            .await?;
    Ok(row.map(Into::into))
}
