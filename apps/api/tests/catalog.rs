//! Phase 1 catalog routes: products, images, search.

use std::time::Duration;

use adapters::{bus::EventBus, images::ImageStore, mongo::ProductRepo, search::SearchIndex};
use api::{AppState, Catalog, router};
use auth::{LoginLimiter, SessionStore};
use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::watch;
use tower::ServiceExt;
use uuid::Uuid;

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} must be set (load .env)"))
}

/// Per-test engines: own Mongo database, image prefix, NATS stream, index.
struct Rig {
    app: Router,
    catalog: Catalog,
    mongo: mongodb::Database,
}

async fn base_state(pool: PgPool) -> AppState {
    let conn = redis::Client::open(env("REDIS_URL"))
        .unwrap()
        .get_connection_manager()
        .await
        .unwrap();
    AppState {
        pool,
        phones: adapters::phones::PhoneCodes::new(conn.clone(), "test:unused"),
        telegram: None,
        social: None,
        sessions: SessionStore::new(conn.clone(), 604_800),
        limiter: LoginLimiter::new(conn.clone(), 5, 900),
        cart: adapters::cart::Cart::new(conn.clone()),
        positions: adapters::positions::Positions::new(conn, "test:unused"),
        tracks: None,
        nats: None,
        cookie_secure: false,
        catalog: None,
        money: None,
        analytics: None,
        live: None,
        meaning: None,
        fraud: None,
        feeds: None,
        web_dist: None,
    }
}

async fn rig(pool: PgPool) -> Rig {
    let tag = Uuid::now_v7().simple().to_string();
    let mongo = mongodb::Client::with_uri_str(env("MONGO_URL"))
        .await
        .unwrap()
        .database(&format!("test_{tag}"));
    let products = ProductRepo::new(mongo.clone());
    products.ensure_indexes().await.unwrap();
    let images = ImageStore::new(
        &env("S3_ENDPOINT"),
        &env("S3_REGION"),
        &env("S3_BUCKET"),
        &env("S3_ACCESS_KEY_ID"),
        &env("S3_SECRET_ACCESS_KEY"),
        Some(&format!("test/{tag}")),
    )
    .unwrap();
    let search = SearchIndex::new(
        &env("MEILI_URL"),
        &env("MEILI_MASTER_KEY"),
        &format!("products_{tag}"),
    )
    .unwrap();
    search.configure().await.unwrap();
    let nats = async_nats::connect(env("NATS_URL")).await.unwrap();
    let bus = EventBus::connect(nats, &format!("t{tag}")).await.unwrap();
    let catalog = Catalog {
        products,
        images,
        search,
        bus,
    };
    let mut state = base_state(pool).await;
    state.catalog = Some(catalog.clone());
    Rig {
        app: router(state),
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
        let _ = self.catalog.search.drop_index().await;
        let _ = self.mongo.drop().await;
    }
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value, Option<String>) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let ctype = res
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|v| v.to_str().unwrap().to_owned());
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body, ctype)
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
    let email = format!("u-{}@x.com", Uuid::now_v7());
    let req = Request::post("/auth/signup")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"email": email, "password": "correct horse"}).to_string(),
        ))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    let set = res.headers()[header::SET_COOKIE].to_str().unwrap();
    set.split(';').next().unwrap().to_owned()
}

