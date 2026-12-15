//! GPS history in QuestDB (design §6 row 6, §7.3).

use adapters::tracks::Tracks;
use chrono::{Duration, SubsecRound, Utc};
use domain::{LatLon, UserId};

/// QuestDB makes writes readable a moment after accepting them.
async fn settled(t: &Tracks, r: UserId, want: usize) -> Vec<LatLon> {
    let (from, to) = (
        Utc::now() - Duration::hours(1),
        Utc::now() + Duration::hours(1),
    );
    for _ in 0..50 {
        let got = t.route(r, from, to).await.unwrap();
        if got.len() >= want {
            return got;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    t.route(r, from, to).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn route_is_in_time_order_and_resends_are_stored_once() {
    let url = std::env::var("QUESTDB_URL").expect("QUESTDB_URL must be set (load .env)");
    let t = Tracks::connect(&url).await.unwrap();
    let t2 = Tracks::connect(&url).await.unwrap(); // connecting twice is fine
    let now = Utc::now().trunc_subsecs(3);
    let r = UserId::new();
    let p = |secs, lat| {
        (
            now - Duration::seconds(secs),
            LatLon::new(lat, 72.83).unwrap(),
            Some(5.0),
        )
    };
    let (a, b, c) = (p(30, 19.01), p(20, 19.02), p(10, 19.03));

    t.append(r, &[c, a]).await.unwrap();
    assert_eq!(settled(&t, r, 2).await, [a.1, c.1]);
    // The phone didn't hear back, so it sends everything again, plus a new one.
    t2.append(r, &[a, b, c]).await.unwrap();
    assert_eq!(settled(&t, r, 3).await, [a.1, b.1, c.1]);

    let only_b = t
        .route(r, now - Duration::seconds(25), now - Duration::seconds(15))
        .await
        .unwrap();
    assert_eq!(only_b, [b.1]);
    t.append(r, &[]).await.unwrap();
    assert!(
        t.route(UserId::new(), now - Duration::hours(1), now)
            .await
            .unwrap()
            .is_empty()
    );
    t.ping().await.unwrap();
}
