//! PostgreSQL: owner of users, shops, shop memberships, stock, orders, delivery
//! zones, riders, deliveries, counter sales, coupons, ratings and the outbox.

pub mod counter;
pub mod coupons;
pub mod deliveries;
pub mod holds;
pub mod inbox;
pub mod orders;
pub mod ratings;
pub mod refunds;
pub mod riders;
pub mod shops;
pub mod social;
pub mod users;
pub mod zones;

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
    #[error("a zone with this name already exists")]
    ZoneExists,
    #[error("zone outline is not a valid polygon")]
    InvalidZone,
    #[error("a rider has accepted this order")]
    RiderAssigned,
    #[error("rider has an offer or a delivery")]
    OnDelivery,
    #[error("too many unpaid orders")]
    TooManyUnpaid,
    #[error("a coupon with this code already exists")]
    CouponTaken,
    #[error("this customer has already used this coupon")]
    CouponUsed,
    #[error("not found")]
    NotFound,
    #[error(transparent)]
    Db(sqlx::Error),
}

impl From<sqlx::Error> for RepoError {
    fn from(err: sqlx::Error) -> Self {
        if let sqlx::Error::Database(db) = &err {
            match db.constraint() {
                Some("users_email_key") => return RepoError::EmailTaken,
                Some("shop_members_pkey") => return RepoError::AlreadyMember,
                Some("delivery_zones_name_key") => return RepoError::ZoneExists,
                Some("delivery_zones_area_check") => return RepoError::InvalidZone,
                Some("coupons_pkey") => return RepoError::CouponTaken,
                Some("orders_one_coupon_per_customer") => return RepoError::CouponUsed,
                _ => {}
            }
        }
        RepoError::Db(err)
    }
}

#[cfg(test)]
mod tests {
    /// Databases remember the exact bytes of every migration they have run, so
    /// a checkout that changes line endings stops the API from starting. See
    /// `.gitattributes`.
    #[test]
    fn migrations_keep_their_line_endings() {
        for m in super::MIGRATOR.iter() {
            let windows = m.sql.as_str().contains("\r\n");
            assert_eq!(windows, m.version == 2, "migration {}", m.version);
        }
    }
}
