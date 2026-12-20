use std::{collections::BTreeMap, time::Duration};

use adapters::{bus::EventBus, search::SearchIndex};
use domain::{
    Event, PRODUCT_DELETED, PRODUCT_UPSERTED, Product, ProductDeleted, ProductId, ShopId,
};
use tokio::sync::watch;
use uuid::Uuid;

struct Rig {
    bus: EventBus,
    index: SearchIndex,
}

async fn rig() -> Rig {
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} must be set (load .env)"));
    let client = async_nats::connect(env("NATS_URL")).await.unwrap();
    let bus = EventBus::connect(client, &format!("t{}", Uuid::now_v7().simple()))
        .await
        .unwrap();
    let index = SearchIndex::new(
        &env("MEILI_URL"),
        &env("MEILI_MASTER_KEY"),
        &format!("products_{}", Uuid::now_v7().simple()),
    )
    .unwrap();
    index.configure().await.unwrap();
    Rig { bus, index }
}

impl Rig {
    /// Runs the search projector until the returned sender is dropped or set.
    fn spawn(&self) -> watch::Sender<bool> {
        let (tx, rx) = watch::channel(false);
        let (bus, index) = (self.bus.clone(), self.index.clone());
        tokio::spawn(async move {
            projector::search::run(&bus, &index, "search", rx)
                .await
                .unwrap()
        });
        tx
    }

    async fn cleanup(self) {
        self.bus
            .jetstream()
            .delete_stream(self.bus.stream_name())
            .await
            .unwrap();
        self.index.drop_index().await.unwrap();
    }
}

fn product(title: &str) -> Product {
    Product {
        id: ProductId::new(),
        shop_id: ShopId::new(),
        title: title.to_owned(),
        description: String::new(),
        price_paise: 45_000,
        mrp_paise: None,
        attributes: BTreeMap::new(),
        images: vec![],
        updated_at: chrono::Utc::now(),
    }
}

async fn upserted(bus: &EventBus, p: &Product) {
    bus.publish(&Event::new(PRODUCT_UPSERTED, p.id.0, p.clone()))
        .await
        .unwrap();
}

/// Polls until `q` returns exactly `n` hits, or fails after 10 s.
async fn eventually(index: &SearchIndex, q: &str, n: usize) {
    for _ in 0..100 {
        if index.search(q, 20).await.unwrap().len() == n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("search {q:?} never returned {n} hits");
}

#[tokio::test]
async fn upserted_event_becomes_searchable() {
    let rig = rig().await;
    let _stop = rig.spawn();
    upserted(&rig.bus, &product("Red rose bouquet")).await;
    eventually(&rig.index, "gulab", 1).await;
    rig.cleanup().await;
}

#[tokio::test]
async fn deleted_event_removes_hit() {
    let rig = rig().await;
    let _stop = rig.spawn();
    let p = product("Red rose bouquet");
    upserted(&rig.bus, &p).await;
    eventually(&rig.index, "rose", 1).await;
    let gone = ProductDeleted {
        id: p.id,
        shop_id: p.shop_id,
    };
    rig.bus
        .publish(&Event::new(PRODUCT_DELETED, p.id.0, gone))
        .await
        .unwrap();
    eventually(&rig.index, "rose", 0).await;
    rig.cleanup().await;
}

#[tokio::test]
async fn rebuild_replays_into_empty_index() {
    let rig = rig().await;
    let stop = rig.spawn();
    upserted(&rig.bus, &product("Red rose bouquet")).await;
    upserted(&rig.bus, &product("White rose bouquet")).await;
    eventually(&rig.index, "rose", 2).await;
    stop.send(true).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    projector::search::rebuild(&rig.bus, &rig.index, "search")
        .await
        .unwrap();
    assert!(
        rig.index.search("rose", 20).await.unwrap().is_empty(),
        "rebuild clears first"
    );
    let _stop = rig.spawn();
    eventually(&rig.index, "rose", 2).await;
    rig.cleanup().await;
}

#[tokio::test]
async fn replay_twice_is_idempotent() {
    let rig = rig().await;
    let _stop = rig.spawn();
    let mut p = product("Red rose bouquet");
    upserted(&rig.bus, &p).await;
    p.title = "Red rose bouquet (12 stems)".to_owned();
    upserted(&rig.bus, &p).await;
    upserted(&rig.bus, &p).await;
    eventually(&rig.index, "stems", 1).await;
    assert_eq!(rig.index.search("rose", 20).await.unwrap().len(), 1);
    rig.cleanup().await;
}