async fn email_of(app: &Router, cookie: &str) -> String {
    call(app, Method::GET, "/me", Some(cookie), None).await.1["email"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn shop(app: &Router, cookie: &str) -> String {
    let (s, v) = call(
        app,
        Method::POST,
        "/shops",
        Some(cookie),
        Some(json!({"name": "Sidhi Florals"})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    v["id"].as_str().unwrap().to_owned()
}

async fn add_product(app: &Router, cookie: &str, shop: &str, title: &str) -> (StatusCode, Value) {
    call(
        app,
        Method::POST,
        &format!("/shops/{shop}/products"),
        Some(cookie),
        Some(
            json!({"title": title, "description": "Twelve stems", "price_paise": 45000,
                    "attributes": {"colour": "red"}}),
        ),
    )
    .await
}

const PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
];

fn upload(path: &str, cookie: &str, bytes: &[u8]) -> Request<Body> {
    let boundary = "mandiboundary7MA4YWxk";
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"photo.png\"\r\nContent-Type: image/png\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    Request::post(path)
        .header(header::COOKIE, cookie)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap()
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn staff_adds_product_and_lists_it(pool: PgPool) {
    let rig = rig(pool).await;
    let owner = signup(&rig.app).await;
    let staff = signup(&rig.app).await;
    let shop = shop(&rig.app, &owner).await;
    let staff_email = email_of(&rig.app, &staff).await;
    let (s, _) = call(
        &rig.app,
        Method::POST,
        &format!("/shops/{shop}/members"),
        Some(&owner),
        Some(json!({"email": staff_email, "role": "staff"})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);

    let (s, p) = add_product(&rig.app, &staff, &shop, "  Red roses ").await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(p["title"], "Red roses");
    assert_eq!(p["price_paise"], 45000);
    assert_eq!(p["shop_id"], shop.as_str());
    assert_eq!(p["images"], json!([]));

    let (s, list) = call(
        &rig.app,
        Method::GET,
        &format!("/shops/{shop}/products"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1);
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn stranger_cannot_add_404(pool: PgPool) {
    let rig = rig(pool).await;
    let owner = signup(&rig.app).await;
    let stranger = signup(&rig.app).await;
    let shop = shop(&rig.app, &owner).await;
    let (s, v) = add_product(&rig.app, &stranger, &shop, "Roses").await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
    let (s, _) = call(
        &rig.app,
        Method::GET,
        &format!("/shops/{shop}/products"),
        Some(&stranger),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn bad_price_422(pool: PgPool) {
    let rig = rig(pool).await;
    let owner = signup(&rig.app).await;
    let shop = shop(&rig.app, &owner).await;
    let (s, v) = call(
        &rig.app,
        Method::POST,
        &format!("/shops/{shop}/products"),
        Some(&owner),
        Some(json!({"title": "Roses", "price_paise": 0})),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "invalid_price");
    let (s, v) = call(
        &rig.app,
        Method::POST,
        &format!("/shops/{shop}/products"),
        Some(&owner),
        Some(json!({"title": "  ", "price_paise": 100})),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "invalid_title");
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn product_in_other_shop_404(pool: PgPool) {
    let rig = rig(pool).await;
    let a = signup(&rig.app).await;
    let b = signup(&rig.app).await;
    let shop_a = shop(&rig.app, &a).await;
    let shop_b = shop(&rig.app, &b).await;
    let (_, p) = add_product(&rig.app, &a, &shop_a, "Roses").await;
    let pid = p["id"].as_str().unwrap();

    let (s, _) = call(
        &rig.app,
        Method::PATCH,
        &format!("/shops/{shop_b}/products/{pid}"),
        Some(&b),
        Some(json!({"title": "Stolen"})),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = call(
        &rig.app,
        Method::DELETE,
        &format!("/shops/{shop_b}/products/{pid}"),
        Some(&b),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _, _) = send(
        &rig.app,
        upload(&format!("/shops/{shop_b}/products/{pid}/images"), &b, PNG),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, list) = call(
        &rig.app,
        Method::GET,
        &format!("/shops/{shop_a}/products"),
        Some(&a),
        None,
    )
    .await;
    assert_eq!(list[0]["title"], "Roses");
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn patch_updates_title(pool: PgPool) {
    let rig = rig(pool).await;
    let owner = signup(&rig.app).await;
    let shop = shop(&rig.app, &owner).await;
    let (_, p) = add_product(&rig.app, &owner, &shop, "Roses").await;
    let pid = p["id"].as_str().unwrap();
    let (s, v) = call(
        &rig.app,
        Method::PATCH,
        &format!("/shops/{shop}/products/{pid}"),
        Some(&owner),
        Some(json!({"title": "Red roses", "price_paise": 50000})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["title"], "Red roses");
    assert_eq!(v["price_paise"], 50000);
    assert_eq!(v["description"], "Twelve stems", "untouched fields stay");
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn delete_then_list_empty(pool: PgPool) {
    let rig = rig(pool).await;
    let owner = signup(&rig.app).await;
    let shop = shop(&rig.app, &owner).await;
    let (_, p) = add_product(&rig.app, &owner, &shop, "Roses").await;
    let pid = p["id"].as_str().unwrap();
    let (s, _) = call(
        &rig.app,
        Method::DELETE,
        &format!("/shops/{shop}/products/{pid}"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, list) = call(
        &rig.app,
        Method::GET,
        &format!("/shops/{shop}/products"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(list, json!([]));
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn upload_png_then_fetch_image(pool: PgPool) {
    let rig = rig(pool).await;
    let owner = signup(&rig.app).await;
    let shop = shop(&rig.app, &owner).await;
    let (_, p) = add_product(&rig.app, &owner, &shop, "Roses").await;
    let pid = p["id"].as_str().unwrap();
    let (s, v, _) = send(
        &rig.app,
        upload(&format!("/shops/{shop}/products/{pid}/images"), &owner, PNG),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let key = v["images"][0].as_str().unwrap().to_owned();
    assert!(
        key.starts_with(&format!("products/{pid}/")) && key.ends_with(".png"),
        "{key}"
    );

    let res = rig
        .app
        .clone()
        .oneshot(
            Request::get(format!("/images/{key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/png");
    assert!(
        res.headers()[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    assert_eq!(
        &res.into_body().collect().await.unwrap().to_bytes()[..],
        PNG
    );
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn upload_pdf_rejected_422(pool: PgPool) {
    let rig = rig(pool).await;
    let owner = signup(&rig.app).await;
    let shop = shop(&rig.app, &owner).await;
    let (_, p) = add_product(&rig.app, &owner, &shop, "Roses").await;
    let pid = p["id"].as_str().unwrap();
    for bad in [&b"%PDF-1.7 not an image"[..], &b""[..]] {
        let (s, v, _) = send(
            &rig.app,
            upload(&format!("/shops/{shop}/products/{pid}/images"), &owner, bad),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(v["error"], "invalid_image");
    }
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn upload_over_5mib_413(pool: PgPool) {
    let rig = rig(pool).await;
    let owner = signup(&rig.app).await;
    let shop = shop(&rig.app, &owner).await;
    let (_, p) = add_product(&rig.app, &owner, &shop, "Roses").await;
    let pid = p["id"].as_str().unwrap();
    for size in [5 * 1024 * 1024 + 1, 8 * 1024 * 1024] {
        let mut big = PNG.to_vec();
        big.resize(size, 0);
        let (s, v, _) = send(
            &rig.app,
            upload(
                &format!("/shops/{shop}/products/{pid}/images"),
                &owner,
                &big,
            ),
        )
        .await;
        assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE, "size {size}");
        assert_eq!(v["error"], "image_too_large");
    }
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn sixth_image_409(pool: PgPool) {
    let rig = rig(pool).await;
    let owner = signup(&rig.app).await;
    let shop = shop(&rig.app, &owner).await;
    let (_, p) = add_product(&rig.app, &owner, &shop, "Roses").await;
    let pid = p["id"].as_str().unwrap();
    let path = format!("/shops/{shop}/products/{pid}/images");
    for _ in 0..5 {
        assert_eq!(
            send(&rig.app, upload(&path, &owner, PNG)).await.0,
            StatusCode::CREATED
        );
    }
    let (s, v, _) = send(&rig.app, upload(&path, &owner, PNG)).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(v["error"], "too_many_images");
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn image_path_traversal_404(pool: PgPool) {
    let rig = rig(pool).await;
    let pid = Uuid::now_v7();
    for path in [
        format!("/images/products/{pid}/..%2F..%2Fsecret.png"),
        format!("/images/products/{pid}/notauuid.png"),
        format!("/images/products/{pid}/{}.exe", Uuid::now_v7()),
        "/images/invoices/x/y.png".to_owned(),
        format!("/images/products/{pid}/{}.png", Uuid::now_v7()),
    ] {
        let (s, _, _) = send(&rig.app, Request::get(&path).body(Body::empty()).unwrap()).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{path}");
    }
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn search_finds_after_projector(pool: PgPool) {
    let rig = rig(pool).await;
    let (stop, shutdown) = watch::channel(false);
    let (bus, index) = (rig.catalog.bus.clone(), rig.catalog.search.clone());
    tokio::spawn(async move {
        projector::search::run(&bus, &index, "search", shutdown)
            .await
            .unwrap()
    });

    let owner = signup(&rig.app).await;
    let shop = shop(&rig.app, &owner).await;
    add_product(&rig.app, &owner, &shop, "Red roses").await;
    add_product(&rig.app, &owner, &shop, "Masala chai").await;
    let mut hits = Value::Null;
    for _ in 0..100 {
        hits = call(&rig.app, Method::GET, "/search?q=gulab", None, None)
            .await
            .1;
        if hits.as_array().is_some_and(|h| !h.is_empty()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let hits = hits.as_array().unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0]["title"], "Red roses");
    assert_eq!(hits[0]["price_paise"], 45000);
    stop.send(true).unwrap();
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn search_empty_and_too_long(pool: PgPool) {
    let rig = rig(pool).await;
    for q in ["/search", "/search?q=", "/search?q=%20%20"] {
        let (s, v) = call(&rig.app, Method::GET, q, None, None).await;
        assert_eq!((s, v), (StatusCode::OK, json!([])), "{q}");
    }
    let (s, v) = call(
        &rig.app,
        Method::GET,
        &format!("/search?q={}", "a".repeat(201)),
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"], "query_too_long");
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn publish_failure_503_then_retry_ok(pool: PgPool) {
    let rig = rig(pool).await;
    let owner = signup(&rig.app).await;
    let shop = shop(&rig.app, &owner).await;
    let (_, p) = add_product(&rig.app, &owner, &shop, "Roses").await;
    let pid = p["id"].as_str().unwrap();

    // The event system loses its stream: the save still lands in MongoDB.
    rig.catalog
        .bus
        .jetstream()
        .delete_stream(rig.catalog.bus.stream_name())
        .await
        .unwrap();
    let path = format!("/shops/{shop}/products/{pid}");
    let (s, v) = call(
        &rig.app,
        Method::PATCH,
        &path,
        Some(&owner),
        Some(json!({"title": "Red roses"})),
    )
    .await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(v["error"], "event_publish_failed");
    let (_, list) = call(
        &rig.app,
        Method::GET,
        &format!("/shops/{shop}/products"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(list[0]["title"], "Red roses");

    // Once it's back, saving again succeeds and republishes.
    let nats = async_nats::connect(env("NATS_URL")).await.unwrap();
    EventBus::connect(nats, rig.catalog.bus.prefix())
        .await
        .unwrap();
    let (s, _) = call(
        &rig.app,
        Method::PATCH,
        &path,
        Some(&owner),
        Some(json!({})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn catalog_off_503(pool: PgPool) {
    let app = router(base_state(pool).await);
    let owner = signup(&app).await;
    let shop = shop(&app, &owner).await;
    let (s, v) = add_product(&app, &owner, &shop, "Roses").await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(v["error"], "catalog_unavailable");
    let (s, _) = call(&app, Method::GET, "/search?q=rose", None, None).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn delete_publish_failure_keeps_product_so_retry_works(pool: PgPool) {
    let rig = rig(pool).await;
    let owner = signup(&rig.app).await;
    let shop = shop(&rig.app, &owner).await;
    let (_, p) = add_product(&rig.app, &owner, &shop, "Roses").await;
    let path = format!("/shops/{shop}/products/{}", p["id"].as_str().unwrap());

    rig.catalog
        .bus
        .jetstream()
        .delete_stream(rig.catalog.bus.stream_name())
        .await
        .unwrap();
    let (s, v) = call(&rig.app, Method::DELETE, &path, Some(&owner), None).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(v["error"], "event_publish_failed");

    // The delete never reached search, so the product must still exist and a
    // retry must be able to finish the job (not 404 with a ghost search hit).
    let nats = async_nats::connect(env("NATS_URL")).await.unwrap();
    EventBus::connect(nats, rig.catalog.bus.prefix())
        .await
        .unwrap();
    let (s, _) = call(&rig.app, Method::DELETE, &path, Some(&owner), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
}
