//! TigerBeetle owns every balance (design §6 row 13, §7.2).

use adapters::ledger::{Balance, Ledger};
use domain::{OrderId, ShopId, split, split_with_promo};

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

#[tokio::test]
async fn a_coupon_order_pays_the_shop_in_full_and_settles_every_leg() {
    let tb = ledger();
    let (shop, order) = (ShopId::new(), OrderId::new());
    tb.ensure_accounts(shop).await.unwrap();
    // ₹100 off items plus free delivery: the customer pays ₹320, not ₹480.
    let s = split_with_promo(45_000, 13_000);
    tb.hold(order, shop, s).await.unwrap();
    tb.post(order).await.unwrap();
    assert_eq!(
        tb.shop_balance(shop).await.unwrap(),
        Balance {
            pending: 0,
            posted: 40_500
        }
    );
    // Posting again is a no-op, and a posted order can't be voided.
    tb.post(order).await.unwrap();
    assert!(tb.void(order).await.is_err());
}

#[tokio::test]
async fn a_coupon_order_voids_every_leg() {
    let tb = ledger();
    let (shop, order) = (ShopId::new(), OrderId::new());
    tb.ensure_accounts(shop).await.unwrap();
    tb.hold(order, shop, split_with_promo(45_000, 3_000))
        .await
        .unwrap();
    tb.void_if_held(order).await.unwrap();
    assert_eq!(tb.shop_balance(shop).await.unwrap(), Balance::default());
    assert!(tb.post(order).await.is_err());
}
