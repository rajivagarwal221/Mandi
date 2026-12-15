//! Pretend riders. They use the same HTTP API as the rider app, so a demo
//! with them exercises the real thing.

use adapters::analytics::{Sale, SoldLine};
use chrono::{DateTime, Duration, Utc};
use domain::{DeliveryStatus, LatLon, OrderId, ProductId, ShopId, ZoneId};
use rand::{RngExt, SeedableRng, rngs::StdRng};
use serde::Deserialize;

/// Close enough to hand something over.
pub const ARRIVED_M: f64 = 30.0;

/// The zones `simulator seed` adds: rough outlines of three Mumbai areas.
pub const ZONES: [(&str, &[(f64, f64)]); 3] = [
    (
        "Bandra",
        &[
            (19.040, 72.818),
            (19.042, 72.842),
            (19.062, 72.850),
            (19.078, 72.842),
            (19.076, 72.822),
        ],
    ),
    (
        "Andheri",
        &[
            (19.102, 72.822),
            (19.100, 72.866),
            (19.128, 72.872),
            (19.136, 72.840),
            (19.130, 72.820),
        ],
    ),
    (
        "Dadar",
        &[
            (19.006, 72.826),
            (19.004, 72.852),
            (19.026, 72.858),
            (19.030, 72.834),
            (19.022, 72.826),
        ],
    ),
];

