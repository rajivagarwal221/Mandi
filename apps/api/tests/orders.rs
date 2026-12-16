//! Phase 2: cart, checkout, Razorpay payment, ledger, deliver and cancel
//! (design §7.2). Razorpay is a local fake; every engine is real.

mod common;

use api::sweep_payments;
use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn order_pay_deliver_settles_the_money(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;

    let (s, v) = checkout(&rig.app, &customer, &shop, &pid, 2).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let order = v["order"].clone();
    let oid = order["id"].as_str().unwrap().to_owned();
    assert_eq!(order["status"], "awaiting_payment");
    assert_eq!(order["total_paise"], 93_000); // 2 × ₹450 + ₹30 delivery
    assert_eq!(order["lines"][0]["price_paise"], 45_000);
    assert_eq!(v["payment_url"], "https://rzp.io/i/1");
    {
        let seen = rig.seen.lock().unwrap();
        assert_eq!(seen.links[0]["amount"], 93_000);
        assert_eq!(seen.links[0]["reference_id"], oid.as_str());
        assert_eq!(
            seen.links[0]["callback_url"],
            "http://127.0.0.1:8080/payments/razorpay/callback"
        );
    }
    assert_eq!(stock(&rig.app, &shop).await, 3);
    // The cart is emptied by a successful checkout.
    let (_, cart) = call(
        &rig.app,
        Method::GET,
        &format!("/cart/{shop}"),
        Some(&customer),
        None,
    )
    .await;
    assert_eq!(cart["lines"], json!([]));

    let (s, loc) = callback(&rig, &order, "pay_1", KEY_SECRET).await;
    assert_eq!(s, StatusCode::SEE_OTHER);
    assert_eq!(loc.as_deref(), Some(format!("/orders/{oid}").as_str()));
    assert_eq!(order_status(&rig.app, &customer, &oid).await, "paid");
    // Shop's share of ₹900 is ₹810, held until delivery.
    assert_eq!(ledger(&rig.app, &owner, &shop).await, (81_000, 0));

    // The webhook for the same payment, and a replayed callback, change nothing.
    assert_eq!(
        webhook(&rig, &order, "pay_1", WEBHOOK_SECRET).await,
        StatusCode::OK
    );
    callback(&rig, &order, "pay_1", KEY_SECRET).await;
    assert_eq!(ledger(&rig.app, &owner, &shop).await, (81_000, 0));

    let (s, list) = call(
        &rig.app,
        Method::GET,
        &format!("/shops/{shop}/orders"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!((s, list.as_array().unwrap().len()), (StatusCode::OK, 1));
    let (s, v) = call(
        &rig.app,
        Method::POST,
        &format!("/shops/{shop}/orders/{oid}/deliver"),
        Some(&owner),
        Some(json!({"code": code(&rig.app, &customer, &oid).await})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["status"], "delivered");
    assert_eq!(ledger(&rig.app, &owner, &shop).await, (0, 81_000));
    // Delivered can't be cancelled.
    let (s, _) = call(
        &rig.app,
        Method::POST,
        &format!("/orders/{oid}/cancel"),
        Some(&customer),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert!(rig.seen.lock().unwrap().refunds.is_empty());
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn forged_payment_is_rejected(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;
    let (_, v) = checkout(&rig.app, &customer, &shop, &pid, 1).await;
    let order = v["order"].clone();
    let oid = order["id"].as_str().unwrap();

    let (s, _) = callback(&rig, &order, "pay_1", "wrong-secret").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(
        webhook(&rig, &order, "pay_1", "wrong-secret").await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        order_status(&rig.app, &customer, oid).await,
        "awaiting_payment"
    );
    assert_eq!(ledger(&rig.app, &owner, &shop).await, (0, 0));
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn cancel_after_paying_voids_refunds_and_restocks(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;
    let (_, v) = checkout(&rig.app, &customer, &shop, &pid, 2).await;
    let order = v["order"].clone();
    let oid = order["id"].as_str().unwrap();
    callback(&rig, &order, "pay_9", KEY_SECRET).await;
    assert_eq!(ledger(&rig.app, &owner, &shop).await, (81_000, 0));

    let (s, v) = call(
        &rig.app,
        Method::POST,
        &format!("/orders/{oid}/cancel"),
        Some(&customer),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["status"], "cancelled");
    assert_eq!(ledger(&rig.app, &owner, &shop).await, (0, 0));
    assert_eq!(stock(&rig.app, &shop).await, 5);
    {
        let seen = rig.seen.lock().unwrap();
        assert_eq!(seen.refunds.len(), 1);
        assert_eq!(seen.refunds[0].0, "pay_9");
        assert_eq!(seen.refunds[0].1["amount"], 93_000);
    }
    // Razorpay telling us about the same payment again refunds nothing more.
    webhook(&rig, &order, "pay_9", WEBHOOK_SECRET).await;
    assert_eq!(rig.seen.lock().unwrap().refunds.len(), 1);
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn payment_after_cancel_is_refunded_once(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;
    let (_, v) = checkout(&rig.app, &customer, &shop, &pid, 1).await;
    let order = v["order"].clone();
    let oid = order["id"].as_str().unwrap();
    let (s, _) = call(
        &rig.app,
        Method::POST,
        &format!("/orders/{oid}/cancel"),
        Some(&customer),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(stock(&rig.app, &shop).await, 5);

    let (s, _) = callback(&rig, &order, "pay_late", KEY_SECRET).await;
    assert_eq!(s, StatusCode::SEE_OTHER);
    assert_eq!(
        webhook(&rig, &order, "pay_late", WEBHOOK_SECRET).await,
        StatusCode::OK
    );
    assert_eq!(order_status(&rig.app, &customer, oid).await, "cancelled");
    assert_eq!(ledger(&rig.app, &owner, &shop).await, (0, 0));
    {
        let seen = rig.seen.lock().unwrap();
        assert_eq!(seen.refunds.len(), 1);
        assert_eq!(
            (seen.refunds[0].0.as_str(), &seen.refunds[0].1["amount"]),
            ("pay_late", &json!(48_000))
        );
    }
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn other_people_cannot_touch_an_order(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let (owner, customer, stranger) = (
        signup(&rig.app).await,
        signup(&rig.app).await,
        signup(&rig.app).await,
    );
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;
    let (_, v) = checkout(&rig.app, &customer, &shop, &pid, 1).await;
    let oid = v["order"]["id"].as_str().unwrap();

    let (s, _) = call(
        &rig.app,
        Method::GET,
        &format!("/orders/{oid}"),
        Some(&stranger),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = call(
        &rig.app,
        Method::POST,
        &format!("/orders/{oid}/cancel"),
        Some(&stranger),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, mine) = call(&rig.app, Method::GET, "/orders", Some(&stranger), None).await;
    assert_eq!(mine, json!([]));
    // Only shop members deliver or see the shop's orders and ledger.
    let (s, _) = call(
        &rig.app,
        Method::POST,
        &format!("/shops/{shop}/orders/{oid}/deliver"),
        Some(&customer),
        Some(json!({"code": "0000"})),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = call(
        &rig.app,
        Method::GET,
        &format!("/shops/{shop}/ledger"),
        Some(&customer),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // Staff can't cancel an unpaid order (it expires on its own) or deliver it.
    let (s, _) = call(
        &rig.app,
        Method::POST,
        &format!("/shops/{shop}/orders/{oid}/cancel"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (s, _) = call(
        &rig.app,
        Method::POST,
        &format!("/shops/{shop}/orders/{oid}/deliver"),
        Some(&owner),
        Some(json!({"code": "0000"})),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn stock_and_cart_rules(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 1).await;

    let (s, v) = call(
        &rig.app,
        Method::POST,
        &format!("/cart/{shop}/checkout"),
        Some(&customer),
        Some(drop_off()),
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("cart_empty"))
    );
    let (s, v) = checkout(&rig.app, &customer, &shop, &pid, 2).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("out_of_stock"))
    );
    assert_eq!(stock(&rig.app, &shop).await, 1);
    // The cart survives a failed checkout, priced from MongoDB.
    let (_, cart) = call(
        &rig.app,
        Method::GET,
        &format!("/cart/{shop}"),
        Some(&customer),
        None,
    )
    .await;
    assert_eq!(cart["lines"][0]["qty"], 2);
    assert_eq!(cart["lines"][0]["price_paise"], 45_000);
    assert_eq!(cart["total_paise"], 93_000);

    let cart_path = format!("/cart/{shop}");
    let put = |qty: i64, product: &str| {
        call(
            &rig.app,
            Method::PUT,
            &cart_path,
            Some(&customer),
            Some(json!({"product_id": product, "qty": qty})),
        )
    };
    assert_eq!(put(100, &pid).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        put(1, &Uuid::now_v7().to_string()).await.0,
        StatusCode::NOT_FOUND
    );
    // Staff-only stock, and no negative stock.
    let (s, _) = call(
        &rig.app,
        Method::PUT,
        &format!("/shops/{shop}/stock/{pid}"),
        Some(&customer),
        Some(json!({"qty": 9})),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = call(
        &rig.app,
        Method::PUT,
        &format!("/shops/{shop}/stock/{pid}"),
        Some(&owner),
        Some(json!({"qty": -1})),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn deleted_product_leaves_the_cart(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;
    let path = format!("/cart/{shop}");
    let (s, _) = call(
        &rig.app,
        Method::PUT,
        &path,
        Some(&customer),
        Some(json!({"product_id": pid, "qty": 1})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = call(
        &rig.app,
        Method::DELETE,
        &format!("/shops/{shop}/products/{pid}"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    // The cart the customer sees is empty, and checkout agrees with it.
    let (_, cart) = call(&rig.app, Method::GET, &path, Some(&customer), None).await;
    assert_eq!(cart["lines"], json!([]));
    let (s, v) = call(
        &rig.app,
        Method::POST,
        &format!("{path}/checkout"),
        Some(&customer),
        Some(drop_off()),
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("cart_empty"))
    );
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn money_off_is_503(pool: PgPool) {
    let rig = rig_with(pool, false).await;
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;
    let (s, v) = checkout(&rig.app, &customer, &shop, &pid, 1).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::SERVICE_UNAVAILABLE, Some("money_unavailable"))
    );
    assert_eq!(stock(&rig.app, &shop).await, 5);
    let (s, _) = call(
        &rig.app,
        Method::GET,
        &format!("/shops/{shop}/ledger"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    rig.cleanup().await;
}

/// The customer pays, then closes the tab (or loses signal) before Razorpay
/// sends them back, and no webhook gets through.
#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn a_payment_nobody_told_us_about_is_found(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;
    let (_, v) = checkout(&rig.app, &customer, &shop, &pid, 1).await;
    let paid = v["order"].clone();
    let (_, v) = checkout(&rig.app, &customer, &shop, &pid, 1).await;
    let late = v["order"].clone();
    let oid = |o: &Value| o["id"].as_str().unwrap().to_owned();
    sweep_payments(&rig.state).await;
    assert_eq!(
        order_status(&rig.app, &customer, &oid(&paid)).await,
        "awaiting_payment"
    );

    rig.pay(&paid, "pay_quiet");
    // The other order ran out of time just before its payment went through.
    sqlx::query(
        "update orders set payable_since = now() - interval '31 minutes' where id = $1::uuid",
    )
    .bind(oid(&late))
    .execute(&rig.state.pool)
    .await
    .unwrap();
    sweep_payments(&rig.state).await;
    assert_eq!(
        order_status(&rig.app, &customer, &oid(&late)).await,
        "expired"
    );
    rig.pay(&late, "pay_too_late");
    sqlx::query(
        "update orders set link_checked_at = null, payable_since = payable_since - interval '2 minutes'",
    )
    .execute(&rig.state.pool)
    .await
    .unwrap();
    sweep_payments(&rig.state).await;
    assert_eq!(order_status(&rig.app, &customer, &oid(&paid)).await, "paid");
    assert_eq!(
        order_status(&rig.app, &customer, &oid(&late)).await,
        "expired"
    );
    assert_eq!(ledger(&rig.app, &owner, &shop).await, (40_500, 0));
    {
        let refunds = &rig.seen.lock().unwrap().refunds;
        assert_eq!(refunds.len(), 1, "only the late one goes back");
        assert_eq!(refunds[0].0, "pay_too_late");
    }
    rig.cleanup().await;
}

/// Razorpay lost ₹7.38 crore in 2022 to faked payment approvals. A valid
/// signature alone isn't enough: Razorpay must also say the money arrived.
#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn a_signed_payment_razorpay_never_received_is_not_accepted(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;
    let (_, v) = checkout(&rig.app, &customer, &shop, &pid, 1).await;
    let order = v["order"].clone();
    let oid = order["id"].as_str().unwrap();
    let link = order["payment_link_id"].as_str().unwrap();
    let sig = sign(KEY_SECRET, format!("{link}|{oid}|paid|pay_fake").as_bytes());
    let path = format!(
        "/payments/razorpay/callback?razorpay_payment_id=pay_fake&razorpay_payment_link_id={link}\
         &razorpay_payment_link_reference_id={oid}&razorpay_payment_link_status=paid&razorpay_signature={sig}"
    );
    // Not paid at all, and then paid too little.
    for amount in [0, 100] {
        rig.seen
            .lock()
            .unwrap()
            .paid
            .insert(link.to_owned(), vec![("pay_fake".into(), amount)]);
        call(&rig.app, Method::GET, &path, None, None).await;
        assert_eq!(
            order_status(&rig.app, &customer, oid).await,
            "awaiting_payment"
        );
    }
    assert_eq!(ledger(&rig.app, &owner, &shop).await, (0, 0));
    rig.cleanup().await;
}

/// Razorpay can send the same news many times at once.
#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn ten_copies_of_one_payment_at_once_count_once(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;
    let (_, v) = checkout(&rig.app, &customer, &shop, &pid, 1).await;
    let order = v["order"].clone();
    let hooks = (0..10).map(|_| webhook(&rig, &order, "pay_1", WEBHOOK_SECRET));
    for s in futures::future::join_all(hooks).await {
        assert_eq!(s, StatusCode::OK);
    }
    assert_eq!(ledger(&rig.app, &owner, &shop).await, (40_500, 0));
    // Paying a second time by mistake gives that second payment back, once.
    for _ in 0..3 {
        assert_eq!(
            webhook(&rig, &order, "pay_2", WEBHOOK_SECRET).await,
            StatusCode::OK
        );
    }
    assert_eq!(ledger(&rig.app, &owner, &shop).await, (40_500, 0));
    assert_eq!(rig.seen.lock().unwrap().refunds.len(), 1);
    assert_eq!(rig.seen.lock().unwrap().refunds[0].0, "pay_2");
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn a_refund_that_fails_is_tried_again(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;
    let (_, v) = checkout(&rig.app, &customer, &shop, &pid, 1).await;
    let order = v["order"].clone();
    callback(&rig, &order, "pay_1", KEY_SECRET).await;
    rig.seen.lock().unwrap().refunds_down = true;
    let path = format!("/orders/{}/cancel", order["id"].as_str().unwrap());
    let (s, v) = call(&rig.app, Method::POST, &path, Some(&customer), None).await;
    assert_eq!((s, &v["status"]), (StatusCode::OK, &json!("cancelled")));

    rig.seen.lock().unwrap().refunds_down = false;
    for _ in 0..3 {
        sqlx::query("update refunds set next_try = now()")
            .execute(&rig.state.pool)
            .await
            .unwrap();
        sweep_payments(&rig.state).await;
    }
    assert_eq!(rig.seen.lock().unwrap().refunds.len(), 1);
    rig.cleanup().await;
}

/// Without a limit, one person could reserve a shop's whole stock for free.
#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn unpaid_orders_cannot_lock_up_a_shop(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;
    for _ in 0..3 {
        assert_eq!(
            checkout(&rig.app, &customer, &shop, &pid, 1).await.0,
            StatusCode::CREATED
        );
    }
    let (s, v) = checkout(&rig.app, &customer, &shop, &pid, 1).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("too_many_unpaid"))
    );
    assert_eq!(stock(&rig.app, &shop).await, 2);
    rig.cleanup().await;
}
