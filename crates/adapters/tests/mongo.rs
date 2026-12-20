use std::collections::BTreeMap;

use adapters::mongo::{self, ProductRepo, PushImage};
use domain::{Product, ProductId, ShopId};
use uuid::Uuid;

async fn repo() -> (ProductRepo, mongodb::Database) {
    let url = std::env::var("MONGO_URL").expect("MONGO_URL must be set (load .env)");
    let client = mongodb::Client::with_uri_str(url).await.unwrap();
    let db = client.database(&format!("test_{}", Uuid::now_v7().simple()));
    let repo = ProductRepo::new(db.clone());
    repo.ensure_indexes().await.unwrap();
    (repo, db)
}

fn product(shop: ShopId, title: &str) -> Product {
    Product {
        id: ProductId::new(),
        shop_id: shop,
        title: title.to_owned(),
        description: "Fresh".to_owned(),
        price_paise: 45_000,
        mrp_paise: None,
        attributes: BTreeMap::from([("colour".to_owned(), "red".to_owned())]),
        images: vec![],
        updated_at: mongo::now(),
    }
}

#[tokio::test]
async fn create_get_update_delete() {
    let (repo, db) = repo().await;
    let mut p = product(ShopId::new(), "Red roses");
    repo.create(&p).await.unwrap();
    assert_eq!(repo.get(p.id).await.unwrap(), Some(p.clone()));

    p.title = "Red roses (12)".to_owned();
    assert!(repo.update(&p).await.unwrap());
    assert_eq!(
        repo.get(p.id).await.unwrap().unwrap().title,
        "Red roses (12)"
    );

    assert!(repo.delete(p.id).await.unwrap());
    assert_eq!(repo.get(p.id).await.unwrap(), None);
    assert!(
        !repo.update(&p).await.unwrap(),
        "update of a missing product reports false"
    );
    assert!(!repo.delete(p.id).await.unwrap());
    db.drop().await.unwrap();
}

#[tokio::test]
async fn list_for_shop_newest_first_and_scoped() {
    let (repo, db) = repo().await;
    let shop = ShopId::new();
    let first = product(shop, "Roses");
    let second = product(shop, "Lilies");
    let other = product(ShopId::new(), "Tiffin");
    for p in [&first, &second, &other] {
        repo.create(p).await.unwrap();
    }
    let titles: Vec<String> = repo
        .list_for_shop(shop)
        .await
        .unwrap()
        .into_iter()
        .map(|p| p.title)
        .collect();
    assert_eq!(titles, ["Lilies", "Roses"]);
    assert!(repo.list_for_shop(ShopId::new()).await.unwrap().is_empty());
    assert_eq!(repo.all().await.unwrap().len(), 3);
    db.drop().await.unwrap();
}

#[tokio::test]
async fn push_image_stops_at_max() {
    let (repo, db) = repo().await;
    let p = product(ShopId::new(), "Roses");
    repo.create(&p).await.unwrap();
    for i in 0..2 {
        match repo.push_image(p.id, &format!("k{i}"), 2).await.unwrap() {
            PushImage::Pushed(updated) => assert_eq!(updated.images.len(), i + 1),
            other => panic!("expected Pushed, got {other:?}"),
        }
    }
    assert!(matches!(
        repo.push_image(p.id, "k2", 2).await.unwrap(),
        PushImage::Full
    ));
    assert!(matches!(
        repo.push_image(ProductId::new(), "k", 2).await.unwrap(),
        PushImage::NotFound
    ));
    db.drop().await.unwrap();
}
