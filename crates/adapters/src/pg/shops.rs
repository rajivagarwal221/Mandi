use domain::{LatLon, Role, ShopId, ShopName, UserId};
use sqlx::PgPool;
use uuid::Uuid;

use super::{RepoError, deliveries::point};

/// A shop as seen by one of its members.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopSummary {
    pub id: ShopId,
    pub name: String,
    pub role: Role,
}

/// One member of a shop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberSummary {
    pub user_id: UserId,
    pub email: String,
    pub role: Role,
}

/// Turns a `role` column value into a `Role`. The column has a check
/// constraint, so an unknown value means the schema and code disagree.
fn role(s: &str) -> Result<Role, RepoError> {
    Role::from_db(s)
        .ok_or_else(|| RepoError::Db(sqlx::Error::Decode(format!("unknown role {s:?}").into())))
}

/// Creates the shop and makes `owner` its owner, in one transaction.
pub async fn create_with_owner(
    pool: &PgPool,
    owner: UserId,
    name: &ShopName,
) -> Result<ShopId, RepoError> {
    let id = ShopId::new();
    let mut tx = pool.begin().await?;
    sqlx::query("insert into shops (id, name, created_by) values ($1, $2, $3)")
        .bind(id.0)
        .bind(name.as_str())
        .bind(owner.0)
        .execute(&mut *tx)
        .await?;
    sqlx::query("insert into shop_members (shop_id, user_id, role) values ($1, $2, 'owner')")
        .bind(id.0)
        .bind(owner.0)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn list_for_user(pool: &PgPool, user: UserId) -> Result<Vec<ShopSummary>, RepoError> {
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "select s.id, s.name, m.role
           from shops s join shop_members m on m.shop_id = s.id
          where m.user_id = $1
          order by s.created_at, s.id",
    )
    .bind(user.0)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|(id, name, r)| {
            Ok(ShopSummary {
                id: ShopId(id),
                name,
                role: role(&r)?,
            })
        })
        .collect()
}

/// The user's role in the shop, or `None` when they are not a member
/// (or the shop doesn't exist).
pub async fn role_of(pool: &PgPool, shop: ShopId, user: UserId) -> Result<Option<Role>, RepoError> {
    let row: Option<(String,)> =
        sqlx::query_as("select role from shop_members where shop_id = $1 and user_id = $2")
            .bind(shop.0)
            .bind(user.0)
            .fetch_optional(pool)
            .await?;
    row.map(|(r,)| role(&r)).transpose()
}

pub async fn get(pool: &PgPool, shop: ShopId) -> Result<Option<(ShopId, String)>, RepoError> {
    let row: Option<(Uuid, String)> = sqlx::query_as("select id, name from shops where id = $1")
        .bind(shop.0)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(id, name)| (ShopId(id), name)))
}

/// Where riders collect this shop's orders, if it has been set.
pub async fn location(pool: &PgPool, shop: ShopId) -> Result<Option<LatLon>, RepoError> {
    let row: Option<(f64, f64)> = sqlx::query_as(
        "select st_y(location), st_x(location) from shops where id = $1 and location is not null",
    )
    .bind(shop.0)
    .fetch_optional(pool)
    .await?;
    row.map(|(lat, lon)| point(lat, lon)).transpose()
}

pub async fn set_location(pool: &PgPool, shop: ShopId, at: LatLon) -> Result<(), RepoError> {
    sqlx::query("update shops set location = st_point($2, $3, 4326) where id = $1")
        .bind(shop.0)
        .bind(at.lon())
        .bind(at.lat())
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn rename(pool: &PgPool, shop: ShopId, name: &ShopName) -> Result<(), RepoError> {
    let done = sqlx::query("update shops set name = $2 where id = $1")
        .bind(shop.0)
        .bind(name.as_str())
        .execute(pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(RepoError::NotFound);
    }
    Ok(())
}

pub async fn add_member(
    pool: &PgPool,
    shop: ShopId,
    user: UserId,
    role: Role,
) -> Result<(), RepoError> {
    sqlx::query("insert into shop_members (shop_id, user_id, role) values ($1, $2, $3)")
        .bind(shop.0)
        .bind(user.0)
        .bind(role.as_str())
        .execute(pool)
        .await?;
    Ok(())
}

/// Members of a shop: the owner first, then everyone else by email.
pub async fn list_members(pool: &PgPool, shop: ShopId) -> Result<Vec<MemberSummary>, RepoError> {
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "select u.id, u.email, m.role
           from shop_members m join users u on u.id = m.user_id
          where m.shop_id = $1
          order by (m.role = 'owner') desc, u.email",
    )
    .bind(shop.0)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|(id, email, r)| {
            Ok(MemberSummary {
                user_id: UserId(id),
                email,
                role: role(&r)?,
            })
        })
        .collect()
}
