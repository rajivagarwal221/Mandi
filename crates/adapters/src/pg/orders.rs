//! Stock, orders and the outbox. Postgres owns all three (design §6).

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use domain::{
    Event, ORDER_CANCELLED, ORDER_DELIVERED, ORDER_EXPIRED, ORDER_PAID, ORDER_PLACED, OrderId,
    OrderStatus, ProductId, ShopId, UserId,
};
use serde::Serialize;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::RepoError;

pub struct NewLine {
    pub product: ProductId,
    pub title: String,
    pub price_paise: i64,
    pub qty: u32,
}

pub struct NewOrder {
    pub id: OrderId,
    pub shop: ShopId,
    pub customer: UserId,
    pub lines: Vec<NewLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OrderLine {
    pub product_id: ProductId,
    pub title: String,
    pub price_paise: i64,
    pub qty: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Order {
    pub id: OrderId,
    pub shop_id: ShopId,
    pub customer_id: UserId,
    pub status: OrderStatus,
    pub subtotal_paise: i64,
    pub delivery_paise: i64,
    pub total_paise: i64,
    pub payment_link_id: Option<String>,
    /// Razorpay's hosted page, while the order awaits payment.
    pub payment_url: Option<String>,
    pub payment_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub lines: Vec<OrderLine>,
}

/// One outbox row: `subject` is relative to the bus prefix (`order.placed`).
#[derive(Debug, Clone)]
pub struct OutboxMessage {
    pub id: Uuid,
    pub subject: String,
    pub payload: serde_json::Value,
}

#[derive(sqlx::FromRow)]
struct OrderRow {
    id: Uuid,
    shop_id: Uuid,
    customer_id: Uuid,
    status: String,
    subtotal_paise: i64,
    delivery_paise: i64,
    total_paise: i64,
    payment_link_id: Option<String>,
    payment_url: Option<String>,
    payment_id: Option<String>,
    created_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct LineRow {
    order_id: Uuid,
    product_id: Uuid,
    title: String,
    price_paise: i64,
    qty: i32,
}

/// The `orders` columns every query returns, as a literal so the SQL stays static.
macro_rules! order_cols {
    () => {
        "id, shop_id, customer_id, status, subtotal_paise, delivery_paise, total_paise, \
         payment_link_id, payment_url, payment_id, created_at"
    };
}

fn bad_status(s: &str) -> RepoError {
    RepoError::Db(sqlx::Error::Decode(
        format!("unknown order status {s:?}").into(),
    ))
}

/// Turns order rows plus all their lines into `Order`s, keeping row order.
fn assemble(rows: Vec<OrderRow>, lines: Vec<LineRow>) -> Result<Vec<Order>, RepoError> {
    let mut by_order: HashMap<Uuid, Vec<OrderLine>> = HashMap::new();
    for l in lines {
        by_order.entry(l.order_id).or_default().push(OrderLine {
            product_id: ProductId(l.product_id),
            title: l.title,
            price_paise: l.price_paise,
            qty: l.qty,
        });
    }
    rows.into_iter()
        .map(|r| {
            Ok(Order {
                id: OrderId(r.id),
                shop_id: ShopId(r.shop_id),
                customer_id: UserId(r.customer_id),
                status: OrderStatus::parse(&r.status).ok_or_else(|| bad_status(&r.status))?,
                subtotal_paise: r.subtotal_paise,
                delivery_paise: r.delivery_paise,
                total_paise: r.total_paise,
                payment_link_id: r.payment_link_id,
                payment_url: r.payment_url,
                payment_id: r.payment_id,
                created_at: r.created_at,
                lines: by_order.remove(&r.id).unwrap_or_default(),
            })
        })
        .collect()
}

async fn load<'e, E>(exec: E, rows: Vec<OrderRow>) -> Result<Vec<Order>, RepoError>
where
    E: sqlx::PgExecutor<'e>,
{
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let lines: Vec<LineRow> = sqlx::query_as(
        "select order_id, product_id, title, price_paise, qty from order_lines \
         where order_id = any($1) order by title, product_id",
    )
    .bind(&ids)
    .fetch_all(exec)
    .await?;
    assemble(rows, lines)
}

async fn write_outbox(
    tx: &mut Transaction<'_, Postgres>,
    kind: &str,
    order: &Order,
) -> Result<(), RepoError> {
    let event = Event::new(kind, order.id.0, order);
    let payload = serde_json::to_value(&event)
        .map_err(|e| RepoError::Db(sqlx::Error::Encode(Box::new(e))))?;
    sqlx::query("insert into outbox (id, subject, payload) values ($1, $2, $3)")
        .bind(event.id)
        .bind(kind)
        .bind(payload)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Sets a product's stock (creates the row the first time).
pub async fn set_stock(
    pool: &PgPool,
    shop: ShopId,
    product: ProductId,
    qty: i32,
) -> Result<(), RepoError> {
    sqlx::query(
        "insert into inventory (product_id, shop_id, qty) values ($1, $2, $3) \
         on conflict (product_id) do update set qty = excluded.qty \
         where inventory.shop_id = excluded.shop_id",
    )
    .bind(product.0)
    .bind(shop.0)
    .bind(qty)
    .execute(pool)
    .await?;
    Ok(())
}

/// Stock of each listed product in this shop; products with no row are absent.
pub async fn stock_for(
    pool: &PgPool,
    shop: ShopId,
    products: &[ProductId],
) -> Result<HashMap<Uuid, i32>, RepoError> {
    let ids: Vec<Uuid> = products.iter().map(|p| p.0).collect();
    let rows: Vec<(Uuid, i32)> = sqlx::query_as(
        "select product_id, qty from inventory where shop_id = $1 and product_id = any($2)",
    )
    .bind(shop.0)
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Reserves stock and records the order, its lines and `order.placed`, all in
/// one transaction. Any line short of stock → `OutOfStock`, nothing written.
pub async fn place(pool: &PgPool, new: NewOrder) -> Result<Order, RepoError> {
    let subtotal: i64 = new
        .lines
        .iter()
        .map(|l| l.price_paise * i64::from(l.qty))
        .sum();
    let split = domain::split(subtotal);
    let mut tx = pool.begin().await?;
    for l in &new.lines {
        let done = sqlx::query(
            "update inventory set qty = qty - $3 \
             where product_id = $1 and shop_id = $2 and qty >= $3",
        )
        .bind(l.product.0)
        .bind(new.shop.0)
        .bind(l.qty as i32)
        .execute(&mut *tx)
        .await?;
        if done.rows_affected() == 0 {
            return Err(RepoError::OutOfStock);
        }
    }
    let row: OrderRow = sqlx::query_as(concat!(
        "insert into orders (id, shop_id, customer_id, status, subtotal_paise, delivery_paise, \
         total_paise) values ($1, $2, $3, 'awaiting_payment', $4, $5, $6) returning ",
        order_cols!()
    ))
    .bind(new.id.0)
    .bind(new.shop.0)
    .bind(new.customer.0)
    .bind(subtotal)
    .bind(split.rider)
    .bind(split.total)
    .fetch_one(&mut *tx)
    .await?;
    for l in &new.lines {
        sqlx::query(
            "insert into order_lines (order_id, product_id, title, price_paise, qty) \
             values ($1, $2, $3, $4, $5)",
        )
        .bind(new.id.0)
        .bind(l.product.0)
        .bind(&l.title)
        .bind(l.price_paise)
        .bind(l.qty as i32)
        .execute(&mut *tx)
        .await?;
    }
    let order = load(&mut *tx, vec![row]).await?.remove(0);
    write_outbox(&mut tx, ORDER_PLACED, &order).await?;
    tx.commit().await?;
    Ok(order)
}

pub async fn set_payment_link(
    pool: &PgPool,
    id: OrderId,
    link: &str,
    url: &str,
) -> Result<(), RepoError> {
    sqlx::query(
        "update orders set payment_link_id = $2, payment_url = $3, updated_at = now() \
         where id = $1",
    )
    .bind(id.0)
    .bind(link)
    .bind(url)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn get(pool: &PgPool, id: OrderId) -> Result<Option<Order>, RepoError> {
    let rows: Vec<OrderRow> = sqlx::query_as(concat!(
        "select ",
        order_cols!(),
        " from orders where id = $1"
    ))
    .bind(id.0)
    .fetch_all(pool)
    .await?;
    Ok(load(pool, rows).await?.pop())
}

/// A customer's orders, newest first.
pub async fn list_for_customer(pool: &PgPool, customer: UserId) -> Result<Vec<Order>, RepoError> {
    let rows: Vec<OrderRow> = sqlx::query_as(concat!(
        "select ",
        order_cols!(),
        " from orders where customer_id = $1 order by id desc limit 100"
    ))
    .bind(customer.0)
    .fetch_all(pool)
    .await?;
    load(pool, rows).await
}

/// A shop's orders, newest first.
pub async fn list_for_shop(pool: &PgPool, shop: ShopId) -> Result<Vec<Order>, RepoError> {
    let rows: Vec<OrderRow> = sqlx::query_as(concat!(
        "select ",
        order_cols!(),
        " from orders where shop_id = $1 order by id desc limit 100"
    ))
    .bind(shop.0)
    .fetch_all(pool)
    .await?;
    load(pool, rows).await
}

fn event_kind(to: OrderStatus) -> &'static str {
    match to {
        OrderStatus::AwaitingPayment => ORDER_PLACED,
        OrderStatus::Paid => ORDER_PAID,
        OrderStatus::Delivered => ORDER_DELIVERED,
        OrderStatus::Cancelled => ORDER_CANCELLED,
        OrderStatus::Expired => ORDER_EXPIRED,
    }
}

/// Moves the order to `to` only if it is currently in one of `from`, and
/// writes the matching outbox event. Cancelled or expired orders give their
/// stock back. `None` means the order wasn't in a `from` state (or doesn't
/// exist): nothing changed.
pub async fn transition(
    pool: &PgPool,
    id: OrderId,
    from: &[OrderStatus],
    to: OrderStatus,
    payment_id: Option<&str>,
) -> Result<Option<Order>, RepoError> {
    let from: Vec<&str> = from.iter().map(|s| s.as_str()).collect();
    let mut tx = pool.begin().await?;
    let row: Option<OrderRow> = sqlx::query_as(concat!(
        "update orders set status = $3, payment_id = coalesce($4, payment_id), \
         updated_at = now() where id = $1 and status = any($2) returning ",
        order_cols!()
    ))
    .bind(id.0)
    .bind(&from)
    .bind(to.as_str())
    .bind(payment_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    if matches!(to, OrderStatus::Cancelled | OrderStatus::Expired) {
        sqlx::query(
            "update inventory i set qty = i.qty + l.qty from order_lines l \
             where l.order_id = $1 and i.product_id = l.product_id",
        )
        .bind(id.0)
        .execute(&mut *tx)
        .await?;
    }
    let order = load(&mut *tx, vec![row]).await?.remove(0);
    write_outbox(&mut tx, event_kind(to), &order).await?;
    tx.commit().await?;
    Ok(Some(order))
}

/// A payment that arrived after the order was cancelled or expired. Records
/// it on the order and returns `true` only the first time, so the caller
/// refunds it exactly once however often Razorpay tells us about it.
pub async fn record_late_payment(
    pool: &PgPool,
    id: OrderId,
    payment_id: &str,
) -> Result<bool, RepoError> {
    let done = sqlx::query(
        "update orders set payment_id = $2, updated_at = now() \
         where id = $1 and payment_id is null and status in ('cancelled', 'expired')",
    )
    .bind(id.0)
    .bind(payment_id)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Expires unpaid orders older than `minutes` and gives their stock back.
pub async fn expire_older_than(pool: &PgPool, minutes: i32) -> Result<Vec<Order>, RepoError> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "select id from orders where status = 'awaiting_payment' \
         and created_at < now() - make_interval(mins => $1) order by id",
    )
    .bind(minutes)
    .fetch_all(pool)
    .await?;
    let mut expired = Vec::new();
    for id in ids {
        let to = OrderStatus::Expired;
        if let Some(o) =
            transition(pool, OrderId(id), &[OrderStatus::AwaitingPayment], to, None).await?
        {
            expired.push(o);
        }
    }
    Ok(expired)
}

/// Unsent outbox rows, oldest first.
pub async fn unsent(pool: &PgPool, limit: i64) -> Result<Vec<OutboxMessage>, RepoError> {
    let rows: Vec<(Uuid, String, serde_json::Value)> = sqlx::query_as(
        "select id, subject, payload from outbox where sent_at is null \
         order by created_at, id limit $1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, subject, payload)| OutboxMessage {
            id,
            subject,
            payload,
        })
        .collect())
}

pub async fn mark_sent(pool: &PgPool, ids: &[Uuid]) -> Result<(), RepoError> {
    sqlx::query("update outbox set sent_at = now() where id = any($1)")
        .bind(ids)
        .execute(pool)
        .await?;
    Ok(())
}
