//! Phase 3: zones, riders, dispatch, GPS and tracking (design §7.3).

mod common;

use api::dispatch_once;
use axum::http::{Method, StatusCode};
use chrono::{Duration, Utc};
use common::*;
use serde_json::{Value, json};
use sqlx::PgPool;

async fn get(rig: &Rig, who: &str, path: &str) -> (StatusCode, Value) {
    call(&rig.app, Method::GET, path, Some(who), None).await
}

async fn act(rig: &Rig, who: &str, path: &str) -> (StatusCode, Value) {
    call(&rig.app, Method::POST, path, Some(who), Some(json!({}))).await
}

/// Hands an order over, with the code the customer read out.
async fn hand_over(rig: &Rig, who: &str, path: &str, code: &str) -> (StatusCode, Value) {
    call(
        &rig.app,
        Method::POST,
        path,
        Some(who),
        Some(json!({ "code": code })),
    )
    .await
}

async fn duty(rig: &Rig, who: &str, on: bool) -> (StatusCode, Value) {
    call(
        &rig.app,
        Method::PUT,
        "/riders/me/duty",
        Some(who),
        Some(json!({"on": on})),
    )
    .await
}

async fn ping(rig: &Rig, who: &str, pings: Value) -> (StatusCode, Value) {
    call(
        &rig.app,
        Method::POST,
        "/riders/me/pings",
        Some(who),
        Some(json!({"pings": pings})),
    )
    .await
}

async fn be_at(rig: &Rig, who: &str, lat: f64, lon: f64) {
    let (s, v) = ping(
        rig,
        who,
        json!([{"at": Utc::now(), "lat": lat, "lon": lon}]),
    )
    .await;
    assert_eq!((s, &v["stored"]), (StatusCode::OK, &json!(1)), "{v}");
}

