//! Zones, riders and deliveries in Postgres (design §7.3).

use adapters::pg::{
    RepoError,
    deliveries::{self, Candidate},
    orders::{self, Destination, NewLine, NewOrder},
    riders, shops, users, zones,
};
use domain::{
    DeliveryStatus::{self, *},
    DropOff, Email, LatLon, OrderId, OrderStatus, ProductId, ShopId, ShopName, UserId, ZoneId,
};
use sqlx::PgPool;

fn at(lat: f64, lon: f64) -> LatLon {
    LatLon::new(lat, lon).unwrap()
}

/// A square around Bandra, roughly 5 km a side.
fn bandra() -> Vec<LatLon> {
    vec![
        at(19.04, 72.82),
        at(19.04, 72.86),
        at(19.08, 72.86),
        at(19.08, 72.82),
    ]
}

const SHOP: (f64, f64) = (19.06, 72.83);
const HOME: (f64, f64) = (19.07, 72.85);

async fn user(pool: &PgPool, name: &str) -> UserId {
    users::create(pool, &Email::parse(&format!("{name}@x.com")).unwrap(), "h")
        .await
        .unwrap()
}

async fn rider(pool: &PgPool, name: &str) -> UserId {
    let id = user(pool, name).await;
    riders::register(pool, id, name).await.unwrap();
    riders::set_duty(pool, id, true).await.unwrap();
    id
}

struct Town {
    shop: ShopId,
    customer: UserId,
    zone: ZoneId,
    product: ProductId,
}

async fn town(pool: &PgPool) -> Town {
    let owner = user(pool, "owner").await;
    let customer = user(pool, "customer").await;
    let shop = shops::create_with_owner(pool, owner, &ShopName::parse("Sidhi").unwrap())
        .await
        .unwrap();
    shops::set_location(pool, shop, at(SHOP.0, SHOP.1))
        .await
        .unwrap();
    let zone = zones::create(pool, "Bandra", &bandra()).await.unwrap();
    let product = ProductId::new();
    orders::set_stock(pool, shop, product, 50).await.unwrap();
    Town {
        shop,
        customer,
        zone,
        product,
    }
}

async fn paid_order(pool: &PgPool, t: &Town) -> OrderId {
    let id = OrderId::new();
    orders::place(
        pool,
        NewOrder {
            id,
            shop: t.shop,
            customer: t.customer,
            lines: vec![NewLine {
                product: t.product,
                title: "Roses".into(),
                price_paise: 45_000,
                qty: 1,
            }],
            destination: Some(Destination {
                drop_off: DropOff::new("12 Hill Road", at(HOME.0, HOME.1)).unwrap(),
                zone: t.zone,
            }),
            hold: None,
            traits: vec![],
            coupon: None,
        },
    )
    .await
    .unwrap();
    orders::transition(
        pool,
        id,
        &[OrderStatus::AwaitingPayment],
        OrderStatus::Paid,
        Some(&id.0.to_string()),
    )
    .await
    .unwrap()
    .unwrap();
    id
}

