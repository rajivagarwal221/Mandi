//! Phase 5b: contacts suggest friends, they accept, and shops they order from
//! show up as picks (design §7.7). Events go through the real outbox, NATS and
//! projector into real Neo4j.

mod common;

use std::time::Duration;

use adapters::{bus::EventBus, phones::PhoneCodes, social::Social};
use api::router;
use axum::http::{Method, StatusCode};
use common::*;
use domain::Phone;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::watch;
use uuid::Uuid;

struct Town {
    rig: Rig,
    social: Social,
    bus: EventBus,
    owner: String,
    shop: String,
    pid: String,
    _projector: watch::Sender<bool>,
}

struct Person {
    cookie: String,
    id: String,
    email: String,
}

impl Town {
    async fn new(pool: PgPool) -> Town {
        let mut rig = rig_with(pool, true).await;
        let tag = format!("t{}", Uuid::now_v7().simple());
        let (user, password) = (env("NEO4J_USER"), env("NEO4J_PASSWORD"));
        let social = Social::connect(&env("NEO4J_URL"), &user, &password, &tag)
            .await
            .unwrap();
        let nats = async_nats::connect(env("NATS_URL")).await.unwrap();
        let bus = EventBus::connect(nats, &tag).await.unwrap();
        let redis = redis::Client::open(env("REDIS_URL")).unwrap();
        let conn = redis.get_connection_manager().await.unwrap();
        rig.state.social = Some(social.clone());
        rig.state.phones = PhoneCodes::new(conn, &format!("test:{tag}"));
        rig.app = router(rig.state.clone());
        let (tx, rx) = watch::channel(false);
        let (b, s) = (bus.clone(), social.clone());
        tokio::spawn(async move { projector::social::run(&b, &s, "social", rx).await.unwrap() });
        let owner = signup(&rig.app).await;
        let (shop, pid) = stocked_shop(&rig.app, &owner, 90).await;
        Town {
            rig,
            social,
            bus,
            owner,
            shop,
            pid,
            _projector: tx,
        }
    }

    async fn call(&self, who: &Person, m: Method, path: &str, body: Value) -> (StatusCode, Value) {
        call(&self.rig.app, m, path, Some(&who.cookie), Some(body)).await
    }

    /// Does something that should simply work.
    async fn ok(&self, who: &Person, m: Method, path: &str, body: Value) {
        let (s, v) = self.call(who, m, path, body).await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{path}: {v}");
    }

    async fn person(&self, name: &str) -> Person {
        let cookie = signup(&self.rig.app).await;
        let (_, me) = call(&self.rig.app, Method::GET, "/me", Some(&cookie), None).await;
        let text = |k: &str| me[k].as_str().unwrap().to_owned();
        let p = Person {
            cookie,
            id: text("id"),
            email: text("email"),
        };
        self.ok(&p, Method::PUT, "/me/name", json!({"name": name}))
            .await;
        p
    }

    /// As if the bot had given them a code for this number.
    async fn verify(&self, who: &Person, phone: &str, discoverable: bool) {
        let code = self
            .rig
            .state
            .phones
            .issue(&Phone::parse(phone).unwrap())
            .await
            .unwrap();
        let body = json!({"code": code, "discoverable": discoverable});
        self.ok(who, Method::POST, "/me/phone", body).await;
    }

    async fn befriend(&self, a: &Person, b: &Person) {
        self.ok(
            a,
            Method::POST,
            "/friends/requests",
            json!({"user_id": b.id}),
        )
        .await;
        self.ok(
            b,
            Method::POST,
            &format!("/friends/requests/{}/accept", a.id),
            json!({}),
        )
        .await;
    }

    async fn share(&self, who: &Person, on: bool) {
        self.ok(who, Method::PUT, "/me/sharing", json!({"on": on}))
            .await;
    }

    /// Orders, pays, and the shop delivers.
    async fn eat(&self, who: &Person) {
        let (app, shop) = (&self.rig.app, &self.shop);
        let (s, v) = checkout(app, &who.cookie, shop, &self.pid, 1).await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        let oid = v["order"]["id"].as_str().unwrap();
        callback(&self.rig, &v["order"], &format!("pay_{oid}"), KEY_SECRET).await;
        let body = json!({"code": code(app, &who.cookie, oid).await});
        let path = format!("/shops/{shop}/orders/{oid}/deliver");
        let (s, v) = call(app, Method::POST, &path, Some(&self.owner), Some(body)).await;
        assert_eq!(s, StatusCode::OK, "{v}");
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
            let info = stream.consumer_info("social").await;
            if info.is_ok_and(|i| i.num_pending == 0 && i.num_ack_pending == 0) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the graph never caught up");
    }

