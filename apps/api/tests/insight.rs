//! Phase 4: late orders, sales reports and the admin view (design §7.5).
//! Events go through real NATS into real ClickHouse and RisingWave.

use std::time::Duration as Wait;

use adapters::{
    analytics::Analytics, bus::EventBus, cart::Cart, live::Live, pg::zones, positions::Positions,
};
use api::{AppState, router};
use auth::{LoginLimiter, SessionStore};
use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use chrono::{DateTime, Duration, Utc};
use domain::{Event, LatLon, OrderId, ProductId};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::watch;
use tower::ServiceExt;
use uuid::Uuid;

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} must be set (load .env)"))
}

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    who: &str,
    body: Value,
) -> (StatusCode, Value, String) {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, who)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let cookie = res
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().unwrap().split(';').next())
        .unwrap_or_default()
        .to_owned();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        cookie,
    )
}

async fn get(app: &Router, who: &str, path: &str) -> (StatusCode, Value) {
    let (s, v, _) = call(app, Method::GET, path, who, json!({})).await;
    (s, v)
}

async fn signup(app: &Router) -> String {
    let who = json!({"email": format!("u-{}@x.com", Uuid::now_v7()), "password": "correct horse"});
    let (s, _, cookie) = call(app, Method::POST, "/auth/signup", "", who).await;
    assert_eq!(s, StatusCode::CREATED);
    cookie
}

async fn shop(app: &Router, who: &str) -> String {
    let (s, v, _) = call(
        app,
        Method::POST,
        "/shops",
        who,
        json!({"name": "Sidhi Florals"}),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    v["id"].as_str().unwrap().to_owned()
}

async fn state(pool: PgPool, analytics: Option<Analytics>, live: Option<Live>) -> AppState {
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
        cart: Cart::new(conn.clone()),
        positions: Positions::new(conn, "test:unused"),
        tracks: None,
        nats: None,
        cookie_secure: false,
        catalog: None,
        money: None,
        analytics,
        live,
        meaning: None,
        fraud: None,
        feeds: None,
        web_dist: None,
    }
}

