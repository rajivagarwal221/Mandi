//! Phase 5a: a simulated fraud ring gets held, honest neighbours don't, and
//! admins decide (design §7.6). Events go through the real outbox, NATS and
//! projector into real Neo4j.

mod common;

use std::time::Duration;

use adapters::{bus::EventBus, graph::Graph};
use api::{BIG_SPEND_PAISE, Fraud, router};
use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use common::*;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::watch;
use tower::ServiceExt;
use uuid::Uuid;

struct Town {
    rig: Rig,
    graph: Graph,
    bus: EventBus,
    admin: String,
    shop: String,
    pid: String,
    _projector: watch::Sender<bool>,
}

/// Where someone orders from: their login, their browser and their address.
struct Person {
    cookie: String,
    email: String,
    device: Uuid,
    address: &'static str,
}

impl Town {
    async fn new(pool: PgPool) -> Town {
        let mut rig = rig_with(pool, true).await;
        let tag = format!("t{}", Uuid::now_v7().simple());
        let (user, password) = (env("NEO4J_USER"), env("NEO4J_PASSWORD"));
        let graph = Graph::connect(&env("NEO4J_URL"), &user, &password, &tag)
            .await
            .unwrap();
        let nats = async_nats::connect(env("NATS_URL")).await.unwrap();
        let bus = EventBus::connect(nats, &tag).await.unwrap();
        rig.state.fraud = Some(Fraud {
            graph: graph.clone(),
            key: "k".repeat(64),
        });
        rig.app = router(rig.state.clone());
        let (tx, rx) = watch::channel(false);
        let (b, g) = (bus.clone(), graph.clone());
        tokio::spawn(async move { projector::graph::run(&b, &g, "graph", rx).await.unwrap() });
        let (owner, admin) = (signup(&rig.app).await, signup(&rig.app).await);
        let (shop, pid) = stocked_shop(&rig.app, &owner, 90).await;
        let admins = "update users set is_admin = true where email = $1";
        sqlx::query(admins)
            .bind(email(&rig, &admin).await)
            .execute(&rig.state.pool)
            .await
            .unwrap();
        Town {
            rig,
            graph,
            bus,
            admin,
            shop,
            pid,
            _projector: tx,
        }
    }

    async fn person(&self, device: Uuid, address: &'static str) -> Person {
        let cookie = signup(&self.rig.app).await;
        let email = email(&self.rig, &cookie).await;
        Person {
            cookie,
            email,
            device,
            address,
        }
    }

    /// Orders `qty` roses at ₹450. Returns the order and its payment page.
    async fn buy(&self, who: &Person, qty: i64) -> (Value, Value) {
        let path = format!("/cart/{}", self.shop);
        let put = json!({"product_id": self.pid, "qty": qty});
        call(
            &self.rig.app,
            Method::PUT,
            &path,
            Some(&who.cookie),
            Some(put),
        )
        .await;
        let req = Request::post(format!("{path}/checkout"))
            .header(
                header::COOKIE,
                format!("{}; mandi_device={}", who.cookie, who.device),
            )
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"address": who.address, "lat": 19.07, "lon": 72.85}).to_string(),
            ))
            .unwrap();
        let (s, v, _) = send(&self.rig.app, req).await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        (v["order"].clone(), v["payment_url"].clone())
    }

    /// Lets every event so far reach the graph.
    async fn settle(&self) {
        while relay::run_once(&self.rig.state.pool, &self.bus, 100)
            .await
            .unwrap()
            > 0
        {}
        let stream = self
            .bus
            .jetstream()
            .get_stream(self.bus.stream_name())
            .await
            .unwrap();
        for _ in 0..100 {
            let info = stream.consumer_info("graph").await;
            if info.is_ok_and(|i| i.num_pending == 0 && i.num_ack_pending == 0) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the graph never caught up");
    }

    async fn admin(&self, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        call(&self.rig.app, method, path, Some(&self.admin), body).await
    }

    async fn cleanup(self) {
        self.graph.clear().await.unwrap();
        self.bus
            .jetstream()
            .delete_stream(self.bus.stream_name())
            .await
            .unwrap();
        self.rig.cleanup().await;
    }
}