    async fn picks(&self, who: &Person) -> Value {
        let (s, v) = call(
            &self.rig.app,
            Method::GET,
            "/picks",
            Some(&who.cookie),
            None,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v
    }

    async fn cleanup(self) {
        self.social.clear().await.unwrap();
        self.bus
            .jetstream()
            .delete_stream(self.bus.stream_name())
            .await
            .unwrap();
        self.rig.cleanup().await;
    }
}

fn hash(phone: &str) -> String {
    Phone::parse(phone).unwrap().hash()
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn contacts_become_friends_and_their_orders_become_picks(pool: PgPool) {
    let t = Town::new(pool).await;
    let (me, priya) = (t.person("Rajiv").await, t.person("Priya").await);
    let (rohan, hidden) = (t.person("Rohan").await, t.person("Hidden").await);
    t.verify(&priya, "98765 00001", true).await;
    t.verify(&rohan, "98765 00002", true).await;
    t.verify(&hidden, "98765 00003", false).await;

    let contacts = ["9876500001", "9876500002", "9876500003", "9876500004"].map(hash);
    let (s, found) = t
        .call(
            &me,
            Method::POST,
            "/friends/match",
            json!({"hashes": contacts}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        found,
        json!([{"id": priya.id, "name": "Priya"}, {"id": rohan.id, "name": "Rohan"}])
    );
    // Finding someone doesn't make them a friend; they have to say yes.
    t.ok(
        &me,
        Method::POST,
        "/friends/requests",
        json!({"user_id": priya.id}),
    )
    .await;
    let (_, page) = t.call(&priya, Method::GET, "/friends", json!({})).await;
    assert_eq!(page["asking"][0]["name"], "Rajiv");
    assert_eq!(
        (&page["friends"], &page["phone"]),
        (&json!([]), &json!("+91 ••••• •0001"))
    );
    t.ok(
        &priya,
        Method::POST,
        &format!("/friends/requests/{}/accept", me.id),
        json!({}),
    )
    .await;
    t.befriend(&me, &rohan).await;

    t.eat(&priya).await; // before she shares: never shown
    t.settle().await;
    assert_eq!(t.picks(&me).await, json!({"friends": [], "circle": []}));
    t.share(&priya, true).await;
    t.settle().await;
    assert_eq!(
        t.picks(&me).await["friends"],
        json!([]),
        "switching on shows nothing old"
    );
    t.eat(&priya).await;
    t.share(&rohan, true).await;
    t.eat(&rohan).await;
    t.settle().await;
    let v = t.picks(&me).await;
    let pick = &v["friends"][0];
    assert_eq!(
        (&pick["shop"], &pick["friend"], &pick["others"]),
        (&json!("Sidhi Florals"), &json!("Rohan"), &json!(1))
    );
    let mut fields: Vec<&String> = pick.as_object().unwrap().keys().collect();
    fields.sort();
    assert_eq!(
        fields,
        ["friend", "last", "others", "shop", "shop_id"],
        "nothing more about the order"
    );
    assert_eq!(
        t.picks(&hidden).await["friends"],
        json!([]),
        "not their friend"
    );

    // All of this holds at once, without waiting for the graph to catch up.
    t.share(&rohan, false).await;
    let v = t.picks(&me).await;
    assert_eq!(
        (&v["friends"][0]["friend"], &v["friends"][0]["others"]),
        (&json!("Priya"), &json!(0))
    );
    t.ok(
        &me,
        Method::DELETE,
        &format!("/friends/{}", priya.id),
        json!({}),
    )
    .await;
    assert_eq!(t.picks(&me).await["friends"], json!([]));
    t.settle().await;
    t.share(&rohan, true).await;
    t.settle().await;
    assert_eq!(
        t.picks(&me).await["friends"],
        json!([]),
        "his old orders were forgotten"
    );

    // Shops that don't deliver where I order from aren't suggested.
    t.eat(&rohan).await;
    t.settle().await;
    assert_eq!(t.picks(&me).await["friends"].as_array().unwrap().len(), 1);
    t.eat(&me).await;
    sqlx::query("update shops set location = st_point(73.85, 18.52, 4326)")
        .execute(&t.rig.state.pool)
        .await
        .unwrap();
    assert_eq!(t.picks(&me).await["friends"], json!([]));
    t.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn strangers_are_counted_but_never_named(pool: PgPool) {
    let t = Town::new(pool).await;
    let (me, friend) = (t.person("Me").await, t.person("Friend").await);
    t.befriend(&me, &friend).await;
    let mut strangers = vec![];
    for name in ["Xavier", "Yash", "Zoya"] {
        let s = t.person(name).await;
        t.befriend(&friend, &s).await;
        t.share(&s, true).await;
        strangers.push(s);
    }
    for s in &strangers[..2] {
        t.eat(s).await;
    }
    t.settle().await;
    assert_eq!(
        t.picks(&me).await,
        json!({"friends": [], "circle": []}),
        "two could be guessed"
    );
    t.eat(&strangers[2]).await;
    t.settle().await;
    let want = json!({"friends": [], "circle": [{"shop": "Sidhi Florals", "shop_id": t.shop}]});
    assert_eq!(t.picks(&me).await, want);
    // One of them stops sharing: back under three, at once.
    t.share(&strangers[0], false).await;
    assert_eq!(t.picks(&me).await["circle"], json!([]));
    t.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn nothing_can_be_guessed_or_harvested(pool: PgPool) {
    let t = Town::new(pool).await;
    let (me, other) = (t.person("Me").await, t.person("Other").await);
    let ask = json!({"email": other.email});
    let nameless = Person {
        cookie: signup(&t.rig.app).await,
        id: String::new(),
        email: String::new(),
    };
    let (s, v) = t
        .call(&nameless, Method::POST, "/friends/requests", ask.clone())
        .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("name_needed"))
    );

    // A real account, no account and myself all look the same.
    let nobody = json!({"email": "nobody@x.com"});
    for body in [
        ask,
        nobody.clone(),
        json!({"email": me.email}),
        json!({"user_id": Uuid::now_v7()}),
    ] {
        let got = t.call(&me, Method::POST, "/friends/requests", body).await;
        assert_eq!(got, (StatusCode::NO_CONTENT, Value::Null));
    }
    for _ in 4..20 {
        t.ok(&me, Method::POST, "/friends/requests", nobody.clone())
            .await;
    }
    let (s, v) = t.call(&me, Method::POST, "/friends/requests", nobody).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::TOO_MANY_REQUESTS, Some("too_many_requests"))
    );

    let many = vec!["0".repeat(64); 2_001];
    let (s, v) = t
        .call(&me, Method::POST, "/friends/match", json!({"hashes": many}))
        .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("too_many_contacts"))
    );
    for n in 0..4 {
        let (s, _) = t
            .call(
                &me,
                Method::POST,
                "/friends/match",
                json!({"hashes": &many[..2_000]}),
            )
            .await;
        let want = if n < 3 {
            StatusCode::OK
        } else {
            StatusCode::TOO_MANY_REQUESTS
        };
        assert_eq!(s, want, "try {n}");
    }

    // Guessing codes is cut off, and a right one doesn't buy more guesses.
    t.verify(&me, "98765 00001", false).await;
    let guess = json!({"code": "00000000", "discoverable": true});
    for _ in 1..5 {
        let (s, v) = t.call(&me, Method::POST, "/me/phone", guess.clone()).await;
        assert_eq!(
            (s, v["error"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("wrong_phone_code"))
        );
    }
    let (s, v) = t.call(&me, Method::POST, "/me/phone", guess).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("code_locked"))
    );

    let (s, _) = t
        .call(&me, Method::PUT, "/me/name", json!({"name": "a\nb"}))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, v) = t
        .call(&other, Method::PUT, "/me/discoverable", json!({"on": true}))
        .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("no_phone"))
    );
    // Only someone who was asked can accept.
    let path = format!("/friends/requests/{}/accept", other.id);
    assert_eq!(
        t.call(&me, Method::POST, &path, json!({})).await.0,
        StatusCode::NOT_FOUND
    );

    let id = &other.id;
    for (m, path) in [
        (Method::GET, "/friends".to_owned()),
        (Method::GET, "/picks".to_owned()),
        (Method::POST, "/friends/match".to_owned()),
        (Method::POST, "/friends/requests".to_owned()),
        (Method::POST, format!("/friends/requests/{id}/accept")),
        (Method::POST, format!("/friends/requests/{id}/decline")),
        (Method::DELETE, format!("/friends/{id}")),
        (Method::PUT, "/me/name".to_owned()),
        (Method::PUT, "/me/sharing".to_owned()),
        (Method::PUT, "/me/discoverable".to_owned()),
        (Method::POST, "/me/phone".to_owned()),
        (Method::DELETE, "/me/phone".to_owned()),
    ] {
        let (s, _) = call(&t.rig.app, m.clone(), &path, None, Some(json!({}))).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{m} {path}");
    }
    t.cleanup().await;
}
