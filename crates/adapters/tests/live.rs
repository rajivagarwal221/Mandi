//! Live views in RisingWave, fed by real NATS events (design §6 row 12, §7.5).

use std::time::Duration as Wait;

use adapters::{
    bus::EventBus,
    live::{Live, RidersNow},
};
use chrono::{DateTime, Duration, Utc};
use domain::{Event, ShopId};
use serde_json::{Value, json};
use uuid::Uuid;

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} must be set (load .env)"))
}

/// RisingWave v3.1.2 stalls when two tests create views at once.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Rig {
    bus: EventBus,
    live: Live,
    tag: String,
}

async fn connect(bus: &EventBus, tag: &str) -> Live {
    Live::connect(
        &env("RISINGWAVE_URL"),
        &env("RISINGWAVE_NATS"),
        bus.stream_name(),
        bus.prefix(),
        tag,
    )
    .await
    .unwrap()
}

impl Rig {
    async fn new() -> Rig {
        let tag = format!("t{}", Uuid::now_v7().simple());
        let client = async_nats::connect(env("NATS_URL")).await.unwrap();
        let bus = EventBus::connect(client, &tag).await.unwrap();
        let live = connect(&bus, &tag).await;
        Rig { bus, live, tag }
    }

    async fn say(&self, kind: &str, about: Uuid, at: DateTime<Utc>, payload: Value) {
        let mut e = Event::new(kind, about, payload);
        e.occurred_at = at;
        self.bus.publish(&e).await.unwrap();
    }

    async fn cleanup(self) {
        self.live.drop_views().await.unwrap();
        let js = self.bus.jetstream();
        js.delete_stream(self.bus.stream_name()).await.unwrap();
    }
}

/// Views catch up within a second or two of an event.
async fn until<T: PartialEq + std::fmt::Debug, F: Future<Output = T>>(
    want: T,
    ask: impl Fn() -> F,
) {
    let mut got = ask().await;
    for _ in 0..100 {
        if got == want {
            return;
        }
        tokio::time::sleep(Wait::from_millis(200)).await;
        got = ask().await;
    }
    assert_eq!(got, want);
}

#[tokio::test]
async fn orders_become_late_and_stop_being_late() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let rig = Rig::new().await;
    let (shop, zone) = (ShopId::new(), Uuid::now_v7());
    let now = Utc::now();
    let ago = |m| now - Duration::minutes(m);
    // Real order events carry the customer too; none of it may be kept.
    let body = json!({"shop_id": shop, "zone_id": zone, "drop_off": {"address": "12 Hill Road"}});
    let (late, recent, done) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());

    // `done` was delivered, and that news arrived before its payment did.
    rig.say("order.delivered", done, ago(50), body.clone())
        .await;
    for (order, paid) in [(done, 90), (late, 46), (recent, 44)] {
        rig.say("order.placed", order, ago(paid + 1), body.clone())
            .await;
        rig.say("order.paid", order, ago(paid), body.clone()).await;
        rig.say("order.paid", order, ago(paid), body.clone()).await;
    }
    let ids = async |live: &Live, shop| -> Vec<Uuid> {
        live.late_orders(shop)
            .await
            .unwrap()
            .into_iter()
            .map(|o| o.order_id)
            .collect()
    };
    until(vec![late], || ids(&rig.live, shop)).await;
    assert_eq!(
        rig.live.late_orders(shop).await.unwrap()[0].zone_id,
        Some(zone)
    );
    assert!(
        ids(&rig.live, ShopId::new()).await.is_empty(),
        "another shop's orders"
    );
    assert_eq!(rig.live.late_by_zone().await.unwrap(), [(Some(zone), 1)]);

    rig.say("order.delivered", late, now, body).await;
    until(vec![], || ids(&rig.live, shop)).await;

    // Deleting the views loses nothing: they rebuild from the event log.
    rig.live.drop_views().await.unwrap();
    let again = connect(&rig.bus, &rig.tag).await;
    until(3, || async {
        again
            .demand()
            .await
            .unwrap()
            .iter()
            .map(|d| d.orders)
            .sum::<i64>()
    })
    .await;
    assert!(ids(&again, shop).await.is_empty());
    rig.cleanup().await;
}

#[tokio::test]
async fn riders_are_free_until_they_take_an_order() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let rig = Rig::new().await;
    let (a, b, order) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let t = |s: i64| Utc::now() - Duration::seconds(100 - s);
    let want = async |free, busy| {
        until(RidersNow { free, busy }, || async {
            rig.live.riders().await.unwrap()
        })
        .await;
    };
    for r in [a, b] {
        rig.say("rider.on_duty", r, t(1), json!({"rider_id": r}))
            .await;
    }
    want(2, 0).await;
    let job = |r: Uuid| json!({"order_id": order, "rider_id": r});
    rig.say("delivery.assigned", order, t(2), job(a)).await;
    want(1, 1).await;
    // Handed back, then taken by the other rider.
    rig.say("delivery.released", order, t(3), job(a)).await;
    want(2, 0).await;
    rig.say("delivery.assigned", order, t(4), job(b)).await;
    rig.say("rider.off_duty", a, t(5), json!({"rider_id": a}))
        .await;
    want(0, 1).await;
    rig.say(
        "order.delivered",
        order,
        t(6),
        json!({"shop_id": ShopId::new()}),
    )
    .await;
    want(1, 0).await;
    rig.cleanup().await;
}