async fn email(rig: &Rig, cookie: &str) -> String {
    let (_, v) = call(&rig.app, Method::GET, "/me", Some(cookie), None).await;
    v["email"].as_str().unwrap().to_owned()
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn a_fraud_ring_is_held_and_its_neighbours_are_not(pool: PgPool) {
    let t = Town::new(pool).await;
    let (phone, laptop) = (Uuid::new_v4(), Uuid::new_v4());
    // Three accounts: the first two share a phone, the last two an address.
    let boss = t.person(phone, "Flat 9, Sea View").await;
    let second = t.person(phone, "12 Hill Road").await;
    let third = t.person(laptop, "12, hill road").await;
    let honest = t.person(Uuid::new_v4(), "4 Linking Road").await;
    for who in [&boss, &second, &third, &honest] {
        assert_eq!(t.buy(who, 1).await.0["status"], "awaiting_payment");
    }
    t.settle().await;
    // Nobody is flagged yet, so even big orders go through.
    assert_eq!(t.buy(&third, 5).await.0["status"], "awaiting_payment");

    let body = json!({"email": boss.email, "reason": "stolen card"});
    assert_eq!(
        t.admin(Method::POST, "/admin/flags", Some(body)).await.0,
        StatusCode::NO_CONTENT
    );
    t.settle().await;
    // `third` already spent over ₹2,000 today, so even a small order counts.
    let (held, url) = t.buy(&third, 1).await;
    assert_eq!((&held["status"], &url), (&json!("held"), &Value::Null));
    assert!(
        !held.to_string().contains("flagged"),
        "the customer isn't told why: {held}"
    );
    // `second` is one step from the flagged account, but is only buying a little.
    assert_eq!(t.buy(&second, 1).await.0["status"], "awaiting_payment");
    // The flagged account itself is always held, however small the order.
    assert_eq!(t.buy(&boss, 1).await.0["status"], "held");
    // An honest customer's big order goes straight through.
    let (fine, _) = t.buy(&honest, 5).await;
    assert!(fine["total_paise"].as_i64().unwrap() >= BIG_SPEND_PAISE);
    assert_eq!(fine["status"], "awaiting_payment");

    let (_, waiting) = t.admin(Method::GET, "/admin/holds", None).await;
    assert_eq!(waiting.as_array().unwrap().len(), 2);
    assert_eq!(waiting[0]["email"], third.email);
    assert!(
        waiting[0]["reason"]
            .as_str()
            .unwrap()
            .contains("2 steps away")
    );
    assert!(
        waiting[1]["reason"]
            .as_str()
            .unwrap()
            .contains("stolen card")
    );

    // Clearing the flag clears everyone it touched.
    let (_, flags) = t.admin(Method::GET, "/admin/flags", None).await;
    let path = format!("/admin/flags/{}", flags[0]["user_id"].as_str().unwrap());
    assert_eq!(
        t.admin(Method::DELETE, &path, None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        t.admin(Method::DELETE, &path, None).await.0,
        StatusCode::NOT_FOUND
    );
    t.settle().await;
    let fourth = t.person(laptop, "12 Hill Road").await;
    assert_eq!(t.buy(&fourth, 5).await.0["status"], "awaiting_payment");
    t.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn paying_from_a_flagged_upi_id_links_accounts(pool: PgPool) {
    let t = Town::new(pool).await;
    let boss = t.person(Uuid::new_v4(), "1 A Road").await;
    let other = t.person(Uuid::new_v4(), "2 B Road").await;
    t.rig.seen.lock().unwrap().upi = Some("Ring@upi".into());
    for (who, payment) in [(&boss, "pay_1"), (&other, "pay_2")] {
        let (order, _) = t.buy(who, 1).await;
        callback(&t.rig, &order, payment, KEY_SECRET).await;
    }
    let body = json!({"email": boss.email, "reason": "chargebacks"});
    t.admin(Method::POST, "/admin/flags", Some(body)).await;
    t.settle().await;
    assert_eq!(t.buy(&other, 5).await.0["status"], "held");
    t.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn admins_approve_or_reject_once(pool: PgPool) {
    let t = Town::new(pool).await;
    let who = t.person(Uuid::new_v4(), "1 A Road").await;
    let body = json!({"email": who.email, "reason": "test"});
    t.admin(Method::POST, "/admin/flags", Some(body)).await;
    let ((yes, _), (no, _)) = (t.buy(&who, 1).await, t.buy(&who, 2).await);
    let id = |o: &Value| o["id"].as_str().unwrap().to_owned();
    let path = |o: &Value, what: &str| format!("/admin/holds/{}/{what}", id(o));
    assert_eq!(stock(&t.rig.app, &t.shop).await, 87);

    // Only admins: not the customer, not a stranger, not somebody logged out.
    for cookie in [Some(who.cookie.as_str()), None] {
        for (m, p) in [
            (Method::GET, "/admin/holds".to_owned()),
            (Method::POST, path(&yes, "approve")),
            (Method::POST, path(&yes, "reject")),
            (Method::GET, "/admin/flags".to_owned()),
            (Method::DELETE, format!("/admin/flags/{}", Uuid::now_v7())),
        ] {
            let (s, _) = call(&t.rig.app, m, &p, cookie, None).await;
            let want = if cookie.is_some() {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::UNAUTHORIZED
            };
            assert_eq!(s, want, "{p}");
        }
    }
    // A held order can't be paid for, and the payment sweep leaves it alone.
    api::sweep_payments(&t.rig.state).await;
    assert_eq!(
        order_status(&t.rig.app, &who.cookie, &id(&yes)).await,
        "held"
    );

    // Two taps on Approve open one payment page.
    let links = t.rig.seen.lock().unwrap().links.len();
    let p = path(&yes, "approve");
    let (a, b) = tokio::join!(
        t.admin(Method::POST, &p, None),
        t.admin(Method::POST, &p, None)
    );
    let mut codes = [a.0.as_u16(), b.0.as_u16()];
    codes.sort();
    assert_eq!(codes, [200, 409]);
    assert_eq!(t.rig.seen.lock().unwrap().links.len(), links + 1);
    let (_, order) = call(
        &t.rig.app,
        Method::GET,
        &format!("/orders/{}", id(&yes)),
        Some(&who.cookie),
        None,
    )
    .await;
    assert_eq!(order["status"], "awaiting_payment");
    assert!(
        order["payment_url"]
            .as_str()
            .unwrap()
            .starts_with("https://")
    );
    callback(&t.rig, &order, "pay_1", KEY_SECRET).await;
    assert_eq!(
        order_status(&t.rig.app, &who.cookie, &id(&yes)).await,
        "paid"
    );

    assert_eq!(
        t.admin(Method::POST, &path(&no, "reject"), None).await.0,
        StatusCode::OK
    );
    let (s, v) = t.admin(Method::POST, &path(&no, "approve"), None).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("not_held"))
    );
    assert_eq!(stock(&t.rig.app, &t.shop).await, 89);
    assert!(
        t.rig.seen.lock().unwrap().refunds.is_empty(),
        "nothing was paid"
    );
    t.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn a_new_browser_gets_an_id_and_keeps_it(pool: PgPool) {
    let t = Town::new(pool).await;
    let who = t.person(Uuid::new_v4(), "1 A Road").await;
    let buy = async |cookies: String| {
        let put = json!({"product_id": t.pid, "qty": 1});
        call(
            &t.rig.app,
            Method::PUT,
            &format!("/cart/{}", t.shop),
            Some(&who.cookie),
            Some(put),
        )
        .await;
        let req = Request::post(format!("/cart/{}/checkout", t.shop))
            .header(header::COOKIE, cookies)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(drop_off().to_string()))
            .unwrap();
        let res = t.rig.app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
        let set = res
            .headers()
            .get(header::SET_COOKIE)
            .map(|v| v.to_str().unwrap().to_owned());
        res.into_body().collect().await.unwrap();
        set
    };
    let set = buy(who.cookie.clone()).await.unwrap();
    assert!(
        set.starts_with("mandi_device=") && set.contains("HttpOnly"),
        "{set}"
    );
    let device = set.split(';').next().unwrap();
    assert_eq!(buy(format!("{}; {device}", who.cookie)).await, None);
    // A made-up id is replaced.
    assert!(
        buy(format!("{}; mandi_device=me", who.cookie))
            .await
            .is_some()
    );
    t.cleanup().await;
}
