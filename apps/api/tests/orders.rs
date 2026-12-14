//! Phase 2: cart, checkout, Razorpay payment, ledger, deliver and cancel
//! (design §7.2). Razorpay is a local fake; every engine is real.

use std::sync::{Arc, Mutex};

use adapters::{
    bus::EventBus, cart::Cart, images::ImageStore, ledger::Ledger, mongo::ProductRepo,
    razorpay::Razorpay, search::SearchIndex,
};
use api::{AppState, Catalog, Money, router};
use auth::{LoginLimiter, SessionStore};
use axum::{
    Json, Router,
    body::Body,
    extract::Path,
    http::{Method, Request, StatusCode, header},
    routing::post,
};
use hmac::{KeyInit, Mac};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const KEY_SECRET: &str = "test-key-secret";
const WEBHOOK_SECRET: &str = "test-webhook-secret";

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} must be set (load .env)"))
}

fn sign(secret: &str, msg: &[u8]) -> String {
    let mut m = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    m.update(msg);
    hex::encode(m.finalize().into_bytes())
}

/// What the fake Razorpay was asked to do.
#[derive(Default)]
struct Seen {
    links: Vec<Value>,
    refunds: Vec<(String, Value)>,
}

async fn fake_razorpay() -> (String, Arc<Mutex<Seen>>) {
    let seen: Arc<Mutex<Seen>> = Arc::default();
    let (s1, s2) = (seen.clone(), seen.clone());
    let app = Router::new()
        .route(
            "/v1/payment_links",
            post(move |Json(b): Json<Value>| async move {
                let mut s = s1.lock().unwrap();
                s.links.push(b);
                let n = s.links.len();
                Json(json!({"id": format!("plink_{n}"), "short_url": format!("https://rzp.io/i/{n}")}))
            }),
        )
        .route(
            "/v1/payments/{id}/refund",
            post(move |Path(id): Path<String>, Json(b): Json<Value>| async move {
                s2.lock().unwrap().refunds.push((id, b));
                Json(json!({"id": "rfnd_1"}))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), seen)
}

struct Rig {
    app: Router,
    seen: Arc<Mutex<Seen>>,
    catalog: Catalog,
    mongo: mongodb::Database,
}

async fn rig_with(pool: PgPool, money_on: bool) -> Rig {
    let tag = Uuid::now_v7().simple().to_string();
    let conn = redis::Client::open(env("REDIS_URL"))
        .unwrap()
        .get_connection_manager()
        .await
        .unwrap();
    let mongo = mongodb::Client::with_uri_str(env("MONGO_URL"))
        .await
        .unwrap()
        .database(&format!("test_{tag}"));
    let products = ProductRepo::new(mongo.clone());
    products.ensure_indexes().await.unwrap();
    let catalog = Catalog {
        products,
        images: ImageStore::new(
            &env("S3_ENDPOINT"),
            &env("S3_REGION"),
            &env("S3_BUCKET"),
            &env("S3_ACCESS_KEY_ID"),
            &env("S3_SECRET_ACCESS_KEY"),
            Some(&format!("test/{tag}")),
        )
        .unwrap(),
        search: SearchIndex::new(
            &env("MEILI_URL"),
            &env("MEILI_MASTER_KEY"),
            &format!("products_{tag}"),
        )
        .unwrap(),
        bus: EventBus::connect(
            async_nats::connect(env("NATS_URL")).await.unwrap(),
            &format!("t{tag}"),
        )
        .await
        .unwrap(),
    };
    let (base, seen) = fake_razorpay().await;
    let money = money_on.then(|| Money {
        ledger: Ledger::connect(&env("TB_ADDRESS")).unwrap(),
        razorpay: Razorpay::new(&base, "rzp_test_key", KEY_SECRET),
        key_secret: KEY_SECRET.into(),
        webhook_secret: WEBHOOK_SECRET.into(),
        public_url: "http://127.0.0.1:8080".into(),
    });
    let state = AppState {
        pool,
        sessions: SessionStore::new(conn.clone(), 604_800),
        limiter: LoginLimiter::new(conn.clone(), 5, 900),
        cart: Cart::new(conn),
        nats: None,
        cookie_secure: false,
        catalog: Some(catalog.clone()),
        money,
        web_dist: None,
    };
    Rig {
        app: router(state),
        seen,
        catalog,
        mongo,
    }
}

impl Rig {
    async fn cleanup(self) {
        let _ = self
            .catalog
            .bus
            .jetstream()
            .delete_stream(self.catalog.bus.stream_name())
            .await;
        let _ = self.mongo.drop().await;
    }
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value, Option<String>) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let location = res
        .headers()
        .get(header::LOCATION)
        .map(|v| v.to_str().unwrap().to_owned());
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        location,
    )
}

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(c) = cookie {
        req = req.header(header::COOKIE, c);
    }
    let req = match body {
        Some(b) => req
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let (s, v, _) = send(app, req).await;
    (s, v)
}

async fn signup(app: &Router) -> String {
    let req = Request::post("/auth/signup")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"email": format!("u-{}@x.com", Uuid::now_v7()), "password": "correct horse"})
                .to_string(),
        ))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    let set = res.headers()[header::SET_COOKIE].to_str().unwrap();
    set.split(';').next().unwrap().to_owned()
}

