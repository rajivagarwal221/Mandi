//! TigerBeetle owns every balance (design §6 row 13, §7.2).

use adapters::ledger::{Balance, Ledger};
use domain::{OrderId, ShopId, split};

fn ledger() -> Ledger {
    Ledger::connect(&std::env::var("TB_ADDRESS").unwrap()).unwrap()
}

#[tokio::test]
async fn hold_then_post_moves_pending_to_posted() {
    let tb = ledger();
    let (shop, order) = (ShopId::new(), OrderId::new());
    tb.ensure_accounts(shop).await.unwrap();
    tb.hold(order, shop, split(45_000)).await.unwrap();
    assert_eq!(
        tb.shop_balance(shop).await.unwrap(),
        Balance {
            pending: 40_500,
            posted: 0
        }
    );
    tb.post(order).await.unwrap();
    assert_eq!(
        tb.shop_balance(shop).await.unwrap(),
        Balance {
            pending: 0,
            posted: 40_500
        }
    );
}

#[tokio::test]
async fn void_releases_the_hold() {
    let tb = ledger();
    let (shop, order) = (ShopId::new(), OrderId::new());
    tb.ensure_accounts(shop).await.unwrap();
    tb.hold(order, shop, split(45_000)).await.unwrap();
    tb.void(order).await.unwrap();
    assert_eq!(
        tb.shop_balance(shop).await.unwrap(),
        Balance {
            pending: 0,
            posted: 0
        }
    );
}

#[tokio::test]
async fn retries_are_no_ops() {
    let tb = ledger();
    let (shop, order) = (ShopId::new(), OrderId::new());
    tb.ensure_accounts(shop).await.unwrap();
    tb.ensure_accounts(shop).await.unwrap();
    tb.hold(order, shop, split(45_000)).await.unwrap();
    tb.hold(order, shop, split(45_000)).await.unwrap();
    assert_eq!(tb.shop_balance(shop).await.unwrap().pending, 40_500);
    tb.post(order).await.unwrap();
    tb.post(order).await.unwrap();
    assert_eq!(
        tb.shop_balance(shop).await.unwrap(),
        Balance {
            pending: 0,
            posted: 40_500
        }
    );
    // Voiding something already posted is refused, not silently accepted.
    assert!(tb.void(order).await.is_err());
}

#[tokio::test]
async fn tiny_order_with_zero_commission_still_holds() {
    let tb = ledger();
    let (shop, order) = (ShopId::new(), OrderId::new());
    tb.ensure_accounts(shop).await.unwrap();
    tb.hold(order, shop, split(5)).await.unwrap();
    tb.post(order).await.unwrap();
    assert_eq!(tb.shop_balance(shop).await.unwrap().posted, 5);
}

#[tokio::test]
async fn void_if_held_is_fine_with_no_hold() {
    let tb = ledger();
    let (shop, order) = (ShopId::new(), OrderId::new());
    tb.ensure_accounts(shop).await.unwrap();
    tb.void_if_held(order).await.unwrap();
    tb.hold(order, shop, split(1_000)).await.unwrap();
    tb.void_if_held(order).await.unwrap();
    assert_eq!(
        tb.shop_balance(shop).await.unwrap(),
        Balance {
            pending: 0,
            posted: 0
        }
    );
}
