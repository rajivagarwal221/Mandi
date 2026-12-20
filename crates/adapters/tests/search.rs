use std::collections::BTreeMap;

use adapters::search::SearchIndex;
use domain::{Product, ProductId, ShopId};
use uuid::Uuid;

async fn index() -> SearchIndex {
    let url = std::env::var("MEILI_URL").expect("MEILI_URL must be set (load .env)");
    let key = std::env::var("MEILI_MASTER_KEY").unwrap();
    let uid = format!("products_{}", Uuid::now_v7().simple());
    let index = SearchIndex::new(&url, &key, &uid).unwrap();
    index.configure().await.unwrap();
    index
}

fn product(title: &str, description: &str) -> Product {
    Product {
        id: ProductId::new(),
        shop_id: ShopId::new(),
        title: title.to_owned(),
        description: description.to_owned(),
        price_paise: 45_000,
        mrp_paise: None,
        attributes: BTreeMap::from([("colour".to_owned(), "red".to_owned())]),
        images: vec!["products/x/1.png".to_owned()],
        updated_at: chrono::Utc::now(),
    }
}

#[tokio::test]
async fn gulab_finds_rose() {
    let index = index().await;
    let roses = product("Red rose bouquet", "Twelve fresh stems");
    index.upsert(&roses).await.unwrap();
    index
        .upsert(&product("Masala chai", "Strong tea"))
        .await
        .unwrap();

    let hits = index.search("gulab", 10).await.unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].id, roses.id);
    assert_eq!(hits[0].price_paise, 45_000);
    assert_eq!(hits[0].image.as_deref(), Some("products/x/1.png"));
    index.drop_index().await.unwrap();
}

#[tokio::test]
async fn typo_still_matches() {
    let index = index().await;
    let roses = product("Red rose bouquet", "");
    index.upsert(&roses).await.unwrap();
    let hits = index.search("bouqet", 10).await.unwrap();
    assert_eq!(hits.first().map(|h| h.id), Some(roses.id));
    index.drop_index().await.unwrap();
}

#[tokio::test]
async fn remove_drops_hit() {
    let index = index().await;
    let roses = product("Red rose bouquet", "");
    index.upsert(&roses).await.unwrap();
    index.upsert(&roses).await.unwrap(); // idempotent
    assert_eq!(index.search("rose", 10).await.unwrap().len(), 1);
    index.remove(roses.id).await.unwrap();
    assert!(index.search("rose", 10).await.unwrap().is_empty());
    index.clear().await.unwrap();
    index.drop_index().await.unwrap();
}

#[tokio::test]
async fn gulab_finds_plural_roses() {
    let index = index().await;
    let roses = product("Red roses", "");
    index.upsert(&roses).await.unwrap();
    let hits = index.search("gulab", 10).await.unwrap();
    assert_eq!(hits.first().map(|h| h.id), Some(roses.id), "{hits:?}");
    index.drop_index().await.unwrap();
}
