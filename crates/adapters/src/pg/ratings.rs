//! Shop ratings: stars from customers whose orders were delivered.

use domain::{OrderId, ShopId, UserId};
use serde::Serialize;
use sqlx::PgPool;

use super::RepoError;

/// What a shop's page shows: the average, and how many it is the average of.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Summary {
    /// Rounded to one decimal place; 0 when nobody has rated yet.
    pub average: f64,
    pub count: i64,
}

/// Records, or changes, the customer's stars for one of their orders.
/// `false` when the order isn't theirs or hasn't been delivered: only people
/// who received an order can rate the shop.
pub async fn rate(
    pool: &PgPool,
    order: OrderId,
    customer: UserId,
    stars: i16,
) -> Result<bool, RepoError> {
    let done = sqlx::query(
        "insert into shop_ratings (order_id, shop_id, customer_id, stars) \
         select id, shop_id, customer_id, $3 from orders \
         where id = $1 and customer_id = $2 and status = 'delivered' \
         on conflict (order_id) do update set stars = excluded.stars, rated_at = now()",
    )
    .bind(order.0)
    .bind(customer.0)
    .bind(stars)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// The customer's stars for an order, if they gave any.
pub async fn for_order(
    pool: &PgPool,
    order: OrderId,
    customer: UserId,
) -> Result<Option<i16>, RepoError> {
    Ok(sqlx::query_scalar(
        "select stars from shop_ratings where order_id = $1 and customer_id = $2",
    )
    .bind(order.0)
    .bind(customer.0)
    .fetch_optional(pool)
    .await?)
}

pub async fn summary(pool: &PgPool, shop: ShopId) -> Result<Summary, RepoError> {
    let (average, count): (Option<f64>, i64) = sqlx::query_as(
        "select round(avg(stars)::numeric, 1)::float8, count(*) from shop_ratings \
         where shop_id = $1",
    )
    .bind(shop.0)
    .fetch_one(pool)
    .await?;
    Ok(Summary {
        average: average.unwrap_or(0.0),
        count,
    })
}
