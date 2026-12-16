//! Selling and counting at the counter, online and off (design §7.8), on real
//! engines. The second half runs the counter app's own core against the API.

mod common;

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering::SeqCst},
    },
    time::Duration,
};

use api::router;
use axum::{
    Router,
    extract::Request,
    http::{Method, StatusCode},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, TimeDelta, Utc};
use common::*;
use domain::PaidBy;
use pos_core::{Fail, Item, Pos, SaleState, Screen};
use redis::AsyncCommands;
use serde_json::{Value, json};
use sqlx::PgPool;
use stockcount::{Count, Entry};
use uuid::Uuid;

fn sale(pid: &str, qty: i64, sold_at: DateTime<Utc>) -> Value {
    json!({
        "id": Uuid::now_v7(), "sold_at": sold_at, "paid_by": "cash",
        "lines": [{"product_id": pid, "title": "Red roses", "price_paise": 45000, "qty": qty}],
    })
}

async fn send_sales(app: &Router, who: &str, shop: &str, sales: &[Value]) -> (StatusCode, Value) {
    let path = format!("/shops/{shop}/pos/sales");
    let body = json!({ "sales": sales });
    call(app, Method::POST, &path, Some(who), Some(body)).await
}

/// A counter's copy of a count with one entry in it, ready to send.
fn counted(pid: &str, counter: u128, qty: i64, at: DateTime<Utc>) -> Vec<u8> {
    let mut c = Count::new();
    c.set(&Entry {
        product: pid.parse().unwrap(),
        counter: Uuid::from_u128(counter),
        qty,
        at_ms: at.timestamp_millis(),
    })
    .unwrap();
    c.save()
}

async fn send_count(
    app: &Router,
    who: &str,
    shop: &str,
    id: Option<&str>,
    doc: &[u8],
) -> (StatusCode, Value) {
    let path = format!("/shops/{shop}/pos/count");
    let body = json!({ "count_id": id, "doc": hex::encode(doc) });
    call(app, Method::POST, &path, Some(who), Some(body)).await
}

async fn finish(app: &Router, who: &str, shop: &str, id: &str) -> (StatusCode, Value) {
    let path = format!("/shops/{shop}/pos/count/{id}/finish");
    call(app, Method::POST, &path, Some(who), None).await
}

