//! Friends in Postgres, their orders in Neo4j, and the Telegram bot (design
//! §7.7). Telegram is a local fake; the engines are real.

use std::sync::{Arc, Mutex};

use adapters::{
    pg::{
        orders::{self, NewLine, NewOrder},
        shops, social, users,
    },
    phones::PhoneCodes,
    social::Social,
    telegram::Telegram,
};
use axum::{Json, Router, extract::Path, routing::post};
use chrono::{DateTime, Duration, Utc};
use domain::{Email, OrderId, OrderStatus, Phone, ProductId, ShopId, ShopName, UserId};
use serde_json::{Value, json};
use sqlx::PgPool;

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} must be set (load .env)"))
}

async fn person(pool: &PgPool, name: &str) -> UserId {
    let email = Email::parse(&format!("{name}@x.com")).unwrap();
    let id = users::create(pool, &email, "h").await.unwrap();
    social::set_name(pool, id, name).await.unwrap();
    id
}

async fn friends(pool: &PgPool, who: UserId) -> Vec<String> {
    let all = social::friends(pool, who).await.unwrap();
    all.into_iter().map(|f| f.name).collect()
}

async fn asking(pool: &PgPool, who: UserId) -> Vec<String> {
    let all = social::asking(pool, who).await.unwrap();
    all.into_iter().map(|f| f.name).collect()
}

