//! Phase 6: orders and friendships turn into notices, and friends' orders into
//! a timeline (design §6 row 3). Events go through the real outbox, NATS and
//! projector into real Cassandra.

mod common;

use std::{sync::Arc, time::Duration};

use adapters::{bus::EventBus, feeds::Feeds};
use api::router;
use axum::http::{Method, StatusCode};
use common::*;
use domain::{Event, UserId};
use projector::feed::{self, Feed};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::{sync::watch, task::JoinHandle};
use uuid::Uuid;

type Running = (watch::Sender<bool>, JoinHandle<()>);

struct Town {
    rig: Rig,
    feeds: Arc<Feeds>,
    feed: Arc<Feed>,
    bus: EventBus,
    owner: Person,
    shop: String,
    pid: String,
    projector: Option<Running>,
}

struct Person {
    cookie: String,
    id: String,
    email: String,
}

impl Person {
    fn uuid(&self) -> Uuid {
        Uuid::parse_str(&self.id).unwrap()
    }
}

async fn person(rig: &Rig, name: &str) -> Person {
    let cookie = signup(&rig.app).await;
    let (_, me) = call(&rig.app, Method::GET, "/me", Some(&cookie), None).await;
    let text = |k: &str| me[k].as_str().unwrap().to_owned();
    let body = json!({ "name": name });
    let (s, v) = call(&rig.app, Method::PUT, "/me/name", Some(&cookie), Some(body)).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{v}");
    Person {
        id: text("id"),
        email: text("email"),
        cookie,
    }
}

fn start(bus: &EventBus, feed: &Arc<Feed>) -> Option<Running> {
    let (tx, rx) = watch::channel(false);
    let (bus, feed) = (bus.clone(), feed.clone());
    let task = tokio::spawn(async move { feed::run(&bus, &feed, "feed", rx).await.unwrap() });
    Some((tx, task))
}

impl Town {
    async fn new(pool: PgPool) -> Town {
        let mut rig = rig_with(pool, true).await;
        let tag = format!("t{}", Uuid::now_v7().simple());
        let addr = env("CASSANDRA_ADDR");
        let feeds = Arc::new(Feeds::connect(&addr, &tag).await.unwrap());
        let nats = async_nats::connect(env("NATS_URL")).await.unwrap();
        let bus = EventBus::connect(nats, &tag).await.unwrap();
        rig.state.feeds = Some(feeds.clone());
        rig.app = router(rig.state.clone());
        let feed = Arc::new(Feed {
            feeds: Feeds::connect(&addr, &tag).await.unwrap(),
            pool: rig.state.pool.clone(),
        });
        let projector = start(&bus, &feed);
        let owner = person(&rig, "Sidhi").await;
        let (shop, pid) = stocked_shop(&rig.app, &owner.cookie, 90).await;
        Town {
            rig,
            feeds,
            feed,
            bus,
            owner,
            shop,
            pid,
            projector,
        }
    }

    async fn get(&self, who: &Person, path: &str) -> Value {
        let (s, v) = call(&self.rig.app, Method::GET, path, Some(&who.cookie), None).await;
        assert_eq!(s, StatusCode::OK, "{path}: {v}");
        v
    }

    async fn ok(&self, who: &Person, m: Method, path: &str, body: Value) {
        let (s, v) = call(&self.rig.app, m, path, Some(&who.cookie), Some(body)).await;
        assert!(s.is_success(), "{path}: {s} {v}");
    }

