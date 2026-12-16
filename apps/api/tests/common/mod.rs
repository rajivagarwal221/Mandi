//! The order-and-delivery test rig: a local fake Razorpay, every engine real,
//! and one delivery zone around Bandra.
#![allow(dead_code)] // each test file uses its own part of this

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use adapters::{
    bus::EventBus, cart::Cart, images::ImageStore, ledger::Ledger, mongo::ProductRepo, pg::zones,
    positions::Positions, razorpay::Razorpay, search::SearchIndex, tracks::Tracks,
};
use api::{AppState, Catalog, Money, router};
use auth::{LoginLimiter, SessionStore};
use axum::{
    Json, Router,
    body::Body,
    extract::Path,
    http::{Method, Request, StatusCode, header},
    routing::{get, post},
};
use domain::LatLon;
use hmac::{KeyInit, Mac};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

pub const KEY_SECRET: &str = "test-key-secret";
pub const WEBHOOK_SECRET: &str = "test-webhook-secret";

pub fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} must be set (load .env)"))
}

pub fn sign(secret: &str, msg: &[u8]) -> String {
    let mut m = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    m.update(msg);
    hex::encode(m.finalize().into_bytes())
}

/// What the fake Razorpay was asked to do.
#[derive(Default)]
pub struct Seen {
    pub links: Vec<Value>,
    pub refunds: Vec<(String, Value)>,
    /// Payments captured per link: (payment id, paise).
    pub paid: HashMap<String, Vec<(String, i64)>>,
    /// While set, refund requests fail.
    pub refunds_down: bool,
    /// The UPI id everyone pays from, if they pay by UPI.
    pub upi: Option<String>,
}

pub async fn fake_razorpay() -> (String, Arc<Mutex<Seen>>) {
    let seen: Arc<Mutex<Seen>> = Arc::default();
    let (s1, s2, s3, s4) = (seen.clone(), seen.clone(), seen.clone(), seen.clone());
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
            "/v1/payment_links/{id}",
            get(move |Path(id): Path<String>| async move {
                let s = s3.lock().unwrap();
                let paid = s.paid.get(&id).cloned().unwrap_or_default();
                let total: i64 = paid.iter().map(|p| p.1).sum();
                let payments: Vec<Value> = paid
                    .iter()
                    .map(|(id, amount)| json!({"payment_id": id, "amount": amount, "status": "captured"}))
                    .collect();
                Json(json!({
                    "id": id, "status": if total > 0 { "paid" } else { "created" },
                    "amount_paid": total, "payments": payments,
                }))
            }),
        )
        .route(
            "/v1/payments/{id}",
            get(move |Path(id): Path<String>| async move {
                let s = s4.lock().unwrap();
                let back: i64 = s
                    .refunds
                    .iter()
                    .filter(|r| r.0 == id)
                    .filter_map(|r| r.1["amount"].as_i64())
                    .sum();
                Json(json!({"id": id, "amount_refunded": back, "vpa": s.upi}))
            }),
        )
        .route(
            "/v1/payments/{id}/refund",
            post(move |Path(id): Path<String>, Json(b): Json<Value>| async move {
                let mut s = s2.lock().unwrap();
                if s.refunds_down {
                    return (StatusCode::BAD_GATEWAY, Json(json!({})));
                }
                s.refunds.push((id, b));
                (StatusCode::OK, Json(json!({"id": "rfnd_1"})))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), seen)
}

pub struct Rig {
    pub app: Router,
    pub state: AppState,
    pub seen: Arc<Mutex<Seen>>,
    pub catalog: Catalog,
    pub mongo: mongodb::Database,
}

pub async fn rig_with(pool: PgPool, money_on: bool) -> Rig {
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
    let corners = [
        (19.04, 72.82),
        (19.04, 72.86),
        (19.08, 72.86),
        (19.08, 72.82),
    ];
    let ring = corners.map(|(lat, lon)| LatLon::new(lat, lon).unwrap());
    zones::create(&pool, "Bandra", &ring).await.unwrap();
    let state = AppState {
        pool,
        positions: Positions::new(conn.clone(), &format!("test:{tag}")),
        tracks: Some(Tracks::connect(&env("QUESTDB_URL")).await.unwrap()),
        phones: adapters::phones::PhoneCodes::new(conn.clone(), "test:unused"),
        telegram: None,
        social: None,
        sessions: SessionStore::new(conn.clone(), 604_800),
        limiter: LoginLimiter::new(conn.clone(), 5, 900),
        cart: Cart::new(conn),
        nats: None,
        cookie_secure: false,
        catalog: Some(catalog.clone()),
        money,
        analytics: None,
        live: None,
        meaning: None,
        fraud: None,
        feeds: None,
        web_dist: None,
    };
    Rig {
        app: router(state.clone()),
        state,
        seen,
        catalog,
        mongo,
    }
}

impl Rig {
    /// The customer pays at Razorpay. Mandi hasn't heard about it yet.
    pub fn pay(&self, order: &Value, payment_id: &str) {
        let link = order["payment_link_id"].as_str().unwrap().to_owned();
        let amount = order["total_paise"].as_i64().unwrap();
        let mut seen = self.seen.lock().unwrap();
        let paid = seen.paid.entry(link).or_default();
        if !paid.iter().any(|p| p.0 == payment_id) {
            paid.push((payment_id.to_owned(), amount));
        }
    }

    pub async fn cleanup(self) {
        let _ = self
            .catalog
            .bus
            .jetstream()
            .delete_stream(self.catalog.bus.stream_name())
            .await;
        let _ = self.mongo.drop().await;
    }
}

pub async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value, Option<String>) {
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

pub async fn call(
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

pub async fn signup(app: &Router) -> String {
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
pub async fn stocked_shop(app: &Router, owner: &str, stock: i64) -> (String, String) {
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
    let (s, _) = call(
        app,
        Method::PUT,
        &format!("/shops/{shop}/location"),
        Some(owner),
        Some(json!({"lat": 19.06, "lon": 72.83})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    (shop, pid)
}

/// A customer's home inside the test zone.
pub fn drop_off() -> Value {
    json!({"address": "12 Hill Road", "lat": 19.07, "lon": 72.85})
}

/// Puts `qty` in the cart and checks out; returns (status, body).
pub async fn checkout(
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
        Some(drop_off()),
    )
    .await
}

/// The browser coming back from Razorpay after paying.
pub async fn callback(
    rig: &Rig,
    order: &Value,
    payment_id: &str,
    secret: &str,
) -> (StatusCode, Option<String>) {
    let app = &rig.app;
    if secret == KEY_SECRET {
        rig.pay(order, payment_id);
    }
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

pub async fn webhook(rig: &Rig, order: &Value, payment_id: &str, secret: &str) -> StatusCode {
    let app = &rig.app;
    if secret == WEBHOOK_SECRET {
        rig.pay(order, payment_id);
    }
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

pub async fn ledger(app: &Router, owner: &str, shop: &str) -> (i64, i64) {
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

pub async fn stock(app: &Router, shop: &str) -> i64 {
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

pub async fn order_status(app: &Router, customer: &str, oid: &str) -> String {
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

/// The code only the customer can see, which proves the order reached them.
pub async fn code(app: &Router, customer: &str, oid: &str) -> String {
    let path = format!("/orders/{oid}/tracking");
    let (s, v) = call(app, Method::GET, &path, Some(customer), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["code"].as_str().unwrap().to_owned()
}
