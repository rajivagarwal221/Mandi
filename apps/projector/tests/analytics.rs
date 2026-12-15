//! Delivered orders reach the sales reports, and a rebuild changes nothing.

use std::time::Duration;

use adapters::{
    analytics::{Analytics, Totals},
    bus::EventBus,
};
use chrono::Utc;
use domain::{Event, OrderId, ProductId, ShopId};
use serde_json::json;
use tokio::sync::watch;
use uuid::Uuid;

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} must be set (load .env)"))
}

fn spawn(bus: &EventBus, a: &Analytics) -> watch::Sender<bool> {
    let (tx, rx) = watch::channel(false);
    let (bus, a) = (bus.clone(), a.clone());
    tokio::spawn(async move {
        projector::analytics::run(&bus, &a, "analytics", rx)
            .await
            .unwrap()
    });
    tx
}

async fn eventually(a: &Analytics, shop: ShopId, want: Totals) {
    let india = chrono::FixedOffset::east_opt(5 * 3600 + 1800).unwrap();
    let today = Utc::now().with_timezone(&india).date_naive();
    let week_ago = today - chrono::Duration::days(7);
    let mut got = Totals::default();
    for _ in 0..100 {
        got = a.report(shop, week_ago, today).await.unwrap().totals;
        if got == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(got, want);
}

#[tokio::test]
async fn sales_are_counted_once_and_survive_a_rebuild() {
    let tag = format!("t{}", Uuid::now_v7().simple());
    let bus = EventBus::connect(async_nats::connect(env("NATS_URL")).await.unwrap(), &tag)
        .await
        .unwrap();
    let a = Analytics::connect(
        &env("CLICKHOUSE_URL"),
        &env("CLICKHOUSE_USER"),
        &env("CLICKHOUSE_PASSWORD"),
        &tag,
    )
    .await
    .unwrap();
    let shop = ShopId::new();
    let delivered = || {
        let id = OrderId::new();
        // As a real order event, customer and all. No zone: an older event.
        let order = json!({
            "id": id, "shop_id": shop, "customer_id": Uuid::now_v7(), "total_paise": 93_000,
            "drop_off": {"address": "12 Hill Road", "at": {"lat": 19.07, "lon": 72.85}},
            "lines": [{"product_id": ProductId::new(), "title": "Roses", "price_paise": 45_000, "qty": 2}],
        });
        Event::new("order.delivered", id.0, order)
    };
    let stop = spawn(&bus, &a);
    let first = delivered();
    for e in [&first, &delivered(), &first] {
        bus.publish(e).await.unwrap();
    }
    // Other order events aren't sales, and a broken one doesn't block the rest.
    bus.publish(&Event::new("order.paid", Uuid::now_v7(), json!({})))
        .await
        .unwrap();
    bus.publish(&Event::new(
        "order.delivered",
        Uuid::now_v7(),
        json!({"id": "?"}),
    ))
    .await
    .unwrap();
    bus.publish(&delivered()).await.unwrap();
    let want = Totals {
        orders: 3,
        paise: 270_000,
    };
    eventually(&a, shop, want).await;

    drop(stop);
    projector::analytics::rebuild(&bus, &a, "analytics")
        .await
        .unwrap();
    eventually(&a, shop, Totals::default()).await;
    let stop = spawn(&bus, &a);
    eventually(&a, shop, want).await;
    drop(stop);
    bus.jetstream()
        .delete_stream(bus.stream_name())
        .await
        .unwrap();
    a.drop_database(&tag).await.unwrap();
}