    /// Lets every event so far reach Cassandra.
    async fn settle(&self) {
        let pool = &self.rig.state.pool;
        while relay::run_once(pool, &self.bus, 100).await.unwrap() > 0 {}
        let js = self.bus.jetstream();
        let stream = js.get_stream(self.bus.stream_name()).await.unwrap();
        for _ in 0..100 {
            let info = stream.consumer_info("feed").await;
            if info.is_ok_and(|i| i.num_pending == 0 && i.num_ack_pending == 0) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the inbox never caught up");
    }

    /// One field of every entry on a page, in order.
    async fn column(&self, who: &Person, path: &str, field: &str) -> Vec<String> {
        let page = self.get(who, path).await;
        let items = page["items"].as_array().unwrap();
        let text = |i: &Value| i[field].as_str().unwrap().to_owned();
        items.iter().map(text).collect()
    }

    /// What someone's inbox says, newest first.
    async fn told(&self, who: &Person) -> Vec<String> {
        self.column(who, "/inbox", "text").await
    }

    /// Who the timeline shows, newest first.
    async fn timeline(&self, who: &Person) -> Vec<String> {
        self.column(who, "/feed", "friend").await
    }

    async fn unread(&self, who: &Person) -> i64 {
        let v = self.get(who, "/inbox/unread").await;
        v["count"].as_i64().unwrap()
    }

    async fn seen(&self, who: &Person, up_to: &Value) {
        let body = json!({ "up_to": up_to });
        self.ok(who, Method::POST, "/inbox/seen", body).await;
    }

    async fn order(&self, who: &Person) -> Value {
        let (s, v) = checkout(&self.rig.app, &who.cookie, &self.shop, &self.pid, 1).await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        v["order"].clone()
    }

    async fn pay(&self, order: &Value) {
        let payment = format!("pay_{}", order["id"].as_str().unwrap());
        callback(&self.rig, order, &payment, KEY_SECRET).await;
    }

    /// The shop does something with an order.
    async fn shop_does(&self, what: &str, order: &Value, body: Value) {
        let oid = order["id"].as_str().unwrap();
        let path = format!("/shops/{}/orders/{oid}/{what}", self.shop);
        self.ok(&self.owner, Method::POST, &path, body).await;
    }

    async fn deliver(&self, who: &Person, order: &Value) {
        let oid = order["id"].as_str().unwrap();
        let code = code(&self.rig.app, &who.cookie, oid).await;
        self.shop_does("deliver", order, json!({ "code": code }))
            .await;
    }

    async fn eat(&self, who: &Person) {
        let order = self.order(who).await;
        self.pay(&order).await;
        self.deliver(who, &order).await;
    }

    async fn hire(&self, who: &Person) {
        let path = format!("/shops/{}/members", self.shop);
        let body = json!({"email": who.email, "role": "staff"});
        self.ok(&self.owner, Method::POST, &path, body).await;
    }

    async fn ask(&self, from: &Person, to: &Person) {
        let body = json!({ "email": to.email });
        self.ok(from, Method::POST, "/friends/requests", body).await;
    }

    async fn accept(&self, who: &Person, from: &Person) {
        let path = format!("/friends/requests/{}/accept", from.id);
        self.ok(who, Method::POST, &path, json!({})).await;
    }

    async fn share(&self, who: &Person, on: bool) {
        let body = json!({ "on": on });
        self.ok(who, Method::PUT, "/me/sharing", body).await;
    }

    /// Stops the projector, clears Cassandra, and replays everything.
    async fn rebuild(&mut self) {
        let (stop, task) = self.projector.take().unwrap();
        stop.send(true).unwrap();
        task.await.unwrap();
        feed::rebuild(&self.bus, &self.feed, "feed").await.unwrap();
        self.projector = start(&self.bus, &self.feed);
        self.settle().await;
    }

    async fn cleanup(self) {
        self.feeds.drop_keyspace().await.unwrap();
        let js = self.bus.jetstream();
        js.delete_stream(self.bus.stream_name()).await.unwrap();
        self.rig.cleanup().await;
    }
}

const PAID: &str = "New paid order at Sidhi Florals.";
const ON_THE_WAY: &str = "Your order from Sidhi Florals is on its way.";
const DELIVERED: &str = "Your order from Sidhi Florals was delivered.";
const CANCELLED: &str =
    "Your order from Sidhi Florals was cancelled. Anything you paid will be refunded.";
const DONT_PREPARE: &str = "A paid order at Sidhi Florals was cancelled. Don't prepare it.";
const NOTHING: [&str; 0] = [];

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn an_order_tells_the_customer_and_everyone_at_the_shop(pool: PgPool) {
    let mut t = Town::new(pool).await;
    let customer = person(&t.rig, "Rajiv").await;
    let (staff, newcomer) = (person(&t.rig, "Asha").await, person(&t.rig, "Late").await);
    t.hire(&staff).await;

    let order = t.order(&customer).await;
    t.settle().await;
    assert_eq!(t.told(&customer).await, NOTHING);
    assert_eq!(t.told(&t.owner).await, NOTHING, "not paid yet");
    t.pay(&order).await;
    t.settle().await;
    assert_eq!(t.told(&t.owner).await, [PAID]);
    assert_eq!(t.told(&staff).await, [PAID]);

    let oid = order["id"].as_str().unwrap();
    let leaving = json!({"id": oid, "shop_id": t.shop, "customer_id": customer.id});
    let event = Event::new("order.out_for_delivery", Uuid::now_v7(), leaving);
    t.bus.publish(&event).await.unwrap();
    t.bus.publish(&event).await.unwrap(); // NATS may send one twice
    t.deliver(&customer, &order).await;
    t.settle().await;
    assert_eq!(t.told(&customer).await, [DELIVERED, ON_THE_WAY]);
    let page = t.get(&customer, "/inbox").await;
    assert_eq!(page["items"][0]["link"], format!("/orders/{oid}"));
    assert_eq!(page["next"], Value::Null);

    // Reading: up to what was on screen, and never back again.
    let (newest, older) = (&page["items"][0]["at"], &page["items"][1]["at"]);
    assert_eq!(t.unread(&customer).await, 2);
    t.seen(&customer, older).await;
    assert_eq!(t.unread(&customer).await, 1);
    t.seen(&customer, newest).await;
    t.seen(&customer, older).await;
    assert_eq!(t.unread(&customer).await, 0);
    let page = t.get(&customer, "/inbox").await;
    assert_eq!(page["items"][0]["new"], false);
    t.seen(&staff, &json!("2099-01-01T00:00:00Z")).await;
    assert_eq!(t.unread(&staff).await, 0);

    // A rebuild tells nobody twice and keeps what was read. Someone who joined
    // later isn't told about orders from before.
    t.hire(&newcomer).await;
    let later = "update shop_members set added_at = now() + interval '1 hour' where user_id = $1";
    sqlx::query(later)
        .bind(newcomer.uuid())
        .execute(&t.rig.state.pool)
        .await
        .unwrap();
    t.rebuild().await;
    assert_eq!(t.told(&customer).await, [DELIVERED, ON_THE_WAY]);
    assert_eq!(t.unread(&customer).await, 0);
    assert_eq!(t.told(&t.owner).await, [PAID]);
    assert_eq!(t.told(&newcomer).await, NOTHING);

    // Saying "read up to 2099" didn't swallow what came after it.
    let next = t.order(&customer).await;
    t.pay(&next).await;
    t.settle().await;
    assert_eq!(t.unread(&staff).await, 1);
    t.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn cancelled_orders_reach_the_right_people_once(pool: PgPool) {
    let t = Town::new(pool).await;
    let customer = person(&t.rig, "Rajiv").await;
    let unpaid = t.order(&customer).await;
    let path = format!("/orders/{}/cancel", unpaid["id"].as_str().unwrap());
    t.ok(&customer, Method::POST, &path, json!({})).await;
    t.settle().await;
    assert_eq!(t.told(&customer).await, [CANCELLED]);
    assert_eq!(t.told(&t.owner).await, NOTHING, "never heard of it");

    let paid = t.order(&customer).await;
    t.pay(&paid).await;
    t.shop_does("cancel", &paid, json!({})).await;
    t.settle().await;
    assert_eq!(t.told(&customer).await, [CANCELLED, CANCELLED]);
    assert_eq!(t.told(&t.owner).await, [DONT_PREPARE, PAID]);

    // The owner orders from their own shop: one notice about it, not two.
    let own = t.order(&t.owner).await;
    t.pay(&own).await;
    t.shop_does("cancel", &own, json!({})).await;
    t.settle().await;
    let want = [CANCELLED, PAID, DONT_PREPARE, PAID];
    assert_eq!(t.told(&t.owner).await, want);
    t.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn friend_requests_are_told_once_and_holds_are_never_explained(pool: PgPool) {
    let t = Town::new(pool).await;
    let (me, priya) = (person(&t.rig, "Rajiv").await, person(&t.rig, "Priya").await);
    t.ask(&me, &priya).await;
    t.ask(&me, &priya).await; // still waiting: not news
    t.settle().await;
    assert_eq!(t.told(&priya).await, ["Rajiv wants to be friends."]);
    t.accept(&priya, &me).await;
    t.settle().await;
    assert_eq!(t.told(&me).await, ["You and Priya are friends now."]);
    assert_eq!(t.told(&priya).await[0], "You and Rajiv are friends now.");

    sqlx::query("update users set is_admin = true where id = $1")
        .bind(t.owner.uuid())
        .execute(&t.rig.state.pool)
        .await
        .unwrap();
    let flag = json!({"email": me.email, "reason": "Refused three orders"});
    t.ok(&t.owner, Method::POST, "/admin/flags", flag).await;
    let held = t.order(&me).await;
    assert_eq!(held["status"], "held");
    t.settle().await;
    assert_eq!(t.told(&me).await.len(), 1, "nothing about the flag or hold");
    let path = format!("/admin/holds/{}/approve", held["id"].as_str().unwrap());
    t.ok(&t.owner, Method::POST, &path, json!({})).await;
    t.settle().await;
    let approved = "Your order from Sidhi Florals is approved. Pay within 30 minutes to keep it.";
    assert_eq!(t.told(&me).await[0], approved);
    t.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn the_timeline_shows_only_what_friends_share_right_now(pool: PgPool) {
    let t = Town::new(pool).await;
    let (me, priya) = (person(&t.rig, "Rajiv").await, person(&t.rig, "Priya").await);
    let stranger = person(&t.rig, "Stranger").await;
    t.ask(&me, &priya).await;
    t.accept(&priya, &me).await;
    t.eat(&priya).await; // before sharing
    t.share(&priya, true).await;
    t.share(&stranger, true).await;
    t.eat(&stranger).await;
    t.settle().await;
    assert_eq!(t.timeline(&me).await, NOTHING);

    t.eat(&priya).await;
    t.settle().await;
    assert_eq!(t.timeline(&me).await, ["Priya"]);
    let page = t.get(&me, "/feed").await;
    let item = page["items"][0].as_object().unwrap();
    let mut fields: Vec<&String> = item.keys().collect();
    fields.sort();
    assert_eq!(fields, ["at", "friend", "shop", "shop_id"], "nothing more");
    assert_eq!(item["shop"], "Sidhi Florals");

    // Off hides it at once, and on again doesn't bring it back, though the
    // projector hasn't heard about either yet.
    t.share(&priya, false).await;
    assert_eq!(t.timeline(&me).await, NOTHING);
    t.share(&priya, true).await;
    assert_eq!(t.timeline(&me).await, NOTHING);
    t.settle().await;
    let who = [UserId(priya.uuid())];
    let kept = t.feeds.activity(&who, None, 9).await.unwrap();
    assert_eq!(kept, [], "deleted, not only hidden");

    t.eat(&priya).await;
    t.settle().await;
    assert_eq!(t.timeline(&me).await, ["Priya"]);
    let path = format!("/friends/{}", priya.id);
    t.ok(&me, Method::DELETE, &path, json!({})).await;
    assert_eq!(t.timeline(&me).await, NOTHING, "not friends any more");
    t.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn inboxes_need_a_login_a_real_page_and_cassandra(pool: PgPool) {
    let mut t = Town::new(pool).await;
    let app = &t.rig.app;
    for path in ["/inbox", "/inbox/unread", "/feed"] {
        let (s, _) = call(app, Method::GET, path, None, None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{path}");
    }
    let mine = Some(t.owner.cookie.as_str());
    for path in ["/inbox?before=x", "/feed?before=1_2"] {
        let (s, v) = call(app, Method::GET, path, mine, None).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(v["error"], "bad_page");
    }
    t.rig.state.feeds = None;
    let off = router(t.rig.state.clone());
    for path in ["/inbox", "/inbox/unread", "/feed"] {
        let (s, v) = call(&off, Method::GET, path, mine, None).await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{path}");
        assert_eq!(v["error"], "inbox_unavailable");
    }
    t.cleanup().await;
}
