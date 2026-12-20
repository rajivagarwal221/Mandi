//! Coupons: Mandi pays, each customer uses one once.

use adapters::pg::{
    RepoError, coupons,
    orders::{self, NewLine, NewOrder},
    shops, users,
};
use chrono::{Duration, Utc};
use domain::{
    Coupon, CouponCode, Email, OrderId, OrderStatus, ProductId, ShopId, ShopName, UserId,
};
use sqlx::PgPool;

async fn setup(pool: &PgPool) -> (ShopId, UserId, UserId, ProductId) {
    let admin = users::create(pool, &Email::parse("a@x.com").unwrap(), "h")
        .await
        .unwrap();
    let customer = users::create(pool, &Email::parse("c@x.com").unwrap(), "h")
        .await
        .unwrap();
    let shop = shops::create_with_owner(pool, admin, &ShopName::parse("Sidhi").unwrap())
        .await
        .unwrap();
    let p = ProductId::new();
    orders::set_stock(pool, shop, p, 10).await.unwrap();
    (shop, admin, customer, p)
}

fn code() -> CouponCode {
    CouponCode::new("welcome").unwrap()
}

fn order(shop: ShopId, customer: UserId, p: ProductId, off: i64) -> NewOrder {
    NewOrder {
        id: OrderId::new(),
        shop,
        customer,
        lines: vec![NewLine {
            product: p,
            title: "Roses".into(),
            price_paise: 45_000,
            qty: 1,
        }],
        destination: None,
        hold: None,
        traits: vec![],
        coupon: Some((code(), off)),
    }
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn a_coupon_is_used_once_and_given_back_on_cancel(pool: PgPool) {
    let (shop, admin, customer, p) = setup(&pool).await;
    let c = Coupon::new(code(), 50, 10_000, 0, true).unwrap();
    coupons::create(&pool, &c, Utc::now() + Duration::days(7), admin)
        .await
        .unwrap();
    assert!(matches!(
        coupons::create(&pool, &c, Utc::now() + Duration::days(7), admin).await,
        Err(RepoError::CouponTaken)
    ));

    let off = c.discount(45_000).unwrap();
    let first = orders::place(&pool, order(shop, customer, p, off))
        .await
        .unwrap();
    // ₹450 + ₹30 delivery − ₹100 − ₹30: the customer pays ₹350.
    assert_eq!((first.discount_paise, first.total_paise), (13_000, 35_000));
    assert_eq!(first.coupon_code.as_deref(), Some("WELCOME"));
    assert!(coupons::used_by(&pool, &code(), customer).await.unwrap());
    assert!(matches!(
        orders::place(&pool, order(shop, customer, p, off)).await,
        Err(RepoError::CouponUsed)
    ));

    orders::transition(
        &pool,
        first.id,
        &[OrderStatus::AwaitingPayment],
        OrderStatus::Cancelled,
        None,
    )
    .await
    .unwrap();
    assert!(!coupons::used_by(&pool, &code(), customer).await.unwrap());
    orders::place(&pool, order(shop, customer, p, off))
        .await
        .unwrap();
    assert_eq!(coupons::all(&pool).await.unwrap()[0].uses, 1);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn only_running_coupons_are_usable(pool: PgPool) {
    let (_, admin, ..) = setup(&pool).await;
    let c = Coupon::new(code(), 10, 5_000, 0, false).unwrap();
    let ends = Utc::now() + Duration::hours(1);
    coupons::create(&pool, &c, ends, admin).await.unwrap();
    assert_eq!(
        coupons::usable(&pool, &code(), Utc::now()).await.unwrap(),
        Some(c)
    );
    assert_eq!(coupons::usable(&pool, &code(), ends).await.unwrap(), None);

    assert!(coupons::set_active(&pool, &code(), false).await.unwrap());
    assert_eq!(
        coupons::usable(&pool, &code(), Utc::now()).await.unwrap(),
        None
    );
    assert!(
        coupons::running(&pool, Utc::now())
            .await
            .unwrap()
            .is_empty()
    );
    let missing = CouponCode::new("NOPE").unwrap();
    assert!(!coupons::set_active(&pool, &missing, true).await.unwrap());
}
