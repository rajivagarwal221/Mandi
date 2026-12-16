use api::{AppState, router};
use auth::{LoginLimiter, SessionStore};
use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

async fn app(pool: PgPool) -> Router {
    let url = std::env::var("REDIS_URL").expect("REDIS_URL must be set (load .env)");
    let conn = redis::Client::open(url)
        .unwrap()
        .get_connection_manager()
        .await
        .unwrap();
    router(AppState {
        pool,
        phones: adapters::phones::PhoneCodes::new(conn.clone(), "test:unused"),
        telegram: None,
        social: None,
        sessions: SessionStore::new(conn.clone(), 604_800),
        limiter: LoginLimiter::new(conn.clone(), 5, 900),
        cart: adapters::cart::Cart::new(conn.clone()),
        positions: adapters::positions::Positions::new(conn, "test:unused"),
        tracks: None,
        nats: None,
        cookie_secure: false,
        catalog: None,
        money: None,
        analytics: None,
        live: None,
        meaning: None,
        fraud: None,
        feeds: None,
        web_dist: None,
    })
}

/// Sends one request. `auth` is either a full `Cookie` header value
/// ("mandi_session=...") or a `Bearer ...` value for `Authorization`.
async fn send(
    app: &Router,
    method: Method,
    path: &str,
    auth: Option<&str>,
    body: Option<Value>,
    content_type: &str,
) -> (StatusCode, Option<String>, Value) {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(a) = auth {
        req = if a.starts_with("Bearer ") {
            req.header(header::AUTHORIZATION, a)
        } else {
            req.header(header::COOKIE, a)
        };
    }
    let req = match body {
        Some(b) => req
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let set_cookie = res
        .headers()
        .get(header::SET_COOKIE)
        .map(|v| v.to_str().unwrap().to_owned());
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, set_cookie, value)
}

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    send(app, method, path, cookie, body, "application/json").await
}

fn unique(prefix: &str) -> String {
    format!("{prefix}-{}@x.com", Uuid::now_v7())
}

/// "mandi_session=abc; HttpOnly; ..." → "mandi_session=abc"
fn cookie_pair(set_cookie: &str) -> String {
    set_cookie.split(';').next().unwrap().to_owned()
}

