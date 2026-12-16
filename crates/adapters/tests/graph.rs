//! Account links in Neo4j (design §6 row 5, §7.6).

use adapters::graph::Graph;
use domain::UserId;

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("{k} must be set (load .env)"))
}

async fn graph() -> Graph {
    let space = format!("test-{}", uuid::Uuid::now_v7());
    Graph::connect(
        &env("NEO4J_URL"),
        &env("NEO4J_USER"),
        &env("NEO4J_PASSWORD"),
        &space,
    )
    .await
    .unwrap()
}

fn t(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

#[tokio::test]
async fn a_ring_is_found_three_steps_away_but_not_four() {
    let g = graph().await;
    let [bad, one, two, three, four] = [(); 5].map(|()| UserId::new());
    // Each shares one thing with the next: bad -a- one -b- two -c- three -d- four
    g.link(bad, &t(&["a"])).await.unwrap();
    g.link(one, &t(&["a", "b"])).await.unwrap();
    g.link(two, &t(&["b", "c"])).await.unwrap();
    g.link(three, &t(&["c", "d"])).await.unwrap();
    for _ in 0..2 {
        // The same event twice changes nothing.
        g.link(four, &t(&["d"])).await.unwrap();
        g.flag(bad, true).await.unwrap();
    }
    for (who, steps) in [
        (one, Some(1)),
        (two, Some(2)),
        (three, Some(3)),
        (four, None),
    ] {
        assert_eq!(g.steps_to_flagged(who, &[]).await.unwrap(), steps);
    }
    // Being flagged yourself isn't a link to someone who is.
    assert_eq!(g.steps_to_flagged(bad, &[]).await.unwrap(), None);
    // A brand-new account counts by what it is using right now.
    let fresh = UserId::new();
    assert_eq!(
        g.steps_to_flagged(fresh, &t(&["b", "new"])).await.unwrap(),
        Some(2)
    );
    assert_eq!(g.steps_to_flagged(fresh, &t(&["new"])).await.unwrap(), None);
    assert_eq!(g.steps_to_flagged(fresh, &[]).await.unwrap(), None);

    g.flag(bad, false).await.unwrap();
    assert_eq!(g.steps_to_flagged(one, &[]).await.unwrap(), None);
    g.ping().await.unwrap();
    g.clear().await.unwrap();
}

#[tokio::test]
async fn a_crowded_address_links_nobody() {
    let g = graph().await;
    let bad = UserId::new();
    g.flag(bad, true).await.unwrap();
    g.link(bad, &t(&["hostel"])).await.unwrap();
    for _ in 0..18 {
        g.link(UserId::new(), &t(&["hostel"])).await.unwrap();
    }
    let me = UserId::new();
    g.link(me, &t(&["hostel", "flat"])).await.unwrap(); // the 20th
    assert_eq!(g.steps_to_flagged(me, &[]).await.unwrap(), Some(1));
    g.link(UserId::new(), &t(&["hostel"])).await.unwrap(); // the 21st
    assert_eq!(g.steps_to_flagged(me, &[]).await.unwrap(), None);
    // Nor does it carry a link further along.
    let flatmate = UserId::new();
    assert_eq!(
        g.steps_to_flagged(flatmate, &t(&["flat"])).await.unwrap(),
        None
    );
    g.clear().await.unwrap();
}
