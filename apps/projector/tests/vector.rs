//! Search by meaning: products go in as events and are found by what they
//! are, in three languages, within a price limit (design §7.4).

use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};

use adapters::{bus::EventBus, vectors::Vectors};
use domain::{
    Event, PRODUCT_DELETED, PRODUCT_UPSERTED, Product, ProductDeleted, ProductId, ShopId,
    split_budget, to_english,
};
use embed::{Embedder, SIZE};
use projector::vector::{Meaning, rebuild, run};
use tokio::sync::watch;
use uuid::Uuid;

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} must be set (load .env)"))
}

fn product(title: &str, description: &str, rupees: i64) -> Product {
    Product {
        id: ProductId::new(),
        shop_id: ShopId::new(),
        title: title.into(),
        description: description.into(),
        price_paise: rupees * 100,
        mrp_paise: None,
        attributes: BTreeMap::new(),
        images: vec![],
        updated_at: chrono::Utc::now(),
    }
}

fn spawn(bus: &EventBus, m: &Meaning) -> watch::Sender<bool> {
    let (tx, rx) = watch::channel(false);
    let (bus, m) = (bus.clone(), m.clone());
    tokio::spawn(async move { run(&bus, &m, "vector", rx).await.unwrap() });
    tx
}

/// What a person would see for this search, from meaning alone.
async fn find(m: &Meaning, typed: &str) -> Vec<String> {
    let (rest, budget) = split_budget(typed);
    let vector = m.embedder.embed(&to_english(&rest)).unwrap();
    let hits = m.vectors.search(vector, budget, 10).await.unwrap();
    hits.into_iter().map(|h| h.title).collect()
}

async fn until(m: &Meaning, typed: &str, ok: impl Fn(&[String]) -> bool) {
    let mut got = vec![];
    for _ in 0..100 {
        got = find(m, typed).await;
        if ok(&got) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{typed:?} found {got:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn finds_what_people_mean() {
    let tag = format!("t{}", Uuid::now_v7().simple());
    let bus = EventBus::connect(async_nats::connect(env("NATS_URL")).await.unwrap(), &tag)
        .await
        .unwrap();
    let dir = PathBuf::from(std::env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(env("MODEL_DIR"));
    let m = Meaning {
        vectors: Vectors::connect(&env("QDRANT_URL"), &tag, SIZE)
            .await
            .unwrap(),
        embedder: Arc::new(Embedder::load(&dir).unwrap()),
    };
    let goods = [
        product(
            "Chocolate truffle cake",
            "Half kilo eggless cake with a message on top",
            650,
        ),
        product("Teddy bear", "Soft brown teddy, 30 cm", 399),
        product("Photo mug", "Ceramic mug printed with your picture", 299),
        product("Folding umbrella", "Windproof, black", 450),
        product("Washing powder 1 kg", "For hand and machine wash", 120),
        product("USB-C phone charger", "25 watt fast charging adapter", 799),
    ];
    let stop = spawn(&bus, &m);
    for p in &goods {
        bus.publish(&Event::new(PRODUCT_UPSERTED, p.id.0, p.clone()))
            .await
            .unwrap();
    }
    until(&m, "phone charger", |t| !t.is_empty()).await;

    let presents = |t: &[String]| t.iter().any(|t| t == "Teddy bear" || t == "Photo mug");
    for typed in [
        "birthday gift under ₹500",
        "500 se kam janamdin ka tohfa",
        "₹500 तक जन्मदिन का तोहफ़ा",
    ] {
        let got = find(&m, typed).await;
        assert!(presents(&got), "{typed}: {got:?}");
        assert!(
            !got.iter()
                .any(|t| t.contains("cake") || t.contains("charger")),
            "too dear: {got:?}"
        );
    }
    assert_eq!(
        find(&m, "baarish ke liye chhata").await[0],
        "Folding umbrella"
    );
    assert_eq!(
        find(&m, "kapde dhone ka powder").await[0],
        "Washing powder 1 kg"
    );
    // Nobody sells these, and it says so.
    for typed in ["car tyres", "asdfgh qwerty"] {
        assert!(find(&m, typed).await.is_empty(), "{typed}");
    }

    // Price changes and deletions follow; a rebuild gives the same answers.
    let mut cheaper = goods[0].clone();
    cheaper.price_paise = 45_000;
    bus.publish(&Event::new(PRODUCT_UPSERTED, cheaper.id.0, cheaper.clone()))
        .await
        .unwrap();
    let umbrella = &goods[3];
    let gone = ProductDeleted {
        id: umbrella.id,
        shop_id: umbrella.shop_id,
    };
    bus.publish(&Event::new(PRODUCT_DELETED, umbrella.id.0, gone))
        .await
        .unwrap();
    until(&m, "umbrella", |t| {
        !t.iter().any(|t| t == "Folding umbrella")
    })
    .await;
    assert!(find(&m, "cake under 500").await.contains(&cheaper.title));
    drop(stop);
    rebuild(&bus, &m, "vector").await.unwrap();
    assert!(find(&m, "cake").await.is_empty());
    let stop = spawn(&bus, &m);
    until(&m, "cake under 500", |t| t.contains(&cheaper.title)).await;
    until(&m, "umbrella", |t| {
        !t.iter().any(|t| t == "Folding umbrella")
    })
    .await;

    drop(stop);
    m.vectors.drop_collection().await.unwrap();
    bus.jetstream()
        .delete_stream(bus.stream_name())
        .await
        .unwrap();
}