/// Asks until `ready`, because both engines lag events by a moment.
async fn eventually(app: &Router, who: &str, path: &str, ready: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..100 {
        let (s, v) = get(app, who, path).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        if ready(&v) {
            return v;
        }
        last = v;
        tokio::time::sleep(Wait::from_millis(200)).await;
    }
    panic!("{path} never got there: {last}");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn a_shop_sees_its_late_orders_and_sales_and_nobody_elses(pool: PgPool) {
    let tag = format!("t{}", Uuid::now_v7().simple());
    let bus = EventBus::connect(async_nats::connect(env("NATS_URL")).await.unwrap(), &tag)
        .await
        .unwrap();
    let (url, nats) = (env("RISINGWAVE_URL"), env("RISINGWAVE_NATS"));
    let live = Live::connect(&url, &nats, bus.stream_name(), &tag, &tag)
        .await
        .unwrap();
    let (user, password) = (env("CLICKHOUSE_USER"), env("CLICKHOUSE_PASSWORD"));
    let analytics = Analytics::connect(&env("CLICKHOUSE_URL"), &user, &password, &tag)
        .await
        .unwrap();
    let ring =
        [(19.04, 72.82), (19.04, 72.86), (19.08, 72.86)].map(|(a, b)| LatLon::new(a, b).unwrap());
    let bandra = zones::create(&pool, "Bandra", &ring).await.unwrap();
    let app = router(state(pool.clone(), Some(analytics.clone()), Some(live.clone())).await);

    let (owner, rival) = (signup(&app).await, signup(&app).await);
    let (mine, theirs) = (shop(&app, &owner).await, shop(&app, &rival).await);
    let (stop, rx) = watch::channel(false);
    let (b, a) = (bus.clone(), analytics.clone());
    tokio::spawn(async move {
        projector::analytics::run(&b, &a, "analytics", rx)
            .await
            .unwrap()
    });

    // One order of each shop is late; one of mine has been delivered.
    let roses = ProductId::new();
    let say = async |kind: &str, id: OrderId, shop: &str, at: DateTime<Utc>| {
        let order = json!({
            "id": id, "shop_id": shop, "zone_id": bandra, "customer_id": Uuid::now_v7(),
            "drop_off": {"address": "12 Hill Road"},
            "lines": [{"product_id": roses, "title": "Roses", "price_paise": 45_000, "qty": 2}],
        });
        let mut e = Event::new(kind, id.0, order);
        e.occurred_at = at;
        bus.publish(&e).await.unwrap();
    };
    let ago = |m| Utc::now() - Duration::minutes(m);
    let (late, done, other) = (OrderId::new(), OrderId::new(), OrderId::new());
    for (id, shop) in [(late, &mine), (done, &mine), (other, &theirs)] {
        say("order.placed", id, shop, ago(51)).await;
        say("order.paid", id, shop, ago(50)).await;
    }
    for (id, shop) in [(done, &mine), (OrderId::new(), &theirs)] {
        say("order.delivered", id, shop, Utc::now()).await;
    }

    let path = format!("/shops/{mine}/insight/late");
    let v = eventually(&app, &owner, &path, |v| v["orders"] != json!([])).await;
    let v = if v["orders"].as_array().unwrap().len() == 1 {
        v
    } else {
        // `done` was late too, until its delivery arrived.
        eventually(&app, &owner, &path, |v| {
            v["orders"].as_array().unwrap().len() == 1
        })
        .await
    };
    assert_eq!(v["orders"][0]["order_id"], json!(late));
    assert_eq!(
        (&v["orders"][0]["area"], &v["late_after_minutes"]),
        (&json!("Bandra"), &json!(45))
    );
    assert_eq!(v["orders"][0]["minutes"], 50);

    let path = format!("/shops/{mine}/insight/sales");
    let v = eventually(&app, &owner, &path, |v| v["orders"] == 1).await;
    assert_eq!(v["paise"], 90_000);
    assert_eq!(
        v["by_area"],
        json!([{"area": "Bandra", "orders": 1, "paise": 90_000}])
    );
    assert_eq!(
        v["by_product"],
        json!([{"title": "Roses", "qty": 2, "paise": 90_000}])
    );
    assert_eq!(v["by_hour"][0]["paise"], 90_000);
    assert!(!v.to_string().contains("Hill Road"));
    let (s, v) = get(
        &app,
        &owner,
        &format!("{path}?from=2026-01-01&to=2026-12-31"),
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("invalid_dates"))
    );

    // Strangers get nothing, and shops can't see the platform's view.
    for what in ["late", "sales"] {
        let path = format!("/shops/{mine}/insight/{what}");
        assert_eq!(get(&app, &rival, &path).await.0, StatusCode::NOT_FOUND);
        assert_eq!(get(&app, "", &path).await.0, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        get(&app, &owner, "/admin/insight").await.0,
        StatusCode::FORBIDDEN
    );
    sqlx::query("update users set is_admin = true")
        .execute(&pool)
        .await
        .unwrap();
    let v = eventually(&app, &owner, "/admin/insight", |v| {
        v["areas"][0]["late"] == 2
    })
    .await;
    assert_eq!(
        v["areas"],
        json!([{"area": "Bandra", "orders_last_hour": 3, "late": 2}])
    );
    assert_eq!(v["riders"], json!({"free": 0, "busy": 0}));

    drop(stop);
    live.drop_views().await.unwrap();
    analytics.drop_database(&tag).await.unwrap();
    bus.jetstream()
        .delete_stream(bus.stream_name())
        .await
        .unwrap();
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn without_the_engines_only_insight_is_off(pool: PgPool) {
    let app = router(state(pool, None, None).await);
    let owner = signup(&app).await;
    let mine = shop(&app, &owner).await;
    for what in ["late", "sales"] {
        let (s, v) = get(&app, &owner, &format!("/shops/{mine}/insight/{what}")).await;
        assert_eq!(
            (s, v["error"].as_str()),
            (StatusCode::SERVICE_UNAVAILABLE, Some("insight_unavailable"))
        );
    }
    assert_eq!(
        get(&app, &owner, &format!("/shops/{mine}/orders")).await.0,
        StatusCode::OK
    );
}
