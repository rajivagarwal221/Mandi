//! The inbox and activity tables, on a real Cassandra.

use adapters::feeds::{Activity, Cursor, Feeds, Notice};
use chrono::{DateTime, Duration, SubsecRound, Utc};
use domain::{NoticeKind, ShopId, UserId};
use uuid::Uuid;

async fn feeds() -> Feeds {
    let addr = std::env::var("CASSANDRA_ADDR").expect("CASSANDRA_ADDR must be set (load .env)");
    let keyspace = format!("t{}", Uuid::now_v7().simple());
    Feeds::connect(&addr, &keyspace).await.unwrap()
}

/// Cassandra keeps milliseconds.
fn now() -> DateTime<Utc> {
    Utc::now().trunc_subsecs(3)
}

fn notice(at: DateTime<Utc>) -> Notice {
    Notice {
        at,
        id: Uuid::now_v7(),
        kind: NoticeKind::ShopOrderPaid,
        about: Uuid::now_v7(),
        shop: Some(ShopId::new()),
    }
}

#[tokio::test]
async fn notices_come_newest_first_once_each_and_never_to_anyone_else() {
    let f = feeds().await;
    let (me, colleague, stranger) = (UserId::new(), UserId::new(), UserId::new());
    let at = now();
    let friend = Notice {
        kind: NoticeKind::FriendAsked,
        shop: None,
        ..notice(at)
    };
    let older = notice(at - Duration::hours(1));
    f.notify(&[me, colleague], &older).await.unwrap();
    f.notify(&[me], &friend).await.unwrap();
    f.notify(&[me, colleague], &older).await.unwrap(); // told again

    assert_eq!(f.notices(me, None, 10).await.unwrap(), [friend, older]);
    assert_eq!(f.notices(colleague, None, 10).await.unwrap(), [older]);
    assert_eq!(f.notices(stranger, None, 10).await.unwrap(), []);

    let yesterday = at - Duration::days(1);
    assert_eq!(f.unread(me, yesterday, 100).await.unwrap(), 2);
    assert_eq!(f.unread(me, older.at, 100).await.unwrap(), 1);
    assert_eq!(f.unread(me, at, 100).await.unwrap(), 0);
    assert_eq!(f.unread(me, yesterday, 1).await.unwrap(), 1, "stops at 1");
    f.drop_keyspace().await.unwrap();
}

#[tokio::test]
async fn pages_neither_skip_nor_repeat_notices_from_the_same_moment() {
    let f = feeds().await;
    let (me, at) = (UserId::new(), now());
    let mut all: Vec<Notice> = (0..5).map(|_| notice(at)).collect();
    for n in &all {
        f.notify(&[me], n).await.unwrap();
    }
    let mut seen = vec![];
    let mut before = None;
    loop {
        let page = f.notices(me, before, 2).await.unwrap();
        let Some(last) = page.last() else { break };
        before = Some(Cursor {
            at: last.at,
            id: last.id,
        });
        seen.extend(page);
    }
    all.sort_by_key(|n| std::cmp::Reverse(n.id));
    assert_eq!(seen, all);
    f.drop_keyspace().await.unwrap();
}

#[tokio::test]
async fn nothing_older_than_ninety_days_comes_back() {
    let f = feeds().await;
    let me = UserId::new();
    let old = notice(now() - Duration::days(91));
    let recent = notice(now() - Duration::days(89));
    for n in [&old, &recent] {
        f.notify(&[me], n).await.unwrap();
        let did = Activity {
            at: n.at,
            id: n.id,
            person: me,
            shop: ShopId::new(),
        };
        f.acted(&did).await.unwrap();
    }
    assert_eq!(f.notices(me, None, 10).await.unwrap(), [recent]);
    let acts = f.activity(&[me], None, 10).await.unwrap();
    assert_eq!(acts.iter().map(|a| a.id).collect::<Vec<_>>(), [recent.id]);
    f.drop_keyspace().await.unwrap();
}

#[tokio::test]
async fn a_timeline_mixes_people_by_time_and_forgets_one_at_once() {
    let f = feeds().await;
    let (a, b, unasked) = (UserId::new(), UserId::new(), UserId::new());
    let start = now();
    let did = |person, minutes| Activity {
        at: start - Duration::minutes(minutes),
        id: Uuid::now_v7(),
        person,
        shop: ShopId::new(),
    };
    let (a1, b2, a3, b4) = (did(a, 1), did(b, 2), did(a, 3), did(b, 4));
    for x in [b4, a1, a3, b2, did(unasked, 0)] {
        f.acted(&x).await.unwrap();
    }
    let people = [a, b];
    assert_eq!(f.activity(&people, None, 3).await.unwrap(), [a1, b2, a3]);
    let rest = Some(Cursor {
        at: a3.at,
        id: a3.id,
    });
    assert_eq!(f.activity(&people, rest, 3).await.unwrap(), [b4]);
    assert_eq!(f.activity(&[], None, 3).await.unwrap(), []);

    f.forget(a).await.unwrap();
    assert_eq!(f.activity(&people, None, 9).await.unwrap(), [b2, b4]);
    f.acted(&a1).await.unwrap(); // sharing again later still works
    assert_eq!(f.activity(&[a], None, 9).await.unwrap(), [a1]);
    f.clear().await.unwrap();
    assert_eq!(f.activity(&people, None, 9).await.unwrap(), []);
    f.drop_keyspace().await.unwrap();
}