async fn signup(app: &Router, email: &str) -> String {
    let (status, set_cookie, _) = call(
        app,
        Method::POST,
        "/auth/signup",
        None,
        Some(json!({"email": email, "password": "correct horse"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    cookie_pair(&set_cookie.unwrap())
}

async fn create_shop(app: &Router, cookie: &str, name: &str) -> String {
    let (status, _, body) = call(
        app,
        Method::POST,
        "/shops",
        Some(cookie),
        Some(json!({"name": name})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    body["id"].as_str().unwrap().to_owned()
}

async fn add_member(
    app: &Router,
    cookie: &str,
    shop: &str,
    email: &str,
    role: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = call(
        app,
        Method::POST,
        &format!("/shops/{shop}/members"),
        Some(cookie),
        Some(json!({"email": email, "role": role})),
    )
    .await;
    (status, body)
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn signup_sets_cookie_and_me_works(pool: PgPool) {
    let app = app(pool).await;
    let email = unique("priya");
    let (status, set_cookie, body) = call(
        &app,
        Method::POST,
        "/auth/signup",
        None,
        Some(json!({"email": email, "password": "correct horse"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["email"], email);
    let set_cookie = set_cookie.unwrap();
    assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
    assert!(set_cookie.contains("SameSite=Lax"), "{set_cookie}");

    let (status, _, me) = call(
        &app,
        Method::GET,
        "/me",
        Some(&cookie_pair(&set_cookie)),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["email"], email);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn signup_twice_different_case_409(pool: PgPool) {
    let app = app(pool).await;
    let email = unique("Asha");
    signup(&app, &email).await;
    let (status, _, body) = call(
        &app,
        Method::POST,
        "/auth/signup",
        None,
        Some(json!({"email": email.to_lowercase(), "password": "correct horse"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "email_taken");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn login_wrong_password_401(pool: PgPool) {
    let app = app(pool).await;
    let email = unique("ravi");
    signup(&app, &email).await;
    let (status, set_cookie, body) = call(
        &app,
        Method::POST,
        "/auth/login",
        None,
        Some(json!({"email": email, "password": "wrong password"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(set_cookie.is_none());
    assert_eq!(body["error"], "invalid_credentials");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn unknown_email_and_wrong_password_same_response(pool: PgPool) {
    let app = app(pool).await;
    let email = unique("known");
    signup(&app, &email).await;
    let wrong = call(
        &app,
        Method::POST,
        "/auth/login",
        None,
        Some(json!({"email": email, "password": "wrong password"})),
    )
    .await;
    let unknown = call(
        &app,
        Method::POST,
        "/auth/login",
        None,
        Some(json!({"email": unique("nobody"), "password": "wrong password"})),
    )
    .await;
    assert_eq!(wrong.0, StatusCode::UNAUTHORIZED);
    assert_eq!(unknown.0, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.2, unknown.2);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn sixth_bad_login_429(pool: PgPool) {
    let app = app(pool).await;
    let email = unique("guess");
    signup(&app, &email).await;
    for _ in 0..5 {
        let (status, _, _) = call(
            &app,
            Method::POST,
            "/auth/login",
            None,
            Some(json!({"email": email, "password": "wrong password"})),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, _, body) = call(
        &app,
        Method::POST,
        "/auth/login",
        None,
        Some(json!({"email": email, "password": "correct horse"})),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"], "too_many_attempts");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn logout_then_reuse_cookie_401(pool: PgPool) {
    let app = app(pool).await;
    let cookie = signup(&app, &unique("out")).await;
    let (status, set_cookie, _) =
        call(&app, Method::POST, "/auth/logout", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(set_cookie.unwrap().contains("Max-Age=0"));
    let (status, _, _) = call(&app, Method::GET, "/me", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn garbage_cookie_401(pool: PgPool) {
    let app = app(pool).await;
    let (status, _, body) = call(&app, Method::GET, "/me", Some("mandi_session=zzz"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "unauthorized");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn bearer_token_works(pool: PgPool) {
    let app = app(pool).await;
    let cookie = signup(&app, &unique("app")).await;
    let token = cookie.trim_start_matches("mandi_session=");
    let (status, _, _) = call(
        &app,
        Method::GET,
        "/me",
        Some(&format!("Bearer {token}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = call(&app, Method::GET, "/me", Some("Bearer zzz"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn bad_json_body_is_json_error(pool: PgPool) {
    let app = app(pool).await;
    let cookie = signup(&app, &unique("body")).await;
    let (status, _, body) = call(
        &app,
        Method::POST,
        "/shops",
        Some(&cookie),
        Some(json!({"nam": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"], "invalid_body");
    let (status, _, body) = send(
        &app,
        Method::POST,
        "/shops",
        Some(&cookie),
        Some(json!({"name": "x"})),
        "text/plain",
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(body["error"], "unsupported_media_type");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn create_and_list_shop(pool: PgPool) {
    let app = app(pool).await;
    let cookie = signup(&app, &unique("owner")).await;
    let (status, _, body) = call(
        &app,
        Method::POST,
        "/shops",
        Some(&cookie),
        Some(json!({"name": "  Sidhi Florals "})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["name"], "Sidhi Florals");
    assert_eq!(body["role"], "owner");
    let (status, _, list) = call(&app, Method::GET, "/shops", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn empty_shop_list_is_empty_array(pool: PgPool) {
    let app = app(pool).await;
    let cookie = signup(&app, &unique("empty")).await;
    let (status, _, list) = call(&app, Method::GET, "/shops", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list, json!([]));
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn non_member_gets_404(pool: PgPool) {
    let app = app(pool).await;
    let a = signup(&app, &unique("a")).await;
    let b = signup(&app, &unique("b")).await;
    let shop = create_shop(&app, &a, "Aahar").await;
    let (status, _, theirs) =
        call(&app, Method::GET, &format!("/shops/{shop}"), Some(&b), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, missing) = call(
        &app,
        Method::GET,
        &format!("/shops/{}", Uuid::now_v7()),
        Some(&b),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(theirs, missing);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn bad_uuid_gets_400(pool: PgPool) {
    let app = app(pool).await;
    let cookie = signup(&app, &unique("uuid")).await;
    let (status, _, body) = call(&app, Method::GET, "/shops/not-a-uuid", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "bad_id");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn owner_adds_staff_and_staff_can_view_not_edit(pool: PgPool) {
    let app = app(pool).await;
    let owner = signup(&app, &unique("owner")).await;
    let staff_email = unique("staff");
    let staff = signup(&app, &staff_email).await;
    let shop = create_shop(&app, &owner, "Aahar").await;

    let (status, body) = add_member(&app, &owner, &shop, &staff_email, "staff").await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["role"], "staff");

    let (status, _, body) = call(
        &app,
        Method::GET,
        &format!("/shops/{shop}"),
        Some(&staff),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["role"], "staff");

    let (status, _, body) = call(
        &app,
        Method::PATCH,
        &format!("/shops/{shop}"),
        Some(&staff),
        Some(json!({"name": "Mine"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "forbidden");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn manager_can_rename_but_cannot_add_members_403(pool: PgPool) {
    let app = app(pool).await;
    let owner = signup(&app, &unique("owner")).await;
    let manager_email = unique("manager");
    let manager = signup(&app, &manager_email).await;
    let third = unique("third");
    signup(&app, &third).await;
    let shop = create_shop(&app, &owner, "Aahar").await;
    add_member(&app, &owner, &shop, &manager_email, "manager").await;

    let (status, _, body) = call(
        &app,
        Method::PATCH,
        &format!("/shops/{shop}"),
        Some(&manager),
        Some(json!({"name": "Aahar Kitchen"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["name"], "Aahar Kitchen");

    let (status, _) = add_member(&app, &manager, &shop, &third, "staff").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn cannot_add_owner_role_422(pool: PgPool) {
    let app = app(pool).await;
    let owner = signup(&app, &unique("owner")).await;
    let other = unique("other");
    signup(&app, &other).await;
    let shop = create_shop(&app, &owner, "Aahar").await;
    let (status, body) = add_member(&app, &owner, &shop, &other, "owner").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"], "cannot_add_owner");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn adding_existing_member_409(pool: PgPool) {
    let app = app(pool).await;
    let owner_email = unique("owner");
    let owner = signup(&app, &owner_email).await;
    let b = unique("b");
    signup(&app, &b).await;
    let shop = create_shop(&app, &owner, "Aahar").await;

    assert_eq!(
        add_member(&app, &owner, &shop, &b, "staff").await.0,
        StatusCode::CREATED
    );
    let (status, body) = add_member(&app, &owner, &shop, &b, "manager").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "already_member");
    let (status, _) = add_member(&app, &owner, &shop, &owner_email, "staff").await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn add_unknown_email_422(pool: PgPool) {
    let app = app(pool).await;
    let owner = signup(&app, &unique("owner")).await;
    let shop = create_shop(&app, &owner, "Aahar").await;
    let (status, body) = add_member(&app, &owner, &shop, &unique("ghost"), "staff").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"], "no_such_user");
}

#[sqlx::test(migrator = "adapters::pg::MIGRATOR")]
async fn members_list_owner_first(pool: PgPool) {
    let app = app(pool).await;
    let owner = signup(&app, &unique("zed")).await;
    let staff = unique("amy");
    signup(&app, &staff).await;
    let shop = create_shop(&app, &owner, "Aahar").await;
    add_member(&app, &owner, &shop, &staff, "staff").await;

    let (status, _, list) = call(
        &app,
        Method::GET,
        &format!("/shops/{shop}/members"),
        Some(&owner),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["role"], "owner");
    assert_eq!(list[1]["email"], staff);
}
