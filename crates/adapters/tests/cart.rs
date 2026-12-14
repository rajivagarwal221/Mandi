//! Carts live in Redis for 24 hours (design §7.2 step 1).

use adapters::cart::Cart;
use domain::{ProductId, ShopId, UserId};
use redis::AsyncCommands;

async fn conn() -> redis::aio::ConnectionManager {
    redis::Client::open(std::env::var("REDIS_URL").unwrap())
        .unwrap()
        .get_connection_manager()
        .await
        .unwrap()
}

#[tokio::test]
async fn set_get_remove_and_expiry() {
    let mut c = conn().await;
    let cart = Cart::new(c.clone());
    let (user, shop, a, b) = (
        UserId::new(),
        ShopId::new(),
        ProductId::new(),
        ProductId::new(),
    );
    assert!(cart.get(user, shop).await.unwrap().is_empty());

    cart.set(user, shop, a, 2).await.unwrap();
    cart.set(user, shop, b, 1).await.unwrap();
    cart.set(user, shop, a, 3).await.unwrap();
    let got = cart.get(user, shop).await.unwrap();
    assert_eq!((got[&a], got[&b], got.len()), (3, 1, 2));

    let ttl: i64 = c.ttl(format!("cart:{}:{}", user.0, shop.0)).await.unwrap();
    assert!((86_000..=86_400).contains(&ttl), "{ttl}");

    cart.set(user, shop, b, 0).await.unwrap();
    assert_eq!(cart.get(user, shop).await.unwrap().len(), 1);
    // Another shop's cart is separate.
    assert!(cart.get(user, ShopId::new()).await.unwrap().is_empty());
    cart.clear(user, shop).await.unwrap();
    assert!(cart.get(user, shop).await.unwrap().is_empty());
}