/// A signed-up rider, on duty, standing at this point.
async fn rider(rig: &Rig, name: &str, lat: f64, lon: f64) -> String {
    let who = signup(&rig.app).await;
    let (s, _) = call(
        &rig.app,
        Method::POST,
        "/riders/me",
        Some(&who),
        Some(json!({"name": name})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(duty(rig, &who, true).await.0, StatusCode::OK);
    be_at(rig, &who, lat, lon).await;
    who
}

async fn job(rig: &Rig, who: &str) -> Value {
    let (s, v) = get(rig, who, "/riders/me").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["job"].clone()
}

struct Sale {
    owner: String,
    customer: String,
    shop: String,
    order: Value,
    oid: String,
}

/// One ₹450 order, paid for.
async fn paid_sale(rig: &Rig) -> Sale {
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;
    let (s, v) = checkout(&rig.app, &customer, &shop, &pid, 1).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let order = v["order"].clone();
    let oid = order["id"].as_str().unwrap().to_owned();
    let (s, _) = callback(rig, &order, &format!("pay_{oid}"), KEY_SECRET).await;
    assert_eq!(s, StatusCode::SEE_OTHER);
    Sale {
        owner,
        customer,
        shop,
        order,
        oid,
    }
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn nearest_rider_delivers_while_the_customer_watches(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let far = rider(&rig, "Far", 19.075, 72.855).await;
    let near = rider(&rig, "Ravi", 19.061, 72.831).await;
    let sale = paid_sale(&rig).await;
    let (d, track) = (
        format!("/deliveries/{}", sale.oid),
        format!("/orders/{}/tracking", sale.oid),
    );

    assert_eq!(dispatch_once(&rig.state).await.unwrap(), 1);
    assert_eq!(
        dispatch_once(&rig.state).await.unwrap(),
        0,
        "already offered"
    );
    assert_eq!(job(&rig, &far).await, Value::Null);
    let offer = job(&rig, &near).await;
    assert_eq!(
        (&offer["status"], &offer["fee_paise"]),
        (&json!("offered"), &json!(3_000))
    );
    assert_eq!(offer["shop_name"], "Sidhi Florals");
    // The address is private until the rider takes the job.
    assert_eq!(offer["drop_off"], Value::Null);
    assert!(
        (2_000.0..2_700.0).contains(&offer["trip_m"].as_f64().unwrap()),
        "{offer}"
    );
    assert!((1..=45).contains(&offer["answer_within_secs"].as_i64().unwrap()));
    // Nothing about the rider is shown to the customer yet.
    let (_, t) = get(&rig, &sale.customer, &track).await;
    assert_eq!(
        (&t["rider"], &t["position"], &t["route"]),
        (&Value::Null, &Value::Null, &json!([]))
    );

    let (s, v) = act(&rig, &near, &format!("{d}/accept")).await;
    assert_eq!(
        (s, &v["job"]["status"]),
        (StatusCode::OK, &json!("assigned")),
        "{v}"
    );
    assert_eq!(v["job"]["drop_off"]["address"], "12 Hill Road");
    // A resend after a lost reply is fine.
    assert_eq!(
        act(&rig, &near, &format!("{d}/accept")).await.0,
        StatusCode::OK
    );

    be_at(&rig, &near, 19.06, 72.83).await;
    let (s, v) = act(&rig, &near, &format!("{d}/pickup")).await;
    assert_eq!(
        (s, &v["job"]["status"]),
        (StatusCode::OK, &json!("picked_up")),
        "{v}"
    );
    assert_eq!(
        order_status(&rig.app, &sale.customer, &sale.oid).await,
        "out_for_delivery"
    );
    for path in [format!("/orders/{}/cancel", sale.oid)] {
        assert_eq!(
            act(&rig, &sale.customer, &path).await.0,
            StatusCode::CONFLICT
        );
    }
    be_at(&rig, &near, 19.065, 72.84).await;
    let t = tracked(&rig, &sale, 2).await;
    assert_eq!(
        (&t["status"], &t["rider"]),
        (&json!("out_for_delivery"), &json!("Ravi"))
    );
    assert_eq!(t["position"]["at"], json!({"lat": 19.065, "lon": 72.84}));
    assert_eq!(t["drop_off"]["at"], json!({"lat": 19.07, "lon": 72.85}));
    assert_eq!(t["zone"].as_array().unwrap().len(), 4);

    assert_eq!(ledger(&rig.app, &sale.owner, &sale.shop).await, (40_500, 0));
    let code = code(&rig.app, &sale.customer, &sale.oid).await;
    for _ in 0..2 {
        // Twice: the second is a retry and pays nobody again.
        let (s, v) = hand_over(&rig, &near, &format!("{d}/deliver"), &code).await;
        assert_eq!((s, &v["job"]), (StatusCode::OK, &Value::Null), "{v}");
        assert_eq!(v["earned_paise"], 3_000);
    }
    assert_eq!(ledger(&rig.app, &sale.owner, &sale.shop).await, (0, 40_500));
    assert_eq!(
        order_status(&rig.app, &sale.customer, &sale.oid).await,
        "delivered"
    );
    // The job is over: the customer no longer sees where the rider is.
    let (_, t) = get(&rig, &sale.customer, &track).await;
    assert_eq!(t["position"], Value::Null);
    rig.cleanup().await;
}

/// Tracking once QuestDB has caught up to `points` on the route.
async fn tracked(rig: &Rig, sale: &Sale, points: usize) -> Value {
    let path = format!("/orders/{}/tracking", sale.oid);
    for _ in 0..50 {
        let (s, v) = get(rig, &sale.customer, &path).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        if v["route"].as_array().unwrap().len() >= points {
            return v;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("route never reached {points} points");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn declined_orders_go_to_the_next_rider(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let far = rider(&rig, "Far", 19.075, 72.855).await;
    let near = rider(&rig, "Near", 19.061, 72.831).await;
    let sale = paid_sale(&rig).await;
    let d = format!("/deliveries/{}", sale.oid);
    dispatch_once(&rig.state).await.unwrap();
    for _ in 0..2 {
        assert_eq!(
            act(&rig, &near, &format!("{d}/decline")).await.0,
            StatusCode::OK
        );
    }
    assert_eq!(dispatch_once(&rig.state).await.unwrap(), 1);
    assert_eq!(job(&rig, &far).await["status"], "offered");
    // Too late to change their mind.
    let (s, v) = act(&rig, &near, &format!("{d}/accept")).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("offer_gone"))
    );

    // Handing it back after accepting works until pickup. Nobody is left to ask.
    assert_eq!(
        act(&rig, &far, &format!("{d}/accept")).await.0,
        StatusCode::OK
    );
    let (s, v) = duty(&rig, &far, false).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("on_delivery"))
    );
    assert_eq!(
        act(&rig, &far, &format!("{d}/decline")).await.0,
        StatusCode::OK
    );
    assert_eq!(dispatch_once(&rig.state).await.unwrap(), 0);
    assert_eq!(duty(&rig, &far, false).await.0, StatusCode::OK);
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn only_the_rider_on_the_order_can_act(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let near = rider(&rig, "Near", 19.061, 72.831).await;
    let other = rider(&rig, "Other", 19.075, 72.855).await;
    let sale = paid_sale(&rig).await;
    let d = format!("/deliveries/{}", sale.oid);
    dispatch_once(&rig.state).await.unwrap();
    for step in ["accept", "pickup", "deliver", "decline"] {
        for who in [&other, &sale.customer, &sale.owner] {
            let (s, _) = act(&rig, who, &format!("{d}/{step}")).await;
            assert_eq!(s, StatusCode::NOT_FOUND, "{step}");
        }
    }
    // Steps can't be skipped.
    for (step, code) in [("pickup", "not_accepted"), ("deliver", "not_accepted")] {
        let (s, v) = act(&rig, &near, &format!("{d}/{step}")).await;
        assert_eq!((s, v["error"].as_str()), (StatusCode::CONFLICT, Some(code)));
    }
    // Only the customer may track the order.
    for who in [&near, &sale.owner] {
        let (s, _) = get(&rig, who, &format!("/orders/{}/tracking", sale.oid)).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }
    // Once a rider is on it, the shop can't mark it delivered.
    act(&rig, &near, &format!("{d}/accept")).await;
    let (s, v) = act(&rig, &near, &format!("{d}/deliver")).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("not_picked_up"))
    );
    let (s, v) = act(
        &rig,
        &sale.owner,
        &format!("/shops/{}/orders/{}/deliver", sale.shop, sale.oid),
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("rider_assigned"))
    );
    // The customer cancels before pickup: refunded, voided, and the rider is told.
    let (s, _) = act(
        &rig,
        &sale.customer,
        &format!("/orders/{}/cancel", sale.oid),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(ledger(&rig.app, &sale.owner, &sale.shop).await, (0, 0));
    assert_eq!(rig.seen.lock().unwrap().refunds.len(), 1);
    assert_eq!(job(&rig, &near).await, Value::Null);
    let (s, v) = act(&rig, &near, &format!("{d}/pickup")).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("order_cancelled"))
    );
    assert_eq!(sale.order["drop_off"]["address"], "12 Hill Road");
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn bad_pings_are_skipped_not_fatal(pool: PgPool) {
    let rig = rig_with(pool, false).await;
    let r = rider(&rig, "R", 19.061, 72.831).await;
    let now = Utc::now();
    let (s, v) = ping(
        &rig,
        &r,
        json!([
            {"at": now - Duration::minutes(5), "lat": 19.05, "lon": 72.83},
            {"at": now, "lat": 999.0, "lon": 72.83},
            {"at": now + Duration::hours(2), "lat": 19.05, "lon": 72.83},
        ]),
    )
    .await;
    assert_eq!((s, &v["stored"]), (StatusCode::OK, &json!(1)));
    let one = json!({"at": now, "lat": 19.05, "lon": 72.83});
    let (s, v) = ping(&rig, &r, json!(vec![one; 501])).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("too_many_pings"))
    );
    // Someone who isn't a rider can't send any.
    let nobody = signup(&rig.app).await;
    assert_eq!(
        ping(&rig, &nobody, json!([])).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        get(&rig, &nobody, "/riders/me").await.0,
        StatusCode::NOT_FOUND
    );
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn checkout_needs_a_place_we_deliver_to(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let (owner, customer) = (signup(&rig.app).await, signup(&rig.app).await);
    let (shop, pid) = stocked_shop(&rig.app, &owner, 5).await;
    let put = json!({"product_id": pid, "qty": 1});
    call(
        &rig.app,
        Method::PUT,
        &format!("/cart/{shop}"),
        Some(&customer),
        Some(put),
    )
    .await;
    for (body, code) in [
        (
            json!({"address": " ", "lat": 19.07, "lon": 72.85}),
            "invalid_address",
        ),
        (
            json!({"address": "X", "lat": 190.0, "lon": 72.85}),
            "invalid_location",
        ),
        (
            json!({"address": "Dadar", "lat": 19.018, "lon": 72.844}),
            "outside_zone",
        ),
    ] {
        let (s, v) = call(
            &rig.app,
            Method::POST,
            &format!("/cart/{shop}/checkout"),
            Some(&customer),
            Some(body),
        )
        .await;
        assert_eq!(
            (s, v["error"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some(code))
        );
    }
    assert_eq!(stock(&rig.app, &shop).await, 5);
    // Shops move only within our zones, and only owners and managers move them.
    let path = format!("/shops/{shop}/location");
    let dadar = json!({"lat": 19.018, "lon": 72.844});
    let (s, v) = call(
        &rig.app,
        Method::PUT,
        &path,
        Some(&owner),
        Some(dadar.clone()),
    )
    .await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("outside_zone"))
    );
    assert_eq!(
        call(&rig.app, Method::PUT, &path, Some(&customer), Some(dadar))
            .await
            .0,
        StatusCode::NOT_FOUND
    );

    // A shop that hasn't said where it is can't take orders yet.
    sqlx::query("update shops set location = null")
        .execute(&rig.state.pool)
        .await
        .unwrap();
    let (s, v) = checkout(&rig.app, &customer, &shop, &pid, 1).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("shop_no_location"))
    );
    rig.cleanup().await;
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn only_platform_admins_add_zones(pool: PgPool) {
    let rig = rig_with(pool, false).await;
    let who = signup(&rig.app).await;
    let corner = |lat: f64, lon: f64| json!({"lat": lat, "lon": lon});
    let zone = json!({"name": "Dadar", "ring": [corner(19.0, 72.83), corner(19.0, 72.86), corner(19.03, 72.86)]});
    let add = |body: Value| {
        call(
            &rig.app,
            Method::POST,
            "/admin/zones",
            Some(&who),
            Some(body),
        )
    };
    let (s, v) = add(zone.clone()).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("admin_only"))
    );
    sqlx::query("update users set is_admin = true")
        .execute(&rig.state.pool)
        .await
        .unwrap();
    assert_eq!(add(zone.clone()).await.0, StatusCode::CREATED);
    assert_eq!(add(zone).await.0, StatusCode::CONFLICT);
    let flat = json!({"name": "Line", "ring": [corner(19.0, 72.83), corner(19.0, 72.86)]});
    assert_eq!(add(flat).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    // Anyone can see where Mandi delivers.
    let (s, v) = call(&rig.app, Method::GET, "/zones", None, None).await;
    assert_eq!((s, v.as_array().unwrap().len()), (StatusCode::OK, 2));
    rig.cleanup().await;
}