async fn status(pool: &PgPool, id: OrderId) -> (OrderStatus, DeliveryStatus) {
    (
        orders::get(pool, id).await.unwrap().unwrap().status,
        deliveries::get(pool, id).await.unwrap().unwrap().status,
    )
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn zones_contain_points(pool: PgPool) {
    let t = town(&pool).await;
    let (shop, home, dadar) = (at(SHOP.0, SHOP.1), at(HOME.0, HOME.1), at(19.018, 72.844));
    assert_eq!(
        zones::covering(&pool, &[shop, home]).await.unwrap(),
        Some(t.zone)
    );
    assert_eq!(zones::covering(&pool, &[shop, dadar]).await.unwrap(), None);
    let all = zones::list(&pool).await.unwrap();
    assert_eq!((all[0].name.as_str(), all[0].ring.len()), ("Bandra", 4));
    assert_eq!(all[0].ring[0], at(19.04, 72.82));

    assert!(matches!(
        zones::create(&pool, "Bandra", &bandra()).await,
        Err(RepoError::ZoneExists)
    ));
    // Two points are no area, and a bow-tie crosses itself.
    let bow = [
        at(19.0, 72.0),
        at(19.1, 72.1),
        at(19.1, 72.0),
        at(19.0, 72.1),
    ];
    for ring in [&bandra()[..2], &bow[..]] {
        assert!(matches!(
            zones::create(&pool, "Bad", ring).await,
            Err(RepoError::InvalidZone)
        ));
    }
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn offer_accept_pickup_deliver(pool: PgPool) {
    let t = town(&pool).await;
    let (r, other) = (rider(&pool, "ravi").await, rider(&pool, "other").await);
    let o = paid_order(&pool, &t).await;
    assert_eq!(status(&pool, o).await, (OrderStatus::Paid, Searching));
    assert_eq!(
        deliveries::searching(&pool).await.unwrap(),
        [(o, at(SHOP.0, SHOP.1))]
    );

    assert!(deliveries::offer(&pool, o, r).await.unwrap());
    let job = deliveries::active_for(&pool, r).await.unwrap().unwrap();
    assert_eq!(
        (job.order_id, job.status, job.shop_name.as_str()),
        (o, Offered, "Sidhi")
    );
    // Only the rider it was offered to can answer, in order.
    assert!(!deliveries::accept(&pool, o, other).await.unwrap());
    assert!(deliveries::pickup(&pool, o, r).await.unwrap().is_none());
    assert!(deliveries::accept(&pool, o, r).await.unwrap());
    assert!(deliveries::pickup(&pool, o, other).await.unwrap().is_none());
    deliveries::pickup(&pool, o, r).await.unwrap().unwrap();
    assert_eq!(
        status(&pool, o).await,
        (OrderStatus::OutForDelivery, PickedUp)
    );

    assert!(
        deliveries::start_deliver(&pool, o, other)
            .await
            .unwrap()
            .is_none()
    );
    // Dropping the guard (the ledger call failed) changes nothing.
    drop(
        deliveries::start_deliver(&pool, o, r)
            .await
            .unwrap()
            .unwrap(),
    );
    assert_eq!(
        status(&pool, o).await,
        (OrderStatus::OutForDelivery, PickedUp)
    );
    let done = deliveries::start_deliver(&pool, o, r)
        .await
        .unwrap()
        .unwrap()
        .commit()
        .await
        .unwrap();
    assert_eq!(done.status, OrderStatus::Delivered);
    assert_eq!(status(&pool, o).await, (OrderStatus::Delivered, Delivered));
    assert!(deliveries::active_for(&pool, r).await.unwrap().is_none());

    let kinds: Vec<String> = orders::unsent(&pool, 20)
        .await
        .unwrap()
        .into_iter()
        .filter(|m| !m.subject.starts_with("rider."))
        .map(|m| m.subject)
        .collect();
    assert_eq!(
        kinds,
        [
            "order.placed",
            "order.paid",
            "delivery.assigned",
            "order.out_for_delivery",
            "order.delivered"
        ]
    );
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn one_rider_per_order_and_one_order_per_rider(pool: PgPool) {
    let t = town(&pool).await;
    let (a, b) = (rider(&pool, "a").await, rider(&pool, "b").await);
    let (o1, o2) = (paid_order(&pool, &t).await, paid_order(&pool, &t).await);

    let (x, y) = tokio::join!(
        deliveries::offer(&pool, o1, a),
        deliveries::offer(&pool, o1, b)
    );
    assert_eq!(
        u8::from(x.unwrap()) + u8::from(y.unwrap()),
        1,
        "one rider per order"
    );
    let d = deliveries::get(&pool, o1).await.unwrap().unwrap();
    let busy = d.rider_id.unwrap();
    assert!(
        !deliveries::offer(&pool, o2, busy).await.unwrap(),
        "rider already has an offer"
    );
    let free = if busy == a { b } else { a };
    assert!(deliveries::offer(&pool, o2, free).await.unwrap());
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn eligible_riders_keep_distance_order(pool: PgPool) {
    let t = town(&pool).await;
    let near = rider(&pool, "near").await;
    let off = rider(&pool, "off").await;
    let outside = rider(&pool, "outside").await;
    let far = rider(&pool, "far").await;
    riders::set_duty(&pool, off, false).await.unwrap();
    let o = paid_order(&pool, &t).await;
    let c = |rider, lat, lon| Candidate {
        rider,
        at: at(lat, lon),
    };
    let all = [
        c(near, 19.061, 72.831),
        c(off, 19.062, 72.832),
        c(outside, 19.02, 72.83),
        c(far, 19.07, 72.85),
    ];
    assert_eq!(
        deliveries::eligible(&pool, o, &all).await.unwrap(),
        [near, far]
    );

    // Saying no takes a rider out of the running for this order.
    assert!(deliveries::offer(&pool, o, near).await.unwrap());
    assert_eq!(
        deliveries::eligible(&pool, o, &all).await.unwrap(),
        [far],
        "busy with an offer"
    );
    assert!(deliveries::release(&pool, o, near).await.unwrap());
    assert_eq!(status(&pool, o).await.1, Searching);
    assert_eq!(
        deliveries::eligible(&pool, o, &all).await.unwrap(),
        [far],
        "just declined"
    );
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn ignored_offers_lapse(pool: PgPool) {
    let t = town(&pool).await;
    let r = rider(&pool, "r").await;
    let o = paid_order(&pool, &t).await;
    assert!(deliveries::offer(&pool, o, r).await.unwrap());
    assert_eq!(deliveries::lapse_offers(&pool, 45).await.unwrap(), 0);
    sqlx::query("update deliveries set offered_at = now() - interval '46 seconds'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(deliveries::lapse_offers(&pool, 45).await.unwrap(), 1);
    assert_eq!(status(&pool, o).await.1, Searching);
    assert!(!deliveries::accept(&pool, o, r).await.unwrap(), "too late");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn cancel_and_pickup_cannot_both_win(pool: PgPool) {
    let t = town(&pool).await;
    let r = rider(&pool, "r").await;
    for round in 0..10 {
        let o = paid_order(&pool, &t).await;
        assert!(
            deliveries::offer(&pool, o, r).await.unwrap(),
            "round {round}"
        );
        assert!(deliveries::accept(&pool, o, r).await.unwrap());
        let cancel = async {
            match orders::start_transition(&pool, o, &[OrderStatus::Paid], OrderStatus::Cancelled)
                .await
                .unwrap()
            {
                Some(p) => {
                    p.commit().await.unwrap();
                    true
                }
                None => false,
            }
        };
        let (cancelled, picked) = tokio::join!(cancel, deliveries::pickup(&pool, o, r));
        let picked = picked.unwrap().is_some();
        assert!(
            cancelled != picked,
            "round {round}: cancelled={cancelled} picked={picked}"
        );
        if cancelled {
            assert_eq!(status(&pool, o).await, (OrderStatus::Cancelled, Cancelled));
        } else {
            deliveries::start_deliver(&pool, o, r)
                .await
                .unwrap()
                .unwrap()
                .commit()
                .await
                .unwrap();
        }
        assert!(
            deliveries::active_for(&pool, r).await.unwrap().is_none(),
            "rider is free again"
        );
    }
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn shop_delivers_itself_only_without_a_rider(pool: PgPool) {
    let t = town(&pool).await;
    let r = rider(&pool, "r").await;
    let o = paid_order(&pool, &t).await;
    assert!(deliveries::offer(&pool, o, r).await.unwrap());
    // Offered but not accepted: the shop may take it over, and the rider is freed.
    deliveries::start_self_deliver(&pool, o)
        .await
        .unwrap()
        .unwrap()
        .commit()
        .await
        .unwrap();
    assert_eq!(status(&pool, o).await, (OrderStatus::Delivered, Cancelled));
    assert!(!deliveries::accept(&pool, o, r).await.unwrap());

    let o = paid_order(&pool, &t).await;
    assert!(deliveries::offer(&pool, o, r).await.unwrap());
    assert!(deliveries::accept(&pool, o, r).await.unwrap());
    assert!(matches!(
        deliveries::start_self_deliver(&pool, o).await,
        Err(RepoError::RiderAssigned)
    ));
    assert!(matches!(
        riders::set_duty(&pool, r, false).await,
        Err(RepoError::OnDelivery)
    ));
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn admins_are_made_not_born(pool: PgPool) {
    let email = Email::parse("boss@x.com").unwrap();
    assert!(!users::make_admin(&pool, &email).await.unwrap());
    let id = user(&pool, "boss").await;
    assert!(!users::is_admin(&pool, id).await.unwrap());
    assert!(users::make_admin(&pool, &email).await.unwrap());
    assert!(users::is_admin(&pool, id).await.unwrap());
}

async fn events(pool: &PgPool, kind: &str) -> Vec<serde_json::Value> {
    orders::unsent(pool, 100)
        .await
        .unwrap()
        .into_iter()
        .filter(|m| m.subject == kind)
        .map(|m| m.payload["payload"].clone())
        .collect()
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn events_say_what_the_live_views_need(pool: PgPool) {
    let t = town(&pool).await;
    let r = rider(&pool, "r").await;
    let o = paid_order(&pool, &t).await;
    let zone = serde_json::json!(t.zone);
    assert_eq!(events(&pool, "order.placed").await[0]["zone_id"], zone);
    assert_eq!(events(&pool, "order.paid").await[0]["zone_id"], zone);

    // On duty was already said once; saying it again is not news.
    riders::set_duty(&pool, r, true).await.unwrap();
    assert_eq!(events(&pool, "rider.on_duty").await.len(), 1);
    // Turning down an offer isn't a hand-back; giving up an accepted order is.
    assert!(deliveries::offer(&pool, o, r).await.unwrap());
    assert!(matches!(
        riders::set_duty(&pool, r, false).await,
        Err(RepoError::OnDelivery)
    ));
    assert!(deliveries::release(&pool, o, r).await.unwrap());
    assert!(events(&pool, "delivery.released").await.is_empty());
    assert!(deliveries::offer(&pool, o, r).await.unwrap());
    assert!(deliveries::accept(&pool, o, r).await.unwrap());
    assert!(deliveries::release(&pool, o, r).await.unwrap());
    assert!(!deliveries::release(&pool, o, r).await.unwrap());
    let back = events(&pool, "delivery.released").await;
    assert_eq!(
        (back.len(), &back[0]["rider_id"]),
        (1, &serde_json::json!(r))
    );
    assert!(
        events(&pool, "rider.off_duty").await.is_empty(),
        "refused earlier"
    );
    riders::set_duty(&pool, r, false).await.unwrap();
    assert_eq!(events(&pool, "rider.off_duty").await.len(), 1);
}