async fn events(pool: &PgPool, kind: &str) -> Vec<Value> {
    let all = orders::unsent(pool, 100).await.unwrap();
    all.into_iter()
        .filter(|m| m.subject == kind)
        .map(|m| m.payload["payload"].clone())
        .collect()
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn asking_accepting_declining_and_leaving(pool: PgPool) {
    let (a, b) = (person(&pool, "Asha").await, person(&pool, "Bala").await);
    social::ask(&pool, a, a).await.unwrap();
    for _ in 0..2 {
        social::ask(&pool, a, b).await.unwrap();
    }
    assert_eq!(asking(&pool, b).await, ["Asha"]);
    assert!(asking(&pool, a).await.is_empty());
    // Only the person asked can say yes.
    assert!(!social::accept(&pool, a, b).await.unwrap());

    assert!(social::decline(&pool, b, a).await.unwrap());
    social::ask(&pool, a, b).await.unwrap();
    assert!(
        asking(&pool, b).await.is_empty(),
        "quiet for a while after a no"
    );
    assert!(!social::accept(&pool, b, a).await.unwrap());
    sqlx::query("update friend_requests set declined_at = now() - interval '31 days'")
        .execute(&pool)
        .await
        .unwrap();
    social::ask(&pool, a, b).await.unwrap();
    assert_eq!(asking(&pool, b).await, ["Asha"]);

    assert!(social::accept(&pool, b, a).await.unwrap());
    assert!(!social::accept(&pool, b, a).await.unwrap());
    assert_eq!(
        (friends(&pool, a).await, friends(&pool, b).await),
        (vec!["Bala".into()], vec!["Asha".into()])
    );
    social::ask(&pool, a, b).await.unwrap();
    assert!(asking(&pool, b).await.is_empty(), "already friends");
    assert!(social::unfriend(&pool, b, a).await.unwrap());
    assert!(!social::unfriend(&pool, a, b).await.unwrap());
    assert!(friends(&pool, a).await.is_empty());
    assert_eq!(events(&pool, "social.befriended").await.len(), 1);
    assert_eq!(events(&pool, "social.unfriended").await.len(), 1);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn two_people_asking_at_once_become_friends_once(pool: PgPool) {
    for round in 0..10 {
        let a = person(&pool, &format!("a{round}")).await;
        let b = person(&pool, &format!("b{round}")).await;
        let (x, y) = tokio::join!(social::ask(&pool, a, b), social::ask(&pool, b, a));
        x.unwrap();
        y.unwrap();
        assert_eq!(friends(&pool, a).await.len(), 1, "round {round}");
        assert!(asking(&pool, a).await.is_empty() && asking(&pool, b).await.is_empty());
    }
    assert_eq!(events(&pool, "social.befriended").await.len(), 10);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn nothing_is_on_until_someone_says_yes_and_each_answer_is_kept(pool: PgPool) {
    let (a, b) = (person(&pool, "Asha").await, person(&pool, "Bala").await);
    let p = social::profile(&pool, a).await.unwrap();
    assert!(!p.discoverable && !p.share_orders && p.phone.is_none());
    assert!(
        social::set_discoverable(&pool, a, true).await.is_err(),
        "no number yet"
    );

    let phone = Phone::parse("9876543210").unwrap();
    social::set_phone(&pool, a, &phone, false).await.unwrap();
    assert!(
        social::findable(&pool, b).await.unwrap().is_empty(),
        "said no to being found"
    );
    social::set_discoverable(&pool, a, true).await.unwrap();
    assert_eq!(social::findable(&pool, b).await.unwrap()[0].name, "Asha");
    assert!(
        social::findable(&pool, a).await.unwrap().is_empty(),
        "not yourself"
    );

    // The number was reissued, and Bala has proved it is now theirs.
    social::set_phone(&pool, b, &phone, true).await.unwrap();
    let p = social::profile(&pool, a).await.unwrap();
    assert!(p.phone.is_none() && !p.discoverable);
    assert_eq!(social::findable(&pool, a).await.unwrap()[0].name, "Bala");
    social::remove_phone(&pool, b).await.unwrap();
    assert!(social::findable(&pool, a).await.unwrap().is_empty());

    for on in [true, true, false] {
        social::set_sharing(&pool, a, on).await.unwrap();
    }
    let kept: Vec<(String, bool)> =
        sqlx::query_as("select what, given from consents where user_id = $1 order by id")
            .bind(a.0)
            .fetch_all(&pool)
            .await
            .unwrap();
    let want = [
        ("discoverable", false),
        ("discoverable", true),
        ("share_orders", true),
        ("share_orders", false),
    ];
    assert_eq!(kept, want.map(|(w, g)| (w.to_owned(), g)));
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn only_orders_delivered_while_sharing_are_told(pool: PgPool) {
    let (owner, c) = (person(&pool, "Owner").await, person(&pool, "Chitra").await);
    let name = ShopName::parse("Aahar Kitchen").unwrap();
    let shop = shops::create_with_owner(&pool, owner, &name).await.unwrap();
    let product = ProductId::new();
    orders::set_stock(&pool, shop, product, 9).await.unwrap();
    let deliver = async || {
        let id = OrderId::new();
        let line = NewLine {
            product,
            title: "Thali".into(),
            price_paise: 20_000,
            qty: 1,
        };
        let order = NewOrder {
            id,
            shop,
            customer: c,
            lines: vec![line],
            destination: None,
            hold: None,
            traits: vec![],
            coupon: None,
        };
        orders::place(&pool, order).await.unwrap();
        for (from, to) in [
            (OrderStatus::AwaitingPayment, OrderStatus::Paid),
            (OrderStatus::Paid, OrderStatus::Delivered),
        ] {
            orders::transition(&pool, id, &[from], to, Some(&id.0.to_string()))
                .await
                .unwrap()
                .unwrap();
        }
    };
    deliver().await;
    assert!(events(&pool, "social.ordered").await.is_empty());
    social::set_sharing(&pool, c, true).await.unwrap();
    deliver().await;
    social::set_sharing(&pool, c, false).await.unwrap();
    deliver().await;
    // Exactly who and where: not what, how much or which address.
    assert_eq!(
        events(&pool, "social.ordered").await,
        [json!({"user_id": c, "shop_id": shop})]
    );
}

#[tokio::test]
async fn the_graph_knows_friends_and_friends_of_friends() {
    let space = format!("test-{}", uuid::Uuid::now_v7());
    let g = Social::connect(
        &env("NEO4J_URL"),
        &env("NEO4J_USER"),
        &env("NEO4J_PASSWORD"),
        &space,
    )
    .await
    .unwrap();
    let [me, friend, far, further] = [(); 4].map(|()| UserId::new());
    for _ in 0..2 {
        g.befriend(me, friend).await.unwrap();
        g.befriend(friend, me).await.unwrap();
    }
    g.befriend(friend, far).await.unwrap();
    g.befriend(far, further).await.unwrap();
    let (near, distant) = (ShopId::new(), ShopId::new());
    let ms = |t: DateTime<Utc>| t.timestamp_millis();
    let now = Utc::now();
    let ago = |d| now - Duration::days(d);
    // Out of order, and twice: the latest time counts.
    for at in [ago(1), ago(5), ago(1)] {
        g.ordered(friend, near, at).await.unwrap();
    }
    g.ordered(me, near, now).await.unwrap();
    g.ordered(far, distant, ago(2)).await.unwrap();
    g.ordered(further, distant, ago(2)).await.unwrap();
    g.ordered(friend, distant, ago(20)).await.unwrap();

    let got = g.from_friends(me, ago(14)).await.unwrap();
    assert_eq!((got.len(), got[0].shop, got[0].people.len()), (1, near, 1));
    assert_eq!(
        (got[0].people[0].0, ms(got[0].people[0].1)),
        (friend, ms(ago(1)))
    );
    let got = g.from_circle(me, ago(14)).await.unwrap();
    let people: Vec<UserId> = got[0].people.iter().map(|p| p.0).collect();
    assert_eq!((got.len(), got[0].shop, people), (1, distant, vec![far]));

    // Once someone is a friend, they are no longer a stranger in the circle.
    g.befriend(me, far).await.unwrap();
    assert!(
        g.from_circle(me, ago(14))
            .await
            .unwrap()
            .iter()
            .all(|p| p.people[0].0 == further)
    );
    g.unfriend(far, me).await.unwrap();
    g.forget_orders(friend).await.unwrap();
    assert!(g.from_friends(me, ago(14)).await.unwrap().is_empty());
    g.clear().await.unwrap();
    assert!(g.from_circle(me, ago(14)).await.unwrap().is_empty());
}

#[tokio::test]
async fn the_bot_gives_a_code_for_your_own_number_only() {
    let sent = Arc::new(Mutex::new(Vec::<Value>::new()));
    let s = sent.clone();
    let say = |id: i64, kind: &str, phone: &str, owner: i64| {
        json!({"update_id": id, "message": {
            "chat": {"id": 7, "type": kind}, "from": {"id": 7},
            "contact": {"phone_number": phone, "user_id": owner},
        }})
    };
    let updates = json!([
        {"update_id": 10, "message": {"chat": {"id": 7, "type": "private"}, "from": {"id": 7}, "text": "/start"}},
        say(11, "private", "919812345678", 8),
        say(12, "private", "919876543210", 7),
        say(13, "group", "919876543210", 7),
        {"update_id": 14},
    ]);
    let app = Router::new().route(
        "/botSECRET/{method}",
        post(
            move |Path(m): Path<String>, Json(b): Json<Value>| async move {
                Json(match m.as_str() {
                    "getMe" => json!({"ok": true, "result": {"username": "mandi_test_bot"}}),
                    "getUpdates" if b["offset"] == 0 => json!({"ok": true, "result": updates}),
                    "getUpdates" => json!({"ok": false, "description": "Conflict"}),
                    _ => {
                        s.lock().unwrap().push(b);
                        json!({"ok": true, "result": {}})
                    }
                })
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let conn = redis::Client::open(env("REDIS_URL"))
        .unwrap()
        .get_connection_manager()
        .await
        .unwrap();
    let codes = PhoneCodes::new(conn, &format!("test:{}", uuid::Uuid::now_v7()));

    let bot = Telegram::connect(&base, "SECRET").await.unwrap();
    assert_eq!(bot.username, "mandi_test_bot");
    assert_eq!(bot.poll(&codes, 0).await.unwrap(), 15);
    let texts: Vec<String> = sent
        .lock()
        .unwrap()
        .iter()
        .map(|m| m["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(texts.len(), 3, "silent in groups: {texts:?}");
    assert!(texts[0].contains("Share my number") && texts[1].contains("isn't your own"));
    let code: String = texts[2]
        .lines()
        .next()
        .unwrap()
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    assert_eq!(code.len(), 8);
    assert_eq!(codes.redeem("123").await.unwrap(), None);
    let typed = format!(" {} {} ", &code[..4], &code[4..]);
    assert_eq!(
        codes.redeem(&typed).await.unwrap(),
        Some(Phone::parse("9876543210").unwrap())
    );
    assert_eq!(
        codes.redeem(&code).await.unwrap(),
        None,
        "each code works once"
    );

    // Whatever goes wrong, the bot's token never reaches a log.
    let refused = bot.poll(&codes, 15).await.unwrap_err();
    let unreachable = Telegram::connect("http://127.0.0.1:1", "SECRET")
        .await
        .err()
        .unwrap();
    for e in [refused, unreachable] {
        assert!(!format!("{e:?}").contains("SECRET"), "{e:?}");
    }
}
