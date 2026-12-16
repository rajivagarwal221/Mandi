//! The API serves the built web app on the same origin (design §8).

use api::{AppState, router};
use auth::{LoginLimiter, SessionStore};
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use sqlx::PgPool;
use tower::ServiceExt;

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn serves_web_index_when_dist_present(pool: PgPool) {
    let dist = std::env::temp_dir().join(format!("mandi-web-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(dist.join("index.html"), "<html>mandi-web</html>").unwrap();
    std::fs::write(dist.join("app-123.js"), "console.log(1)").unwrap();

    let conn = redis::Client::open(std::env::var("REDIS_URL").unwrap())
        .unwrap()
        .get_connection_manager()
        .await
        .unwrap();
    let app = router(AppState {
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
        web_dist: Some(dist.clone()),
    });
    let get = |path: &str, accept: Option<&str>| {
        let mut req = Request::get(path);
        if let Some(a) = accept {
            req = req.header(header::ACCEPT, a);
        }
        req.body(Body::empty()).unwrap()
    };
    let html = "text/html,application/xhtml+xml,*/*;q=0.8";

    // A page load of a client-side route gets the app, even where an API route exists.
    for path in ["/", "/shops/abc", "/login"] {
        let res = app.clone().oneshot(get(path, Some(html))).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        // The same URL answers JSON to the app's own fetch: the browser must
        // never reuse this HTML for that (found after Razorpay's redirect).
        assert_eq!(res.headers()[header::VARY], "accept", "{path}");
        assert_eq!(res.headers()[header::CACHE_CONTROL], "no-cache", "{path}");
        let body = res.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], b"<html>mandi-web</html>", "{path}");
    }
    // Static assets are served by file name.
    let res = app.clone().oneshot(get("/app-123.js", None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    // API calls (no text/html in Accept) still get JSON.
    let res = app.clone().oneshot(get("/me", Some("*/*"))).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "application/json");
    // Razorpay's redirect after paying is a browser page load, but it must
    // reach the API (here: 503, payments off), never the web app.
    let res = app
        .clone()
        .oneshot(get("/payments/razorpay/callback?x=1", Some(html)))
        .await
        .unwrap();
    assert_ne!(res.status(), StatusCode::OK);
    std::fs::remove_dir_all(dist).unwrap();
}
