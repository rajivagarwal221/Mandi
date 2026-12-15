//! Latest rider positions in Redis GEO (design §7.3).

use adapters::positions::Positions;
use chrono::{Duration, Utc};
use domain::{LatLon, UserId};

fn at(lat: f64, lon: f64) -> LatLon {
    LatLon::new(lat, lon).unwrap()
}

async fn positions() -> Positions {
    let conn =
        redis::Client::open(std::env::var("REDIS_URL").expect("REDIS_URL must be set (load .env)"))
            .unwrap()
            .get_connection_manager()
            .await
            .unwrap();
    Positions::new(conn, &format!("test:{}", uuid::Uuid::now_v7()))
}

#[tokio::test]
async fn nearest_fresh_riders_first() {
    let p = positions().await;
    let now = Utc::now();
    let (near, far, stale, away) = (UserId::new(), UserId::new(), UserId::new(), UserId::new());
    p.update(far, at(19.08, 72.85), now).await.unwrap();
    p.update(near, at(19.061, 72.831), now).await.unwrap();
    p.update(stale, at(19.06, 72.83), now - Duration::seconds(61))
        .await
        .unwrap();
    p.update(away, at(18.5, 73.8), now).await.unwrap(); // Pune

    let shop = at(19.06, 72.83);
    let found: Vec<UserId> = p
        .nearby(shop, 10_000.0, now)
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.rider)
        .collect();
    assert_eq!(found, [near, far]);
    // A stale rider isn't offered work, but their last position is still known.
    assert_eq!(p.get(stale).await.unwrap().unwrap().at, shop);

    p.remove(near).await.unwrap();
    assert!(p.get(near).await.unwrap().is_none());
    assert_eq!(p.nearby(shop, 10_000.0, now).await.unwrap().len(), 1);
    for r in [far, stale, away] {
        p.remove(r).await.unwrap();
    }
}

#[tokio::test]
async fn late_pings_never_move_a_rider_backwards() {
    let p = positions().await;
    let now = Utc::now();
    let r = UserId::new();
    assert!(p.update(r, at(19.07, 72.84), now).await.unwrap());
    assert!(
        !p.update(r, at(19.0, 72.8), now - Duration::seconds(5))
            .await
            .unwrap()
    );
    let last = p.get(r).await.unwrap().unwrap();
    assert_eq!(
        (last.at, last.seen_at.timestamp_millis()),
        (at(19.07, 72.84), now.timestamp_millis())
    );
    // Redis GEO stops at 85° north; that's a skipped ping, not an error.
    assert!(
        !p.update(r, at(89.0, 0.0), now + Duration::seconds(1))
            .await
            .unwrap()
    );
    p.remove(r).await.unwrap();
}