/// DoorDash lost over $2.5 million to drivers who marked orders delivered that
/// never were. Here a pickup needs the rider at the shop, and a delivery needs
/// a code that only the customer can see.
#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn nobody_is_paid_for_a_delivery_that_never_happened(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let r = rider(&rig, "Sofa", 19.075, 72.855).await;
    let sale = paid_sale(&rig).await;
    let d = format!("/deliveries/{}", sale.oid);
    let by_shop = format!("/shops/{}/orders/{}/deliver", sale.shop, sale.oid);

    // The shop can't claim it without the code either, and can't see the code.
    let (s, v) = hand_over(&rig, &sale.owner, &by_shop, "").await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("wrong_code"))
    );
    let code = code(&rig.app, &sale.customer, &sale.oid).await;
    let (_, orders) = get(&rig, &sale.owner, &format!("/shops/{}/orders", sale.shop)).await;
    assert!(!orders.to_string().contains("code"), "{orders}");

    dispatch_once(&rig.state).await.unwrap();
    let (_, v) = act(&rig, &r, &format!("{d}/accept")).await;
    assert!(
        !v.to_string().contains(&format!("\"{code}\"")),
        "the rider must not see the code"
    );
    // Two kilometres from the shop.
    let (s, v) = act(&rig, &r, &format!("{d}/pickup")).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("not_at_shop"))
    );
    be_at(&rig, &r, 19.061, 72.831).await;
    assert_eq!(
        act(&rig, &r, &format!("{d}/pickup")).await.0,
        StatusCode::OK
    );

    // Guessing is cut off long before it could work.
    let wrong = if code == "0000" { "0001" } else { "0000" };
    // The shop already used one of the five tries.
    for _ in 0..4 {
        let (s, v) = hand_over(&rig, &r, &format!("{d}/deliver"), wrong).await;
        assert_eq!(
            (s, v["error"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("wrong_code"))
        );
    }
    let (s, v) = hand_over(&rig, &r, &format!("{d}/deliver"), &code).await;
    assert_eq!(
        (s, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("code_locked"))
    );
    assert_eq!(ledger(&rig.app, &sale.owner, &sale.shop).await, (40_500, 0));
    let (_, me) = get(&rig, &r, "/riders/me").await;
    assert_eq!(me["earned_paise"], 0);
    rig.cleanup().await;
}

