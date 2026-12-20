//! Postgres owns stock, orders and the outbox (design §6, §7.1, §7.2).

use adapters::pg::{
    RepoError,
    orders::{self, NewLine, NewOrder},
    refunds, shops, users,
};
use domain::{Email, OrderId, OrderStatus, ProductId, ShopId, ShopName, UserId};
use sqlx::PgPool;

async fn setup(pool: &PgPool) -> (ShopId, UserId) {
    let owner = users::create(pool, &Email::parse("o@x.com").unwrap(), "h")
        .await
        .unwrap();
    let customer = users::create(pool, &Email::parse("c@x.com").unwrap(), "h")
        .await
        .unwrap();
    let shop = shops::create_with_owner(pool, owner, &ShopName::parse("Sidhi").unwrap())
        .await
        .unwrap();
    (shop, customer)
}

fn order(shop: ShopId, customer: UserId, product: ProductId, qty: u32) -> NewOrder {
    NewOrder {
        id: OrderId::new(),
        shop,
        customer,
        lines: vec![NewLine {
            product,
            title: "Roses".into(),
            price_paise: 45_000,
            qty,
        }],
        destination: None,
        hold: None,
        traits: vec![],
        coupon: None,
    }
}

async fn outbox_kinds(pool: &PgPool) -> Vec<String> {
    orders::unsent(pool, 100)
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.subject)
        .collect()
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn place_reserves_stock_and_writes_outbox(pool: PgPool) {
    let (shop, customer) = setup(&pool).await;
    let p = ProductId::new();
    orders::set_stock(&pool, shop, p, 3).await.unwrap();

    let o = orders::place(&pool, order(shop, customer, p, 2))
        .await
        .unwrap();
    assert_eq!(o.status, OrderStatus::AwaitingPayment);
    assert_eq!(
        (o.subtotal_paise, o.delivery_paise, o.total_paise),
        (90_000, 3_000, 93_000)
    );
    assert_eq!(o.lines.len(), 1);
    assert_eq!(orders::stock_for(&pool, shop, &[p]).await.unwrap()[&p.0], 1);
    assert_eq!(outbox_kinds(&pool).await, ["order.placed"]);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn last_unit_goes_once(pool: PgPool) {
    let (shop, customer) = setup(&pool).await;
    let p = ProductId::new();
    orders::set_stock(&pool, shop, p, 1).await.unwrap();
    orders::place(&pool, order(shop, customer, p, 1))
        .await
        .unwrap();
    let second = orders::place(&pool, order(shop, customer, p, 1)).await;
    assert!(matches!(second, Err(RepoError::OutOfStock)), "{second:?}");
    assert_eq!(orders::stock_for(&pool, shop, &[p]).await.unwrap()[&p.0], 0);
    // An unknown product has no stock at all.
    let none = orders::place(&pool, order(shop, customer, ProductId::new(), 1)).await;
    assert!(matches!(none, Err(RepoError::OutOfStock)));
    assert_eq!(outbox_kinds(&pool).await.len(), 1);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn concurrent_checkouts_for_last_unit(pool: PgPool) {
    let (shop, customer) = setup(&pool).await;
    let p = ProductId::new();
    orders::set_stock(&pool, shop, p, 1).await.unwrap();
    let (a, b) = tokio::join!(
        orders::place(&pool, order(shop, customer, p, 1)),
        orders::place(&pool, order(shop, customer, p, 1)),
    );
    assert_eq!([a.is_ok(), b.is_ok()].iter().filter(|ok| **ok).count(), 1);
    assert_eq!(orders::stock_for(&pool, shop, &[p]).await.unwrap()[&p.0], 0);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn transitions_are_conditional_and_cancel_restocks(pool: PgPool) {
    use OrderStatus::*;
    let (shop, customer) = setup(&pool).await;
    let p = ProductId::new();
    orders::set_stock(&pool, shop, p, 2).await.unwrap();
    let o = orders::place(&pool, order(shop, customer, p, 2))
        .await
        .unwrap();

    // Can't deliver an unpaid order.
    assert!(
        orders::transition(&pool, o.id, &[Paid], Delivered, None)
            .await
            .unwrap()
            .is_none()
    );
    let paid = orders::transition(&pool, o.id, &[AwaitingPayment], Paid, Some("pay_1"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (paid.status, paid.payment_id.as_deref()),
        (Paid, Some("pay_1"))
    );
    // Second confirmation loses the race: no change.
    assert!(
        orders::transition(&pool, o.id, &[AwaitingPayment], Paid, Some("pay_2"))
            .await
            .unwrap()
            .is_none()
    );

    let cancelled = orders::transition(&pool, o.id, &[AwaitingPayment, Paid], Cancelled, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.payment_id.as_deref(), Some("pay_1"));
    assert_eq!(orders::stock_for(&pool, shop, &[p]).await.unwrap()[&p.0], 2);
    assert_eq!(
        outbox_kinds(&pool).await,
        ["order.placed", "order.paid", "order.cancelled"]
    );
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn expiry_takes_only_old_unpaid_orders(pool: PgPool) {
    let (shop, customer) = setup(&pool).await;
    let p = ProductId::new();
    orders::set_stock(&pool, shop, p, 5).await.unwrap();
    let old = orders::place(&pool, order(shop, customer, p, 1))
        .await
        .unwrap();
    let fresh = orders::place(&pool, order(shop, customer, p, 1))
        .await
        .unwrap();
    sqlx::query("update orders set payable_since = now() - interval '31 minutes' where id = $1")
        .bind(old.id.0)
        .execute(&pool)
        .await
        .unwrap();

    let expired = orders::expire_older_than(&pool, 30).await.unwrap();
    assert_eq!(expired.iter().map(|o| o.id).collect::<Vec<_>>(), [old.id]);
    assert_eq!(
        orders::get(&pool, old.id).await.unwrap().unwrap().status,
        OrderStatus::Expired
    );
    assert_eq!(
        orders::get(&pool, fresh.id).await.unwrap().unwrap().status,
        OrderStatus::AwaitingPayment
    );
    assert_eq!(orders::stock_for(&pool, shop, &[p]).await.unwrap()[&p.0], 4);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn outbox_marks_sent_and_lists_newest_orders(pool: PgPool) {
    let (shop, customer) = setup(&pool).await;
    let p = ProductId::new();
    orders::set_stock(&pool, shop, p, 5).await.unwrap();
    let a = orders::place(&pool, order(shop, customer, p, 1))
        .await
        .unwrap();
    let b = orders::place(&pool, order(shop, customer, p, 1))
        .await
        .unwrap();
    orders::set_payment_link(&pool, a.id, "plink_1", "https://rzp.io/i/1")
        .await
        .unwrap();
    let got = orders::get(&pool, a.id).await.unwrap().unwrap();
    assert_eq!(got.payment_link_id.as_deref(), Some("plink_1"));
    assert_eq!(got.payment_url.as_deref(), Some("https://rzp.io/i/1"));

    let ids: Vec<_> = orders::list_for_customer(&pool, customer)
        .await
        .unwrap()
        .iter()
        .map(|o| o.id)
        .collect();
    assert_eq!(ids, [b.id, a.id]);
    assert_eq!(orders::list_for_shop(&pool, shop).await.unwrap().len(), 2);

    let msgs = orders::unsent(&pool, 1).await.unwrap();
    assert_eq!(msgs.len(), 1);
    orders::mark_sent(&pool, &[msgs[0].id]).await.unwrap();
    let rest = orders::unsent(&pool, 10).await.unwrap();
    assert_eq!(rest.len(), 1);
    assert_ne!(rest[0].id, msgs[0].id);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn refunds_are_noted_once_and_taken_by_one_worker(pool: PgPool) {
    use OrderStatus::*;
    let (shop, customer) = setup(&pool).await;
    let p = ProductId::new();
    orders::set_stock(&pool, shop, p, 1).await.unwrap();
    let o = orders::place(&pool, order(shop, customer, p, 1))
        .await
        .unwrap();
    orders::transition(&pool, o.id, &[AwaitingPayment], Paid, Some("pay_1"))
        .await
        .unwrap();
    orders::transition(&pool, o.id, &[Paid], Cancelled, None)
        .await
        .unwrap();
    // Cancelling already noted it; saying so again changes nothing.
    assert!(!refunds::queue(&pool, o.id, "pay_1", 48_000).await.unwrap());
    assert!(refunds::queue(&pool, o.id, "pay_2", 48_000).await.unwrap());

    let (a, b) = tokio::join!(refunds::take_due(&pool), refunds::take_due(&pool));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.len() + b.len(), 2, "each refund goes to one worker");
    assert!(
        refunds::take_due(&pool).await.unwrap().is_empty(),
        "not again yet"
    );
    refunds::mark_done(&pool, "pay_1").await.unwrap();
    sqlx::query("update refunds set next_try = now()")
        .execute(&pool)
        .await
        .unwrap();
    let left = refunds::take_due(&pool).await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].payment_id, "pay_2");
}