/// Counts `qty` at `at` and finishes; returns the one change.
async fn count_now(
    app: &Router,
    who: &str,
    shop: &str,
    pid: &str,
    qty: i64,
    at: DateTime<Utc>,
) -> Value {
    let (s, v) = send_count(app, who, shop, None, &counted(pid, 1, qty, at)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = finish(app, who, shop, v["count_id"].as_str().unwrap()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["result"][0].clone()
}

fn ago(secs: i64) -> DateTime<Utc> {
    Utc::now() - TimeDelta::seconds(secs)
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn a_sale_sent_many_times_counts_once(pool: PgPool) {
    let rig = rig_with(pool, false).await;
    let owner = signup(&rig.app).await;
    let (shop, pid) = stocked_shop(&rig.app, &owner, 10).await;
    let s = [sale(&pid, 3, Utc::now())];
    let sent =
        futures::future::join_all((0..6).map(|_| send_sales(&rig.app, &owner, &shop, &s))).await;
    let results: Vec<&str> = sent
        .iter()
        .map(|(_, v)| v["results"][0]["result"].as_str().unwrap())
        .collect();
    assert_eq!(results.iter().filter(|r| **r == "recorded").count(), 1);
    assert_eq!(results.iter().filter(|r| **r == "already").count(), 5);
    assert_eq!(stock(&rig.app, &shop).await, 7);

    let path = format!("/shops/{shop}/pos/sales");
    let (_, v) = call(&rig.app, Method::GET, &path, Some(&owner), None).await;
    let today = json!({"sales": 1, "cash_paise": 135_000, "upi_paise": 0});
    assert_eq!(v["today"], today);
    assert_eq!(v["latest"][0]["items"], "Red roses × 3");
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn selling_more_than_mandi_knew_of_is_accepted_and_told(pool: PgPool) {
    let rig = rig_with(pool, false).await;
    let owner = signup(&rig.app).await;
    let (shop, pid) = stocked_shop(&rig.app, &owner, 2).await;
    let (s, v) = send_sales(&rig.app, &owner, &shop, &[sale(&pid, 5, Utc::now())]).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["results"][0]["result"], "recorded");
    assert_eq!(v["results"][0]["short"], json!(["Red roses"]));
    assert_eq!(stock(&rig.app, &shop).await, 0);
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn a_bad_sale_holds_nothing_up_and_shops_stay_apart(pool: PgPool) {
    let rig = rig_with(pool, false).await;
    let (a, b) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop_a, rose_a) = stocked_shop(&rig.app, &a, 10).await;
    let (shop_b, rose_b) = stocked_shop(&rig.app, &b, 10).await;
    let good = sale(&rose_a, 1, Utc::now());
    let mut twisted = sale(&rose_a, 1, Utc::now());
    twisted["lines"][0]["qty"] = json!(-4);
    let (_, v) = send_sales(
        &rig.app,
        &a,
        &shop_a,
        &[
            json!("nonsense"),
            twisted,
            // Another shop's product: recorded as sold, their stock untouched.
            sale(&rose_b, 2, Utc::now()),
            good.clone(),
        ],
    )
    .await;
    let results: Vec<&Value> = v["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["result"])
        .collect();
    assert_eq!(results, ["refused", "refused", "recorded", "recorded"]);
    assert_eq!(stock(&rig.app, &shop_a).await, 9);
    assert_eq!(stock(&rig.app, &shop_b).await, 10);
    // Their shop can't learn about or reuse our sale.
    let (_, v) = send_sales(&rig.app, &b, &shop_b, std::slice::from_ref(&good)).await;
    assert_eq!(v["results"][0]["result"], "refused");

    let (s, _) = send_sales(&rig.app, &b, &shop_a, std::slice::from_ref(&good)).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = send_count(&rig.app, &b, &shop_a, None, &[]).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = send_sales(&rig.app, "mandi_session=made-up", &shop_a, &[good]).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let many = vec![sale(&rose_a, 1, Utc::now()); 51];
    let (s, v) = send_sales(&rig.app, &a, &shop_a, &many).await;
    assert_eq!(
        (s, &v["error"]),
        (StatusCode::UNPROCESSABLE_ENTITY, &json!("too_many_sales"))
    );
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn a_finished_count_allows_for_orders_and_later_sales(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let owner = signup(&rig.app).await;
    let buyer = signup(&rig.app).await;
    let (shop, pid) = stocked_shop(&rig.app, &owner, 10).await;
    // Stock was set an hour ago, as far as this test is concerned.
    sqlx::query("update inventory set counted_at = now() - interval '1 hour'")
        .execute(&rig.state.pool)
        .await
        .unwrap();
    let (s, paid) = checkout(&rig.app, &buyer, &shop, &pid, 2).await;
    assert_eq!(s, StatusCode::CREATED, "{paid}");
    assert_eq!(stock(&rig.app, &shop).await, 8);

    // 9 on the shelf: 2 of them are the order's, and 3 are sold afterwards.
    let counted_at = ago(60);
    let after = sale(&pid, 3, ago(30));
    send_sales(&rig.app, &owner, &shop, &[after]).await;
    let c = count_now(&rig.app, &owner, &shop, &pid, 9, counted_at).await;
    assert_eq!(
        (
            &c["counted"],
            &c["reserved"],
            &c["sold_since"],
            &c["before"],
            &c["after"]
        ),
        (&json!(9), &json!(2), &json!(3), &json!(5), &json!(4)),
    );
    assert_eq!(stock(&rig.app, &shop).await, 4);

    // Late news: a sale from before the count was a gap on the shelf already;
    // one from after it wasn't.
    send_sales(&rig.app, &owner, &shop, &[sale(&pid, 1, ago(90))]).await;
    assert_eq!(stock(&rig.app, &shop).await, 4);
    send_sales(&rig.app, &owner, &shop, &[sale(&pid, 1, ago(20))]).await;
    assert_eq!(stock(&rig.app, &shop).await, 3);

    // The order is cancelled: its 2 are for sale again.
    let path = format!("/orders/{}/cancel", paid["order"]["id"].as_str().unwrap());
    let (s, v) = call(&rig.app, Method::POST, &path, Some(&buyer), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(stock(&rig.app, &shop).await, 5);
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn orders_racing_with_a_count_leave_the_stock_right(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let owner = signup(&rig.app).await;
    let (shop, pid) = stocked_shop(&rig.app, &owner, 20).await;
    let mut buyers = Vec::new();
    for _ in 0..4 {
        buyers.push(signup(&rig.app).await);
    }
    let at = Utc::now() + TimeDelta::milliseconds(5);
    let (_, v) = send_count(&rig.app, &owner, &shop, None, &counted(&pid, 1, 20, at)).await;
    let id = v["count_id"].as_str().unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let orders = buyers.iter().map(|b| checkout(&rig.app, b, &shop, &pid, 2));
    let sold = sale(&pid, 1, Utc::now());
    let sold = [sold];
    let (placed, done, _) = tokio::join!(
        futures::future::join_all(orders),
        finish(&rig.app, &owner, &shop, id),
        send_sales(&rig.app, &owner, &shop, &sold),
    );
    assert_eq!(done.0, StatusCode::OK, "{}", done.1);
    assert!(placed.iter().all(|(s, _)| *s == StatusCode::CREATED));
    assert_eq!(stock(&rig.app, &shop).await, 20 - 4 * 2 - 1);
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn counters_syncing_at_once_lose_nothing(pool: PgPool) {
    let rig = rig_with(pool, false).await;
    let owner = signup(&rig.app).await;
    let (shop, pid) = stocked_shop(&rig.app, &owner, 0).await;
    let docs: Vec<_> = (1..=8)
        .map(|n| counted(&pid, n, n as i64, Utc::now()))
        .collect();
    let sent = futures::future::join_all(
        docs.iter()
            .map(|d| send_count(&rig.app, &owner, &shop, None, d)),
    )
    .await;
    let id = sent[0].1["count_id"].as_str().unwrap().to_owned();
    assert!(
        sent.iter()
            .all(|(s, v)| s.is_success() && v["count_id"] == id)
    );
    let (_, v) = send_count(&rig.app, &owner, &shop, None, &[]).await;
    let doc = hex::decode(v["doc"].as_str().unwrap()).unwrap();
    assert_eq!(Count::load(&doc).unwrap().entries().len(), 8);

    // Finishing twice at once changes stock once and says the same thing.
    let (a, b) = tokio::join!(
        finish(&rig.app, &owner, &shop, &id),
        finish(&rig.app, &owner, &shop, &id)
    );
    assert_eq!(a, b);
    assert_eq!(a.1["result"][0]["after"], 36);
    assert_eq!(stock(&rig.app, &shop).await, 36);
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn counts_are_checked_and_old_news_changes_nothing(pool: PgPool) {
    let rig = rig_with(pool, false).await;
    let (owner, other) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 10).await;
    let (other_shop, _) = stocked_shop(&rig.app, &other, 10).await;

    // Looking doesn't start a count, and rubbish isn't one.
    let (s, v) = send_count(&rig.app, &owner, &shop, None, &[]).await;
    assert_eq!((s, &v["count_id"]), (StatusCode::OK, &Value::Null));
    let (s, v) = send_count(&rig.app, &owner, &shop, None, b"rubbish").await;
    assert_eq!(
        (s, &v["error"]),
        (StatusCode::UNPROCESSABLE_ENTITY, &json!("invalid_count"))
    );
    let huge = vec![0; 600 * 1024];
    let (s, _) = send_count(&rig.app, &owner, &shop, None, &huge).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);

    // Counted before someone typed the stock in on the website: that wins.
    let c = count_now(&rig.app, &owner, &shop, &pid, 3, ago(600)).await;
    assert_eq!((&c["outdated"], &c["after"]), (&json!(true), &json!(10)));
    assert_eq!(stock(&rig.app, &shop).await, 10);

    // Products that aren't this shop's are passed over.
    let stray = Uuid::now_v7().to_string();
    let doc = counted(&stray, 1, 3, Utc::now());
    let (_, v) = send_count(&rig.app, &owner, &shop, None, &doc).await;
    let id = v["count_id"].as_str().unwrap();
    let (s, v) = finish(&rig.app, &owner, &shop, id).await;
    assert_eq!(
        (s, &v["error"]),
        (StatusCode::UNPROCESSABLE_ENTITY, &json!("count_empty"))
    );
    // And nobody else's shop can touch the count.
    let (s, _) = finish(&rig.app, &other, &other_shop, id).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = send_count(&rig.app, &other, &other_shop, Some(id), &doc).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    rig.cleanup().await;
}

// --- The counter app against the API ---

/// What happens to requests on their way to the API.
const UP: u8 = 0;
/// Nothing gets through.
const DOWN: u8 = 1;
/// The API does the work, but its answer never arrives.
const LOSES_ANSWERS: u8 = 2;
const SLOW: u8 = 3;

#[derive(Clone, Default)]
struct Net(Arc<AtomicU8>);

impl Net {
    fn set(&self, mode: u8) {
        self.0.store(mode, SeqCst);
    }

    async fn pass(self, req: Request, next: Next) -> Response {
        match self.0.load(SeqCst) {
            DOWN => StatusCode::BAD_GATEWAY.into_response(),
            LOSES_ANSWERS => {
                next.run(req).await;
                StatusCode::GATEWAY_TIMEOUT.into_response()
            }
            SLOW => {
                let res = next.run(req).await;
                tokio::time::sleep(Duration::from_millis(300)).await;
                res
            }
            _ => next.run(req).await,
        }
    }
}

struct Till {
    pos: Pos,
    net: Net,
    file: PathBuf,
    url: String,
}

impl Till {
    /// A counter with its own network connection, logged in and ready to sell.
    async fn new(rig: &Rig, email: &str, shop: &str) -> Till {
        let net = Net::default();
        let n = net.clone();
        let app =
            router(rig.state.clone()).layer(from_fn(move |req, next| n.clone().pass(req, next)));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let file = std::env::temp_dir().join(format!("mandi-pos-{}.db", Uuid::now_v7()));
        let pos = Pos::open(&file, &url).unwrap();
        pos.login(email, "correct horse").await.unwrap();
        pos.choose_shop(shop.parse().unwrap()).await.unwrap();
        Till {
            pos,
            net,
            file,
            url,
        }
    }

    fn screen(&self) -> Screen {
        self.pos.screen().unwrap()
    }

    fn sell(&self, pid: &str, qty: i32) -> Result<(), Fail> {
        let item = Item {
            product_id: pid.parse().unwrap(),
            qty,
        };
        self.pos.sell(&[item], PaidBy::Upi, 45_000 * i64::from(qty))
    }

    fn count(&self, pid: &str, qty: Option<i64>) {
        self.pos.set_counted(pid.parse().unwrap(), qty).unwrap();
    }

    fn done(self) {
        drop(self.pos);
        let _ = std::fs::remove_file(self.file);
    }
}

/// Signs up and returns the cookie and the email.
async fn person(app: &Router) -> (String, String) {
    let cookie = signup(app).await;
    let (_, me) = call(app, Method::GET, "/me", Some(&cookie), None).await;
    (cookie, me["email"].as_str().unwrap().to_owned())
}

/// Mandi ends every session of this person's (as it does after 7 days).
async fn end_sessions(rig: &Rig, cookie: &str) {
    let (_, me) = call(&rig.app, Method::GET, "/me", Some(cookie), None).await;
    let mut redis = redis::Client::open(env("REDIS_URL"))
        .unwrap()
        .get_connection_manager()
        .await
        .unwrap();
    let keys: Vec<String> = redis.keys("session:*").await.unwrap();
    for key in keys {
        let user: Option<String> = redis.get(&key).await.unwrap();
        if user.as_deref() == me["id"].as_str() {
            redis.del::<_, ()>(&key).await.unwrap();
        }
    }
}

async fn product(app: &Router, owner: &str, shop: &str, title: &str) -> String {
    let path = format!("/shops/{shop}/products");
    let body = json!({"title": title, "price_paise": 45000});
    let (s, p) = call(app, Method::POST, &path, Some(owner), Some(body)).await;
    assert_eq!(s, StatusCode::CREATED);
    p["id"].as_str().unwrap().to_owned()
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn two_counters_offline_count_and_reconnect_merged(pool: PgPool) {
    let rig = rig_with(pool, false).await;
    let (owner, email) = person(&rig.app).await;
    let (shop, rose) = stocked_shop(&rig.app, &owner, 50).await;
    let lily = product(&rig.app, &owner, &shop, "White lilies").await;
    let (a, b) = (
        Till::new(&rig, &email, &shop).await,
        Till::new(&rig, &email, &shop).await,
    );
    tokio::time::sleep(Duration::from_millis(5)).await;
    for t in [&a, &b] {
        t.net.set(DOWN);
        assert!(matches!(t.pos.sync().await, Err(Fail::Offline)));
        assert!(t.screen().problem.is_some());
    }
    a.count(&rose, Some(12));
    a.count(&lily, Some(4));
    a.count(&rose, Some(11)); // a correction
    b.count(&rose, Some(7));
    assert!(!a.screen().count_sent);
    assert!(!b.screen().count_sent);

    a.net.set(UP);
    b.net.set(UP);
    a.pos.sync().await.unwrap();
    b.pos.sync().await.unwrap();
    a.pos.sync().await.unwrap();
    let numbers = |s: Screen| -> Vec<_> {
        assert!(s.count_sent && s.problem.is_none());
        s.products.iter().map(|p| (p.mine, p.others)).collect()
    };
    assert_eq!(numbers(a.screen()), [(Some(11), Some(7)), (Some(4), None)]);
    assert_eq!(numbers(b.screen()), [(Some(7), Some(11)), (None, Some(4))]);

    a.pos.finish_count().await.unwrap();
    let s = a.screen();
    let stocks: Vec<_> = s.products.iter().map(|p| (p.stock, p.mine)).collect();
    assert_eq!(stocks, [(18, None), (4, None)]);

    // The other counter typed one more number before it heard.
    b.count(&lily, Some(99));
    b.pos.sync().await.unwrap();
    let last = b.screen().last_count.unwrap();
    assert_eq!(last.unused, ["White lilies"]);
    assert_eq!(last.changes, a.screen().last_count.unwrap().changes);
    assert_eq!(b.screen().products[1].stock, 4);
    a.done();
    b.done();
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn offline_sales_survive_a_restart_and_a_lost_answer(pool: PgPool) {
    let rig = rig_with(pool, false).await;
    let (owner, email) = person(&rig.app).await;
    let (shop, rose) = stocked_shop(&rig.app, &owner, 10).await;
    let mut till = Till::new(&rig, &email, &shop).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    till.net.set(DOWN);
    till.sell(&rose, 2).unwrap();
    till.sell(&rose, 1).unwrap();
    assert!(till.pos.sync().await.is_err());
    assert_eq!(
        (till.screen().waiting, till.screen().products[0].stock),
        (2, 7)
    );

    // Closed and opened again, with nothing at all at the other end.
    let file = till.file.clone();
    assert!(matches!(
        Pos::open(&file, &till.url),
        Err(Fail::AlreadyOpen)
    ));
    let url = till.url.clone();
    drop(till.pos);
    till.pos = Pos::open(&file, "http://127.0.0.1:9").unwrap();
    assert!(matches!(till.pos.sync().await, Err(Fail::Offline)));
    assert_eq!(till.screen().waiting, 2);
    till.sell(&rose, 1).unwrap();
    drop(till.pos);
    till.pos = Pos::open(&file, &url).unwrap();

    till.net.set(LOSES_ANSWERS);
    assert!(till.pos.sync().await.is_err());
    assert_eq!(till.screen().waiting, 3);
    assert_eq!(stock(&rig.app, &shop).await, 6);
    till.net.set(UP);
    till.pos.sync().await.unwrap();
    let s = till.screen();
    assert_eq!((s.waiting, s.products[0].stock), (0, 6));
    assert_eq!((s.today.sales, s.today.upi_paise), (3, 4 * 45_000));
    assert!(s.sales.iter().all(|x| x.state == SaleState::Sent));
    assert_eq!(stock(&rig.app, &shop).await, 6);
    till.done();
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn work_done_while_a_sync_is_running_is_kept(pool: PgPool) {
    let rig = rig_with(pool, false).await;
    let (owner, email) = person(&rig.app).await;
    let (shop, rose) = stocked_shop(&rig.app, &owner, 10).await;
    let till = Till::new(&rig, &email, &shop).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    till.count(&rose, Some(5));
    till.net.set(SLOW);
    let (synced, ()) = tokio::join!(till.pos.sync(), async {
        // Products answer after 300 ms, the count after 600.
        tokio::time::sleep(Duration::from_millis(450)).await;
        till.count(&rose, Some(6));
        till.sell(&rose, 1).unwrap();
    });
    synced.unwrap();
    let s = till.screen();
    assert_eq!(
        (s.products[0].mine, s.count_sent, s.waiting),
        (Some(6), false, 1)
    );
    till.net.set(UP);
    till.pos.finish_count().await.unwrap();
    assert_eq!(stock(&rig.app, &shop).await, 5);
    till.done();
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn a_session_ending_never_stops_the_shop(pool: PgPool) {
    let rig = rig_with(pool, false).await;
    let (owner, email) = person(&rig.app).await;
    let (_, stranger) = person(&rig.app).await;
    let (shop, rose) = stocked_shop(&rig.app, &owner, 10).await;
    let till = Till::new(&rig, &email, &shop).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    end_sessions(&rig, &owner).await;

    assert!(matches!(till.pos.sync().await, Err(Fail::LoggedOut)));
    till.sell(&rose, 2).unwrap();
    let s = till.screen();
    assert!(!s.logged_in && s.shop.is_some());
    assert_eq!(s.waiting, 1);

    // Someone from elsewhere logs in here: the sale waits, unseen by them.
    till.pos.login(&stranger, "correct horse").await.unwrap();
    assert!(matches!(till.pos.sync().await, Err(Fail::Refused(_))));
    let s = till.screen();
    assert!(s.shop.is_none() && s.sales.is_empty());
    assert_eq!(s.waiting, 1);
    till.pos.logout().await.unwrap();

    till.pos.login(&email, "correct horse").await.unwrap();
    till.pos.choose_shop(shop.parse().unwrap()).await.unwrap();
    till.pos.sync().await.unwrap();
    assert_eq!(till.screen().waiting, 0);
    assert_eq!(stock(&rig.app, &shop).await, 8);
    till.done();
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn a_sale_needs_a_real_quantity_and_todays_price(pool: PgPool) {
    let rig = rig_with(pool, false).await;
    let (owner, email) = person(&rig.app).await;
    let (shop, rose) = stocked_shop(&rig.app, &owner, 10).await;
    let till = Till::new(&rig, &email, &shop).await;
    for qty in [0, -1, 1000] {
        assert!(matches!(till.sell(&rose, qty), Err(Fail::Refused(_))));
    }
    let path = format!("/shops/{shop}/products/{rose}");
    let body = json!({"title": "Red roses", "price_paise": 50000});
    let (s, v) = call(&rig.app, Method::PATCH, &path, Some(&owner), Some(body)).await;
    assert!(s.is_success(), "{v}");
    till.pos.sync().await.unwrap();
    assert!(matches!(till.sell(&rose, 1), Err(Fail::Refused(_))));
    assert_eq!(till.screen().waiting, 0);
    till.done();
    rig.cleanup().await;
}
