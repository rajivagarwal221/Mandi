//! The rider app's buffer and API client, against a pretend Mandi API.

use std::sync::{Arc, Mutex};

use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use chrono::{Duration, SubsecRound, Utc};
use domain::Ping;
use rider_core::{Fail, Rider};
use serde_json::{Value, json};

#[derive(Default)]
struct Server {
    /// What to answer to pings; 200 unless set.
    ping_status: Option<u16>,
    batches: Vec<Vec<Ping>>,
}

type Shared = Arc<Mutex<Server>>;

async fn serve() -> (String, Shared) {
    let state = Shared::default();
    let s = state.clone();
    let app = Router::new()
        .route(
            "/auth/login",
            post(|Json(b): Json<Value>| async move {
                if b["password"] != "right" {
                    let body = json!({"error": "invalid_credentials", "message": "Email or password is incorrect."});
                    return (StatusCode::UNAUTHORIZED, Json(body)).into_response();
                }
                let cookie = format!("mandi_session=tok-{}; HttpOnly; Path=/", b["email"].as_str().unwrap());
                ([(header::SET_COOKIE, cookie)], Json(json!({}))).into_response()
            }),
        )
        .route("/auth/logout", post(|| async { StatusCode::NO_CONTENT }))
        .route(
            "/riders/me",
            get(|h: HeaderMap| async move {
                match h.get("authorization").and_then(|v| v.to_str().ok()) {
                    Some("Bearer tok-ravi@x.com") => {
                        Json(json!({"name": "Ravi", "on_duty": true, "earned_paise": 3000, "job": null})).into_response()
                    }
                    Some(_) => (StatusCode::NOT_FOUND, Json(json!({"message": "Not found."}))).into_response(),
                    None => StatusCode::UNAUTHORIZED.into_response(),
                }
            }),
        )
        .route(
            "/riders/me/pings",
            post(move |Json(b): Json<Value>| async move {
                let mut s = s.lock().unwrap();
                if let Some(code) = s.ping_status {
                    return (StatusCode::from_u16(code).unwrap(), Json(json!({"message": "no"})));
                }
                s.batches.push(serde_json::from_value(b["pings"].clone()).unwrap());
                (StatusCode::OK, Json(json!({"stored": 1})))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, state)
}

fn ping(secs_ago: i64) -> Ping {
    Ping {
        at: (Utc::now() - Duration::seconds(secs_ago)).trunc_subsecs(3),
        lat: 19.06,
        lon: 72.83,
        accuracy_m: Some(8.0),
    }
}

#[tokio::test]
async fn pings_wait_offline_then_go_in_order_once() {
    let (url, server) = serve().await;
    let r = Rider::in_memory(&url).unwrap();
    r.login("ravi@x.com", "right").await.unwrap();
    let (a, b) = (ping(20), ping(10));
    r.save_ping(&a).unwrap();
    r.save_ping(&b).unwrap();

    // The API is struggling: nothing is lost.
    server.lock().unwrap().ping_status = Some(503);
    assert!(r.upload().await.is_err());
    assert_eq!(r.waiting().unwrap(), 2);

    server.lock().unwrap().ping_status = None;
    assert_eq!(r.upload().await.unwrap(), 2);
    assert_eq!(server.lock().unwrap().batches, [vec![a, b]]);
    assert_eq!((r.waiting().unwrap(), r.upload().await.unwrap()), (0, 0));
}

#[tokio::test]
async fn a_long_queue_goes_in_batches_and_old_pings_are_dropped() {
    let (url, server) = serve().await;
    let r = Rider::in_memory(&url).unwrap();
    r.login("ravi@x.com", "right").await.unwrap();
    r.save_ping(&ping(25 * 3600)).unwrap(); // the API refuses these anyway
    for n in 0..450 {
        r.save_ping(&ping(450 - n)).unwrap();
    }
    assert_eq!(r.upload().await.unwrap(), 450);
    let sizes: Vec<usize> = server
        .lock()
        .unwrap()
        .batches
        .iter()
        .map(Vec::len)
        .collect();
    assert_eq!(sizes, [200, 200, 50]);
}

#[tokio::test]
async fn being_logged_out_and_unreachable_are_told_apart() {
    let (url, server) = serve().await;
    let r = Rider::in_memory(&url).unwrap();
    assert!(matches!(r.me().await, Err(Fail::LoggedOut)));
    let wrong = r.login("ravi@x.com", "wrong").await;
    assert!(matches!(wrong, Err(Fail::Refused(m)) if m == "Email or password is incorrect."));
    r.login("ravi@x.com", "right").await.unwrap();
    let me = r.me().await.unwrap().unwrap();
    assert_eq!(
        (me.name.as_str(), me.on_duty, me.earned_paise),
        ("Ravi", true, Some(3_000))
    );

    // An expired session logs the app out but keeps the pings for next time.
    r.save_ping(&ping(1)).unwrap();
    server.lock().unwrap().ping_status = Some(401);
    assert!(matches!(r.upload().await, Err(Fail::LoggedOut)));
    assert!(!r.logged_in().unwrap());
    assert_eq!(r.waiting().unwrap(), 1);
    r.login("ravi@x.com", "right").await.unwrap();
    assert_eq!(r.waiting().unwrap(), 1);
    // Someone else on the same phone never sends the last rider's movements.
    r.login("new@x.com", "right").await.unwrap();
    assert_eq!(r.waiting().unwrap(), 0);
    assert!(
        r.me().await.unwrap().is_none(),
        "not signed up as a rider yet"
    );

    let nowhere = Rider::in_memory("http://127.0.0.1:1").unwrap();
    assert!(matches!(
        nowhere.login("a@x.com", "right").await,
        Err(Fail::Offline)
    ));
}
