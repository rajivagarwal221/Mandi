//! Shop ratings: only the customer of a delivered order can rate.

use adapters::pg::{
    orders::{self, NewLine, NewOrder},
    ratings, shops, users,
};
use domain::{Email, OrderId, OrderStatus::*, ProductId, ShopName};
use sqlx::PgPool;

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn only_a_delivered_order_rates_its_shop(pool: PgPool) {
    let owner = users::create(&pool, &Email::parse("o@x.com").unwrap(), "h")
        .await
        .unwrap();
    let customer = users::create(&pool, &Email::parse("c@x.com").unwrap(), "h")
        .await
        .unwrap();
    let shop = shops::create_with_owner(&pool, owner, &ShopName::parse("Sidhi").unwrap())
        .await
        .unwrap();
    let p = ProductId::new();
    orders::set_stock(&pool, shop, p, 5).await.unwrap();
    let o = orders::place(
        &pool,
        NewOrder {
            id: OrderId::new(),
            shop,
            customer,
            lines: vec![NewLine {
                product: p,
                title: "Roses".into(),
                price_paise: 45_000,
                qty: 1,
            }],
            destination: None,
            hold: None,
            traits: vec![],
            coupon: None,
        },
    )
    .await
    .unwrap();

    // Not yet delivered, and not the owner's to rate.
    assert!(!ratings::rate(&pool, o.id, customer, 5).await.unwrap());
    orders::transition(&pool, o.id, &[AwaitingPayment], Paid, Some("pay_1"))
        .await
        .unwrap();
    orders::transition(&pool, o.id, &[Paid], Delivered, None)
        .await
        .unwrap();
    assert!(!ratings::rate(&pool, o.id, owner, 5).await.unwrap());

    assert!(ratings::rate(&pool, o.id, customer, 3).await.unwrap());
    assert!(ratings::rate(&pool, o.id, customer, 4).await.unwrap()); // changes it
    assert_eq!(
        ratings::for_order(&pool, o.id, customer).await.unwrap(),
        Some(4)
    );
    let s = ratings::summary(&pool, shop).await.unwrap();
    assert_eq!((s.average, s.count), (4.0, 1));
    assert!(ratings::rate(&pool, o.id, customer, 6).await.is_err()); // the table refuses it
}
