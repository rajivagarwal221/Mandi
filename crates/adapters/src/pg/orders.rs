//! Stock, orders and the outbox. Postgres owns all three (design §6).

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use domain::{
    CouponCode, DropOff, Event, ORDER_APPROVED, ORDER_CANCELLED, ORDER_DELIVERED, ORDER_EXPIRED,
    ORDER_OUT_FOR_DELIVERY, ORDER_PAID, ORDER_PLACED, OrderId, OrderStatus, ProductId,
    SOCIAL_ORDERED, ShopId, UserId, ZoneId,
};
use serde::Serialize;
use serde_json::json;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{RepoError, deliveries::point, holds};

pub struct NewLine {
    pub product: ProductId,
    pub title: String,
    pub price_paise: i64,
    pub qty: u32,
}

/// Unpaid orders one customer may have at once. Each holds stock for half an
/// hour, so without a limit one person could empty a shop for nothing.
const MAX_UNPAID: i64 = 3;

/// Where an order goes, and the zone its shop and drop-off share.
pub struct Destination {
    pub drop_off: DropOff,
    pub zone: ZoneId,
}

pub struct NewOrder {
    pub id: OrderId,
    pub shop: ShopId,
    pub customer: UserId,
    pub lines: Vec<NewLine>,
    /// `None` means no rider is ever sent.
    pub destination: Option<Destination>,
    /// Why an admin must look at it before it can be paid for, if they must.
    pub hold: Option<String>,
    /// Hashes linking this customer to others in the fraud graph.
    pub traits: Vec<String>,
    /// A coupon and the paise it takes off, which Mandi pays.
    pub coupon: Option<(CouponCode, i64)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OrderLine {
    pub product_id: ProductId,
    pub title: String,
    pub price_paise: i64,
    pub qty: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Order {
    pub id: OrderId,
    pub shop_id: ShopId,
    pub customer_id: UserId,
    pub status: OrderStatus,
    pub subtotal_paise: i64,
    pub delivery_paise: i64,
    /// Off the total, paid by Mandi; 0 without a coupon.
    pub discount_paise: i64,
    pub coupon_code: Option<String>,
    pub total_paise: i64,
    pub payment_link_id: Option<String>,
    /// Razorpay's hosted page, while the order awaits payment.
    pub payment_url: Option<String>,
    pub payment_id: Option<String>,
    /// `None` on orders placed before Phase 3.
    pub drop_off: Option<DropOff>,
    /// The zone it is delivered in; `None` on those same old orders.
    pub zone_id: Option<ZoneId>,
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
    discount_paise: i64,
    coupon_code: Option<String>,
    total_paise: i64,
    payment_link_id: Option<String>,
    payment_url: Option<String>,
    payment_id: Option<String>,
    drop_address: Option<String>,
    drop_lat: Option<f64>,
    drop_lon: Option<f64>,
    zone_id: Option<Uuid>,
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
        "id, shop_id, customer_id, status, subtotal_paise, delivery_paise, discount_paise, \
         coupon_code, total_paise, payment_link_id, payment_url, payment_id, drop_address, st_y(drop_point) as drop_lat, \
         st_x(drop_point) as drop_lon, zone_id, created_at"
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
            let drop_off = match (r.drop_address, r.drop_lat, r.drop_lon) {
                (Some(address), Some(lat), Some(lon)) => Some(DropOff {
                    address,
                    at: point(lat, lon)?,
                }),
                _ => None,
            };
            Ok(Order {
                id: OrderId(r.id),
                shop_id: ShopId(r.shop_id),
                customer_id: UserId(r.customer_id),
                status: OrderStatus::parse(&r.status).ok_or_else(|| bad_status(&r.status))?,
                subtotal_paise: r.subtotal_paise,
                delivery_paise: r.delivery_paise,
                discount_paise: r.discount_paise,
                coupon_code: r.coupon_code,
                total_paise: r.total_paise,
                payment_link_id: r.payment_link_id,
                payment_url: r.payment_url,
                payment_id: r.payment_id,
                drop_off,
                zone_id: r.zone_id.map(ZoneId),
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

/// Queues an event for the relay, in the same transaction as its change.
pub(super) async fn write_outbox<T: Serialize>(
    tx: &mut Transaction<'_, Postgres>,
    event: &Event<T>,
) -> Result<(), RepoError> {
    let payload =
        serde_json::to_value(event).map_err(|e| RepoError::Db(sqlx::Error::Encode(Box::new(e))))?;
    sqlx::query("insert into outbox (id, subject, payload) values ($1, $2, $3)")
        .bind(event.id)
        .bind(&event.kind)
        .bind(payload)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Sets a product's stock (creates the row the first time). Someone has just
/// looked at the shelf, so counter sales from before now no longer lower it.
pub async fn set_stock(
    pool: &PgPool,
    shop: ShopId,
    product: ProductId,
    qty: i32,
) -> Result<(), RepoError> {
    sqlx::query(
        "insert into inventory (product_id, shop_id, qty, counted_at) values ($1, $2, $3, $4) \
         on conflict (product_id) do update set qty = excluded.qty, \
         counted_at = excluded.counted_at \
         where inventory.shop_id = excluded.shop_id",
    )
    .bind(product.0)
    .bind(shop.0)
    .bind(qty)
    .bind(Utc::now())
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
    let promo = new.coupon.as_ref().map_or(0, |(_, off)| *off);
    let split = domain::split_with_promo(subtotal, promo);
    let drop = new.destination.as_ref().map(|d| &d.drop_off);
    let status = match new.hold {
        Some(_) => OrderStatus::Held,
        None => OrderStatus::AwaitingPayment,
    };
    let code = format!("{:04}", Uuid::new_v4().as_u128() % 10_000);
    let mut tx = pool.begin().await?;
    // Locks the customer, so checkouts sent at the same moment are counted too.
    sqlx::query("select 1 from users where id = $1 for no key update")
        .bind(new.customer.0)
        .execute(&mut *tx)
        .await?;
    let unpaid: i64 = sqlx::query_scalar(
        "select count(*) from orders where customer_id = $1 and status in ('held', 'awaiting_payment')",
    )
    .bind(new.customer.0)
    .fetch_one(&mut *tx)
    .await?;
    if unpaid >= MAX_UNPAID {
        return Err(RepoError::TooManyUnpaid);
    }
    // The order everything locks stock rows in, so two checkouts can't deadlock.
    let mut lines: Vec<_> = new.lines.iter().collect();
    lines.sort_by_key(|l| l.product);
    for l in lines {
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
         total_paise, drop_address, drop_point, zone_id, delivery_code, coupon_code, discount_paise) \
         values ($1, $2, $3, $12, $4, $5, $6, $7, st_point($8, $9, 4326), $10, $11, $13, $14) \
         returning ",
        order_cols!()
    ))
    .bind(new.id.0)
    .bind(new.shop.0)
    .bind(new.customer.0)
    .bind(subtotal)
    .bind(split.rider)
    .bind(split.total)
    .bind(drop.map(|d| &d.address))
    .bind(drop.map(|d| d.at.lon()))
    .bind(drop.map(|d| d.at.lat()))
    .bind(new.destination.as_ref().map(|d| d.zone.0))
    .bind(code)
    .bind(status.as_str())
    .bind(new.coupon.as_ref().map(|(c, _)| c.as_str()))
    .bind(promo)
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
    if let Some(reason) = &new.hold {
        sqlx::query("insert into order_holds (order_id, reason) values ($1, $2)")
            .bind(new.id.0)
            .bind(reason)
            .execute(&mut *tx)
            .await?;
    }
    if !new.traits.is_empty() {
        write_outbox(&mut tx, &holds::linked(new.customer, &new.traits)).await?;
    }
    let order = load(&mut *tx, vec![row]).await?.remove(0);
    write_outbox(&mut tx, &Event::new(ORDER_PLACED, order.id.0, &order)).await?;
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
        OrderStatus::Held => ORDER_PLACED,
        OrderStatus::AwaitingPayment => ORDER_APPROVED,
        OrderStatus::Paid => ORDER_PAID,
        OrderStatus::OutForDelivery => ORDER_OUT_FOR_DELIVERY,
        OrderStatus::Delivered => ORDER_DELIVERED,
        OrderStatus::Cancelled => ORDER_CANCELLED,
        OrderStatus::Expired => ORDER_EXPIRED,
    }
}

/// A status change that isn't saved yet. The order stays locked until
/// `commit`, so nothing can race whatever the caller does in between (posting
/// or voiding its money). Dropping this undoes the change.
pub struct Pending {
    tx: Transaction<'static, Postgres>,
    order: Order,
}

impl Pending {
    pub fn order(&self) -> &Order {
        &self.order
    }

    pub(super) fn conn(&mut self) -> &mut PgConnection {
        &mut self.tx
    }

    pub async fn commit(self) -> Result<Order, RepoError> {
        self.tx.commit().await?;
        Ok(self.order)
    }
}

/// Moves the order to `to` only if it is currently in one of `from`, and
/// writes the matching outbox event. `None` means the order wasn't in a
/// `from` state (or doesn't exist): nothing changed.
pub async fn transition(
    pool: &PgPool,
    id: OrderId,
    from: &[OrderStatus],
    to: OrderStatus,
    payment_id: Option<&str>,
) -> Result<Option<Order>, RepoError> {
    match begin(pool, id, from, to, payment_id).await? {
        Some(pending) => pending.commit().await.map(Some),
        None => Ok(None),
    }
}

/// Like `transition`, but leaves the last step, `commit`, to the caller.
pub async fn start_transition(
    pool: &PgPool,
    id: OrderId,
    from: &[OrderStatus],
    to: OrderStatus,
) -> Result<Option<Pending>, RepoError> {
    begin(pool, id, from, to, None).await
}

/// A paid order with a drop-off starts looking for a rider. A cancelled or
/// expired one gives its stock back and frees its rider; if it was paid for, the
/// refund is noted too.
async fn begin(
    pool: &PgPool,
    id: OrderId,
    from: &[OrderStatus],
    to: OrderStatus,
    payment_id: Option<&str>,
) -> Result<Option<Pending>, RepoError> {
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
    if to == OrderStatus::Paid && row.drop_address.is_some() {
        sqlx::query("insert into deliveries (order_id) values ($1)")
            .bind(id.0)
            .execute(&mut *tx)
            .await?;
    }
    if to == OrderStatus::Cancelled && row.payment_id.is_some() {
        sqlx::query(
            "insert into refunds (payment_id, order_id, amount_paise) \
             select payment_id, id, total_paise from orders where id = $1 \
             on conflict (payment_id) do nothing",
        )
        .bind(id.0)
        .execute(&mut *tx)
        .await?;
    }
    if matches!(to, OrderStatus::Cancelled | OrderStatus::Expired) {
        sqlx::query("update deliveries set status = 'cancelled' where order_id = $1")
            .bind(id.0)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "update inventory i set qty = i.qty + l.qty from order_lines l \
             where l.order_id = $1 and i.product_id = l.product_id",
        )
        .bind(id.0)
        .execute(&mut *tx)
        .await?;
    }
    let order = load(&mut *tx, vec![row]).await?.remove(0);
    write_outbox(&mut tx, &Event::new(event_kind(to), id.0, &order)).await?;
    if to == OrderStatus::Delivered {
        // Friends only ever hear about orders delivered while sharing is on.
        let sharing: bool =
            sqlx::query_scalar("select share_orders from users where id = $1 for share")
                .bind(order.customer_id.0)
                .fetch_one(&mut *tx)
                .await?;
        if sharing {
            let payload = json!({ "user_id": order.customer_id, "shop_id": order.shop_id });
            let about = order.customer_id.0;
            write_outbox(&mut tx, &Event::new(SOCIAL_ORDERED, about, payload)).await?;
        }
    }
    Ok(Some(Pending { tx, order }))
}

/// The code the customer gives whoever hands them the order. Kept out of
/// `Order`, which shops and events see. `None` on orders older than the codes.
pub async fn delivery_code(pool: &PgPool, id: OrderId) -> Result<Option<String>, RepoError> {
    let code: Option<Option<String>> =
        sqlx::query_scalar("select delivery_code from orders where id = $1")
            .bind(id.0)
            .fetch_optional(pool)
            .await?;
    Ok(code.flatten())
}

/// Orders with a payment page but no payment we know of, to ask Razorpay
/// about: waiting ones every minute, and ones that ended every 10 minutes for
/// a day, in case the customer paid at the last moment. Notes the time, so the
/// same order isn't asked about again straight away.
pub async fn take_unconfirmed(pool: &PgPool) -> Result<Vec<(OrderId, String)>, RepoError> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "update orders set link_checked_at = now() where id in (select id from orders o \
           where payment_link_id is not null and payment_id is null \
           and payable_since between now() - interval '1 day' and now() - interval '1 minute' \
           and (link_checked_at is null or link_checked_at < now() - case \
             when status = 'awaiting_payment' then interval '50 seconds' \
             else interval '10 minutes' end) \
           and not exists (select 1 from refunds r where r.order_id = o.id) \
           order by link_checked_at nulls first limit 50 for update skip locked) \
         returning id, payment_link_id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(id, l)| (OrderId(id), l)).collect())
}

/// Expires orders unpaid for `minutes`, and held ones nobody decided on within
/// a day, and gives their stock back.
pub async fn expire_older_than(pool: &PgPool, minutes: i32) -> Result<Vec<Order>, RepoError> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "select id, status from orders where (status = 'awaiting_payment' \
         and payable_since < now() - make_interval(mins => $1)) \
         or (status = 'held' and payable_since < now() - interval '1 day') order by id",
    )
    .bind(minutes)
    .fetch_all(pool)
    .await?;
    let mut expired = Vec::new();
    for (id, status) in rows {
        let from = OrderStatus::parse(&status).ok_or_else(|| bad_status(&status))?;
        // Only if it is still as we saw it: it may have just been approved.
        let to = OrderStatus::Expired;
        if let Some(o) = transition(pool, OrderId(id), &[from], to, None).await? {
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