/// A rider who accepts and then goes silent must not strand the order.
#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn a_vanished_riders_order_goes_to_someone_else(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let gone = rider(&rig, "Gone", 19.061, 72.831).await;
    let sale = paid_sale(&rig).await;
    dispatch_once(&rig.state).await.unwrap();
    act(&rig, &gone, &format!("/deliveries/{}/accept", sale.oid)).await;
    let other = rider(&rig, "Other", 19.075, 72.855).await;
    sqlx::query("update deliveries set accepted_at = now() - interval '6 minutes'")
        .execute(&rig.state.pool)
        .await
        .unwrap();
    dispatch_once(&rig.state).await.unwrap();
    assert_eq!(
        job(&rig, &gone).await["status"],
        "assigned",
        "slow, but still reporting in"
    );

    let id = sqlx::query_scalar("select rider_id from deliveries")
        .fetch_one(&rig.state.pool)
        .await
        .unwrap();
    rig.state
        .positions
        .remove(domain::UserId(id))
        .await
        .unwrap();
    dispatch_once(&rig.state).await.unwrap();
    assert_eq!(job(&rig, &gone).await, Value::Null);
    assert_eq!(job(&rig, &other).await["status"], "offered");
    rig.cleanup().await;
}

/// McDonald's India's delivery API let anyone read and change other people's
/// orders by editing ids. Every private route is tried here as nobody, and as
/// a signed-in stranger.
#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn strangers_get_nothing_from_any_private_route(pool: PgPool) {
    let rig = rig_with(pool, true).await;
    let r = rider(&rig, "R", 19.061, 72.831).await;
    let sale = paid_sale(&rig).await;
    dispatch_once(&rig.state).await.unwrap();
    act(&rig, &r, &format!("/deliveries/{}/accept", sale.oid)).await;
    let stranger = rider(&rig, "Stranger", 19.075, 72.855).await;
    let (shop, oid) = (&sale.shop, &sale.oid);
    let pid = sale.order["lines"][0]["product_id"].as_str().unwrap();
    use Method as M;
    let at = json!({"lat": 19.06, "lon": 72.83});
    // (method, path, body, does a signed-in stranger also get nothing?)
    let routes = [
        (M::GET, "/me".to_owned(), None, false),
        (M::GET, "/orders".to_owned(), None, false),
        (M::GET, "/shops".to_owned(), None, false),
        (M::GET, "/riders/me".to_owned(), None, false),
        (
            M::POST,
            "/riders/me".to_owned(),
            Some(json!({"name": "X"})),
            false,
        ),
        (
            M::POST,
            "/riders/me/pings".to_owned(),
            Some(json!({"pings": []})),
            false,
        ),
        (
            M::PUT,
            "/riders/me/duty".to_owned(),
            Some(json!({"on": true})),
            false,
        ),
        (M::GET, format!("/cart/{shop}"), None, false),
        (
            M::POST,
            format!("/cart/{shop}/checkout"),
            Some(drop_off()),
            false,
        ),
        (
            M::POST,
            "/admin/zones".to_owned(),
            Some(json!({"name": "X", "ring": []})),
            true,
        ),
        (M::GET, format!("/orders/{oid}"), None, true),
        (M::GET, format!("/orders/{oid}/tracking"), None, true),
        (M::POST, format!("/orders/{oid}/cancel"), None, true),
        (M::POST, format!("/deliveries/{oid}/accept"), None, true),
        (M::POST, format!("/deliveries/{oid}/decline"), None, true),
        (M::POST, format!("/deliveries/{oid}/pickup"), None, true),
        (
            M::POST,
            format!("/deliveries/{oid}/deliver"),
            Some(json!({"code": "0000"})),
            true,
        ),
        (M::GET, format!("/shops/{shop}"), None, true),
        (
            M::PATCH,
            format!("/shops/{shop}"),
            Some(json!({"name": "Mine"})),
            true,
        ),
        (M::GET, format!("/shops/{shop}/members"), None, true),
        (
            M::POST,
            format!("/shops/{shop}/members"),
            Some(json!({"email": "a@x.com", "role": "staff"})),
            true,
        ),
        (M::GET, format!("/shops/{shop}/products"), None, true),
        (
            M::POST,
            format!("/shops/{shop}/products"),
            Some(json!({"title": "X", "price_paise": 1})),
            true,
        ),
        (
            M::PATCH,
            format!("/shops/{shop}/products/{pid}"),
            Some(json!({"price_paise": 1})),
            true,
        ),
        (
            M::DELETE,
            format!("/shops/{shop}/products/{pid}"),
            None,
            true,
        ),
        (
            M::PUT,
            format!("/shops/{shop}/stock/{pid}"),
            Some(json!({"qty": 0})),
            true,
        ),
        (M::PUT, format!("/shops/{shop}/location"), Some(at), true),
        (M::GET, format!("/shops/{shop}/orders"), None, true),
        (M::GET, format!("/shops/{shop}/ledger"), None, true),
        (
            M::POST,
            format!("/shops/{shop}/orders/{oid}/cancel"),
            None,
            true,
        ),
        (
            M::POST,
            format!("/shops/{shop}/orders/{oid}/deliver"),
            Some(json!({"code": "0000"})),
            true,
        ),
    ];
    for (method, path, body, private) in routes {
        let (s, v) = call(&rig.app, method.clone(), &path, None, body.clone()).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "nobody: {method} {path}: {v}");
        if private {
            let (s, v) = call(&rig.app, method.clone(), &path, Some(&stranger), body).await;
            assert!(
                s == StatusCode::NOT_FOUND || s == StatusCode::FORBIDDEN,
                "stranger: {method} {path}: {s} {v}"
            );
        }
    }
    assert_eq!(order_status(&rig.app, &sale.customer, oid).await, "paid");
    assert_eq!(stock(&rig.app, shop).await, 4);
    rig.cleanup().await;
}