/// What the API tells a rider about their current order.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Job {
    pub order_id: OrderId,
    pub status: DeliveryStatus,
    pub shop: LatLon,
    pub drop_off: Option<Place>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Place {
    pub at: LatLon,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Move {
    /// Call `POST /deliveries/{order}/{step}`.
    Step(OrderId, &'static str),
    /// Ride towards this point.
    Towards(LatLon),
    /// No order: potter about.
    Wander,
}

/// What a rider at `at` does next.
pub fn decide(job: Option<&Job>, at: LatLon) -> Move {
    let Some(job) = job else {
        return Move::Wander;
    };
    let (target, step) = match (job.status, &job.drop_off) {
        (DeliveryStatus::Offered, _) => return Move::Step(job.order_id, "accept"),
        (DeliveryStatus::Assigned, _) => (job.shop, "pickup"),
        (DeliveryStatus::PickedUp, Some(home)) => (home.at, "deliver"),
        _ => return Move::Wander,
    };
    if at.distance_m(target) <= ARRIVED_M {
        Move::Step(job.order_id, step)
    } else {
        Move::Towards(target)
    }
}

/// The point `metres` further along the straight line to `to`, or `to`
/// itself once it's within reach.
pub fn ride(from: LatLon, to: LatLon, metres: f64) -> LatLon {
    let left = from.distance_m(to);
    if left <= metres {
        return to;
    }
    let part = metres / left;
    let between = |a: f64, b: f64| a + (b - a) * part;
    LatLon::new(between(from.lat(), to.lat()), between(from.lon(), to.lon())).unwrap_or(to)
}

/// What the pretend shop sells: name, price in paise, and how popular it is.
const GOODS: [(&str, i64, u32); 5] = [
    ("Red roses (12 stems)", 45_000, 5),
    ("Marigold garland", 12_000, 4),
    ("Lilies (6 stems)", 60_000, 2),
    ("Mixed bouquet", 85_000, 2),
    ("Orchid in a pot", 140_000, 1),
];
/// Orders per day at each hour in India, 0 to 23: quiet nights, a morning
/// rush and a bigger evening one.
const BUSY: [u32; 24] = [
    0, 0, 0, 0, 0, 0, 1, 2, 4, 5, 4, 3, 2, 2, 2, 3, 4, 6, 8, 7, 5, 2, 1, 0,
];

/// Made-up deliveries for the last `days` days. The same arguments always
/// give the same times, goods and amounts.
pub fn past_sales(
    shop: ShopId,
    areas: &[ZoneId],
    days: u32,
    now: DateTime<Utc>,
    seed: u64,
) -> Vec<Sale> {
    let mut rng = StdRng::seed_from_u64(seed);
    let goods = GOODS.map(|g| (ProductId::new(), g));
    let total: u32 = GOODS.iter().map(|g| g.2).sum();
    let india = Duration::minutes(330);
    let midnight = (now + india)
        .date_naive()
        .and_time(chrono::NaiveTime::MIN)
        .and_utc()
        - india;
    let mut sales = Vec::new();
    for back in 0..i64::from(days) {
        for (hour, &busy) in (0_i64..).zip(&BUSY) {
            for _ in 0..rng.random_range(0..=busy) {
                let minute = rng.random_range(0..60);
                let mut pick = rng.random_range(0..total);
                let area = rng.random_range(0..areas.len().max(1));
                let qty = rng.random_range(1..=2);
                let delivered_at = midnight - Duration::days(back)
                    + Duration::hours(hour)
                    + Duration::minutes(minute);
                let chosen = goods.iter().find(|(_, g)| {
                    let here = pick < g.2;
                    pick = pick.saturating_sub(g.2);
                    here
                });
                let Some((product, (title, price_paise, _))) = chosen else {
                    continue;
                };
                if delivered_at > now {
                    continue;
                }
                sales.push(Sale {
                    order: OrderId::new(),
                    shop,
                    zone: areas.get(area).copied(),
                    delivered_at,
                    lines: vec![SoldLine {
                        product: *product,
                        title: (*title).to_owned(),
                        qty,
                        price_paise: *price_paise,
                    }],
                });
            }
        }
    }
    sales
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(lat: f64, lon: f64) -> LatLon {
        LatLon::new(lat, lon).unwrap()
    }

    fn job(status: DeliveryStatus) -> Job {
        Job {
            order_id: OrderId::new(),
            status,
            shop: at(19.06, 72.83),
            drop_off: (status != DeliveryStatus::Offered).then_some(Place {
                at: at(19.07, 72.84),
            }),
        }
    }

    #[test]
    fn a_rider_works_through_an_order() {
        let (shop, home, street) = (at(19.06, 72.83), at(19.07, 72.84), at(19.05, 72.82));
        assert_eq!(decide(None, street), Move::Wander);
        let j = job(DeliveryStatus::Offered);
        assert_eq!(decide(Some(&j), street), Move::Step(j.order_id, "accept"));
        let j = job(DeliveryStatus::Assigned);
        assert_eq!(decide(Some(&j), street), Move::Towards(shop));
        assert_eq!(decide(Some(&j), shop), Move::Step(j.order_id, "pickup"));
        let j = job(DeliveryStatus::PickedUp);
        assert_eq!(decide(Some(&j), shop), Move::Towards(home));
        assert_eq!(decide(Some(&j), home), Move::Step(j.order_id, "deliver"));
    }

    #[test]
    fn made_up_sales_repeat_and_never_come_from_the_future() {
        let now: DateTime<Utc> = "2026-12-16T08:30:00Z".parse().unwrap();
        let shop = ShopId::new();
        let make = || past_sales(shop, &[ZoneId::new()], 30, now, 7);
        let (a, b) = (make(), make());
        let shape = |s: &[Sale]| -> Vec<_> {
            s.iter()
                .map(|s| (s.delivered_at, s.lines[0].title.clone(), s.lines[0].qty))
                .collect()
        };
        assert_eq!(shape(&a), shape(&b));
        assert!(a.len() > 500, "{}", a.len());
        assert!(a.iter().all(|s| s.delivered_at <= now && s.shop == shop));
        let earliest = now - Duration::days(30);
        assert!(a.iter().all(|s| s.delivered_at > earliest));
        assert!(
            past_sales(shop, &[], 1, now, 7)
                .iter()
                .all(|s| s.zone.is_none())
        );
    }

    #[test]
    fn riding_covers_the_asked_distance_and_stops_at_the_end() {
        let (a, b) = (at(19.05, 72.82), at(19.07, 72.84));
        let there = ride(a, b, 100.0);
        assert!((a.distance_m(there) - 100.0).abs() < 1.0);
        assert!(there.distance_m(b) < a.distance_m(b));
        assert_eq!(ride(a, b, 1e6), b);
        assert_eq!(ride(b, b, 10.0), b);
    }
}
