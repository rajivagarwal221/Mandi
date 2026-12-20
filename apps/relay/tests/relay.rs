//! The relay publishes outbox rows to NATS in order, once (design §7.1).

use adapters::{
    bus::EventBus,
    pg::{
        orders::{self, NewLine, NewOrder},
        shops, users,
    },
};
use async_nats::jetstream::consumer::pull;
use domain::{Email, OrderId, OrderStatus, ProductId, ShopName};
use futures::StreamExt;
use sqlx::PgPool;

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn publishes_in_order_once(pool: PgPool) {
    let owner = users::create(&pool, &Email::parse("o@x.com").unwrap(), "h")
        .await
        .unwrap();
    let shop = shops::create_with_owner(&pool, owner, &ShopName::parse("S").unwrap())
        .await
        .unwrap();
    let p = ProductId::new();
    orders::set_stock(&pool, shop, p, 5).await.unwrap();
    let o = orders::place(
        &pool,
        NewOrder {
            id: OrderId::new(),
            shop,
            customer: owner,
            lines: vec![NewLine {
                product: p,
                title: "Roses".into(),
                price_paise: 100,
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
    orders::transition(
        &pool,
        o.id,
        &[OrderStatus::AwaitingPayment],
        OrderStatus::Paid,
        Some("pay"),
    )
    .await
    .unwrap();
    orders::transition(
        &pool,
        o.id,
        &[OrderStatus::Paid],
        OrderStatus::Delivered,
        None,
    )
    .await
    .unwrap();

    let prefix = format!("t{}", uuid::Uuid::now_v7().simple());
    let bus = EventBus::connect(
        async_nats::connect(std::env::var("NATS_URL").unwrap())
            .await
            .unwrap(),
        &prefix,
    )
    .await
    .unwrap();
    assert_eq!(relay::run_once(&pool, &bus, 2).await.unwrap(), 2);
    assert_eq!(relay::run_once(&pool, &bus, 2).await.unwrap(), 1);
    assert_eq!(relay::run_once(&pool, &bus, 2).await.unwrap(), 0);

    // A crash after publishing but before marking sent: the row goes again
    // with the same id, and JetStream drops the duplicate.
    sqlx::query("update outbox set sent_at = null")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(relay::run_once(&pool, &bus, 10).await.unwrap(), 3);

    let consumer = bus
        .jetstream()
        .get_stream(bus.stream_name())
        .await
        .unwrap()
        .create_consumer(pull::Config::default())
        .await
        .unwrap();
    let mut msgs = consumer
        .fetch()
        .max_messages(10)
        .expires(std::time::Duration::from_secs(1))
        .messages()
        .await
        .unwrap();
    let mut subjects = Vec::new();
    while let Some(m) = msgs.next().await {
        let m = m.unwrap();
        let event: serde_json::Value = serde_json::from_slice(&m.payload).unwrap();
        assert_eq!(event["aggregate_id"], o.id.0.to_string());
        subjects.push(m.subject.to_string());
    }
    assert_eq!(
        subjects,
        ["order.placed", "order.paid", "order.delivered"].map(|k| format!("{prefix}.{k}"))
    );
    bus.jetstream()
        .delete_stream(bus.stream_name())
        .await
        .unwrap();
}
