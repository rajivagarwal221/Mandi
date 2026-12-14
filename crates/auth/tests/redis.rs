use auth::{LoginLimiter, SessionStore};
use domain::UserId;
use redis::aio::ConnectionManager;
use uuid::Uuid;

async fn conn() -> ConnectionManager {
    let url = std::env::var("REDIS_URL").expect("REDIS_URL must be set (load .env)");
    redis::Client::open(url)
        .unwrap()
        .get_connection_manager()
        .await
        .unwrap()
}

fn unique_email() -> String {
    format!("{}@test.mandi", Uuid::now_v7())
}

#[tokio::test]
async fn session_round_trip() {
    let store = SessionStore::new(conn().await, 60);
    let user = UserId::new();
    let token = store.create(user).await.unwrap();
    assert_eq!(store.get(token.as_str()).await.unwrap(), Some(user));
}

#[tokio::test]
async fn revoked_token_is_gone() {
    let store = SessionStore::new(conn().await, 60);
    let token = store.create(UserId::new()).await.unwrap();
    store.revoke(token.as_str()).await.unwrap();
    assert_eq!(store.get(token.as_str()).await.unwrap(), None);
}

#[tokio::test]
async fn unknown_token_is_none() {
    let store = SessionStore::new(conn().await, 60);
    assert_eq!(store.get("no-such-token").await.unwrap(), None);
}

#[tokio::test]
async fn token_is_not_stored_raw() {
    let mut c = conn().await;
    let store = SessionStore::new(c.clone(), 60);
    let token = store.create(UserId::new()).await.unwrap();
    let exists: bool = redis::cmd("EXISTS")
        .arg(format!("session:{}", token.as_str()))
        .query_async(&mut c)
        .await
        .unwrap();
    assert!(!exists);
}

#[tokio::test]
async fn ping_works() {
    let store = SessionStore::new(conn().await, 60);
    store.ping().await.unwrap();
}

#[tokio::test]
async fn limiter_blocks_after_five() {
    let limiter = LoginLimiter::new(conn().await, 5, 900);
    let email = unique_email();
    for _ in 0..5 {
        assert!(!limiter.is_blocked(&email).await.unwrap());
        limiter.record_failure(&email).await.unwrap();
    }
    assert!(limiter.is_blocked(&email).await.unwrap());
    limiter.clear(&email).await.unwrap();
    assert!(!limiter.is_blocked(&email).await.unwrap());
}

#[tokio::test]
async fn limiter_window_is_set() {
    let mut c = conn().await;
    let limiter = LoginLimiter::new(c.clone(), 5, 900);
    let email = unique_email();
    limiter.record_failure(&email).await.unwrap();
    let ttl: i64 = redis::cmd("TTL")
        .arg(format!("login_fail:{email}"))
        .query_async(&mut c)
        .await
        .unwrap();
    assert!((1..=900).contains(&ttl), "ttl was {ttl}");
}