/// An owner's shop with one ₹450 product in stock (`stock` units).
async fn stocked_shop(app: &Router, owner: &str, stock: i64) -> (String, String) {
    let (s, shop) = call(
        app,
        Method::POST,
        "/shops",
        Some(owner),
        Some(json!({"name": "Sidhi Florals"})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let shop = shop["id"].as_str().unwrap().to_owned();
    let (s, p) = call(
        app,
        Method::POST,
        &format!("/shops/{shop}/products"),
        Some(owner),
        Some(json!({"title": "Red roses", "price_paise": 45000})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let pid = p["id"].as_str().unwrap().to_owned();
    let (s, _) = call(
        app,
        Method::PUT,
        &format!("/shops/{shop}/stock/{pid}"),
        Some(owner),
        Some(json!({"qty": stock})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    (shop, pid)
}

/// Puts `qty` in the cart and checks out; returns (status, body).
async fn checkout(
    app: &Router,
    customer: &str,
    shop: &str,
    pid: &str,
    qty: i64,
) -> (StatusCode, Value) {
    // A price in the cart line is ignored: prices come from MongoDB.
    let (s, _) = call(
        app,
        Method::PUT,
        &format!("/cart/{shop}"),
        Some(customer),
        Some(json!({"product_id": pid, "qty": qty, "price_paise": 1})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    call(
        app,
        Method::POST,
        &format!("/cart/{shop}/checkout"),
        Some(customer),
        None,
    )
    .await
}

/// The browser coming back from Razorpay after paying.
async fn callback(
    app: &Router,
    order: &Value,
    payment_id: &str,
    secret: &str,
) -> (StatusCode, Option<String>) {
    let link = order["payment_link_id"].as_str().unwrap();
    let oid = order["id"].as_str().unwrap();
    let sig = sign(secret, format!("{link}|{oid}|paid|{payment_id}").as_bytes());
    let uri = format!(
        "/payments/razorpay/callback?razorpay_payment_id={payment_id}&razorpay_payment_link_id={link}\
         &razorpay_payment_link_reference_id={oid}&razorpay_payment_link_status=paid&razorpay_signature={sig}"
    );
    let (s, _, loc) = send(app, Request::get(uri).body(Body::empty()).unwrap()).await;
    (s, loc)
}

async fn webhook(app: &Router, order: &Value, payment_id: &str, secret: &str) -> StatusCode {
    let body = json!({
        "event": "payment_link.paid",
        "payload": {
            "payment_link": {"entity": {"id": order["payment_link_id"], "reference_id": order["id"]}},
            "payment": {"entity": {"id": payment_id}}
        }
    })
    .to_string();
    let req = Request::post("/webhooks/razorpay")
        .header(header::CONTENT_TYPE, "application/json")
        .header("X-Razorpay-Signature", sign(secret, body.as_bytes()))
        .body(Body::from(body))
        .unwrap();
    send(app, req).await.0
}

async fn ledger(app: &Router, owner: &str, shop: &str) -> (i64, i64) {
    let (s, v) = call(
        app,
        Method::GET,
        &format!("/shops/{shop}/ledger"),
        Some(owner),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    (
        v["pending"].as_i64().unwrap(),
        v["posted"].as_i64().unwrap(),
    )
}

async fn stock(app: &Router, shop: &str) -> i64 {
    let (s, v) = call(
        app,
        Method::GET,
        &format!("/shops/{shop}/catalog"),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["products"][0]["stock"].as_i64().unwrap()
}

async fn order_status(app: &Router, customer: &str, oid: &str) -> String {
    let (s, v) = call(
        app,
        Method::GET,
        &format!("/orders/{oid}"),
        Some(customer),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["status"].as_str().unwrap().to_owned()
}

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

    let (s, loc) = callback(&rig.app, &order, "pay_1", KEY_SECRET).await;
    assert_eq!(s, StatusCode::SEE_OTHER);
    assert_eq!(loc.as_deref(), Some(format!("/orders/{oid}").as_str()));
    assert_eq!(order_status(&rig.app, &customer, &oid).await, "paid");
    // Shop's share of ₹900 is ₹810, held until delivery.
    assert_eq!(ledger(&rig.app, &owner, &shop).await, (81_000, 0));

    // The webhook for the same payment, and a replayed callback, change nothing.
    assert_eq!(
        webhook(&rig.app, &order, "pay_1", WEBHOOK_SECRET).await,
        StatusCode::OK
    );
    callback(&rig.app, &order, "pay_1", KEY_SECRET).await;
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
        None,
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

    let (s, _) = callback(&rig.app, &order, "pay_1", "wrong-secret").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(
        webhook(&rig.app, &order, "pay_1", "wrong-secret").await,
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
    callback(&rig.app, &order, "pay_9", KEY_SECRET).await;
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
    webhook(&rig.app, &order, "pay_9", WEBHOOK_SECRET).await;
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

    let (s, _) = callback(&rig.app, &order, "pay_late", KEY_SECRET).await;
    assert_eq!(s, StatusCode::SEE_OTHER);
    assert_eq!(
        webhook(&rig.app, &order, "pay_late", WEBHOOK_SECRET).await,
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
        None,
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
        None,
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
        None,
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
        None,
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
