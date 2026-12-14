//! PostgreSQL: owner of users, shops, shop memberships, stock, orders and the outbox.

pub mod orders;
pub mod shops;
pub mod users;

/// Every Postgres migration, embedded at compile time.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Why a repository call failed.
#[derive(Debug, thiserror::Error)]
pub enum RepoError {
    #[error("email already registered")]
    EmailTaken,
    #[error("user is already a member of this shop")]
    AlreadyMember,
    #[error("not enough stock")]
    OutOfStock,
    #[error("not found")]
    NotFound,
    #[error(transparent)]
    Db(sqlx::Error),
}

impl From<sqlx::Error> for RepoError {
    fn from(err: sqlx::Error) -> Self {
        if let sqlx::Error::Database(db) = &err
            && db.code().as_deref() == Some("23505")
        {
            match db.constraint() {
                Some("users_email_key") => return RepoError::EmailTaken,
                Some("shop_members_pkey") => return RepoError::AlreadyMember,
                _ => {}
            }
        }
        RepoError::Db(err)
    }
}
