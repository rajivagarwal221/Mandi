//! Each person's inbox, and the timeline of where their friends ordered
//! (design §6 row 3, §7.7). Cassandra says what happened; Postgres says who
//! may still see it, and what everyone is called.

use std::time::Duration;

use adapters::{
    feeds::{Cursor, Notice},
    pg::inbox,
};
use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use domain::{NoticeKind, ShopId, UserId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    error::ApiError,
    extract::{ApiJson, CurrentUser},
    state::AppState,
};

const PAGE: i32 = 20;
/// The count stops here; nobody needs to know it's 1,374.
const MOST_UNREAD: i32 = 100;
const PATIENCE: Duration = Duration::from_secs(3);

const OFF: ApiError = ApiError::ServiceUnavailable("inbox_unavailable");

async fn ask<T>(what: impl Future<Output = anyhow::Result<T>>) -> Result<T, ApiError> {
    match tokio::time::timeout(PATIENCE, what).await {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "Cassandra failed");
            Err(OFF)
        }
        Err(_) => {
            tracing::warn!("Cassandra did not answer in time");
            Err(OFF)
        }
    }
}

#[derive(Deserialize)]
pub struct Before {
    before: Option<String>,
}

impl Before {
    fn cursor(&self) -> Result<Option<Cursor>, ApiError> {
        match &self.before {
            Some(raw) => Cursor::parse(raw)
                .map(Some)
                .ok_or(ApiError::Unprocessable("bad_page")),
            None => Ok(None),
        }
    }
}

#[derive(Serialize)]
pub struct NoticeOut {
    at: DateTime<Utc>,
    text: String,
    /// The page to open.
    link: String,
    /// Came since the inbox was last opened.
    new: bool,
}

/// What a notice says, and the page it opens.
fn words(n: &Notice, shop: &str, person: &str) -> (String, String) {
    let order = format!("/orders/{}", n.about);
    let shop_page = n
        .shop
        .map_or_else(|| "/shops".to_owned(), |s| format!("/shops/{}", s.0));
    let friends = "/friends".to_owned();
    match n.kind {
        NoticeKind::OrderApproved => (
            format!("Your order from {shop} is approved. Pay within 30 minutes to keep it."),
            order,
        ),
        NoticeKind::OrderOnTheWay => (format!("Your order from {shop} is on its way."), order),
        NoticeKind::OrderDelivered => (format!("Your order from {shop} was delivered."), order),
        NoticeKind::OrderCancelled => (
            format!("Your order from {shop} was cancelled. Anything you paid will be refunded."),
            order,
        ),
        NoticeKind::OrderExpired => (
            format!("Your order from {shop} ran out of time. You weren't charged."),
            order,
        ),
        NoticeKind::ShopOrderPaid => (format!("New paid order at {shop}."), shop_page),
        NoticeKind::ShopOrderCancelled => (
            format!("A paid order at {shop} was cancelled. Don't prepare it."),
            shop_page,
        ),
        NoticeKind::FriendAsked => (format!("{person} wants to be friends."), friends),
        NoticeKind::FriendAdded => (format!("You and {person} are friends now."), friends),
    }
}

/// `GET /inbox?before=`: newest first, 20 at a time.
pub async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(page): Query<Before>,
) -> Result<Json<Value>, ApiError> {
    let feeds = state.feeds.as_ref().ok_or(OFF)?;
    let notices = ask(feeds.notices(user.id, page.cursor()?, PAGE)).await?;
    let seen = inbox::seen_at(&state.pool, user.id).await?;
    let shops: Vec<ShopId> = notices.iter().filter_map(|n| n.shop).collect();
    let shops = inbox::shops(&state.pool, &shops).await?;
    let people: Vec<UserId> = notices.iter().map(|n| UserId(n.about)).collect();
    let people = inbox::people(&state.pool, &people).await?;
    let items: Vec<NoticeOut> = notices
        .iter()
        .map(|n| {
            let shop = n.shop.and_then(|s| shops.get(&s));
            let person = people.get(&UserId(n.about));
            let (text, link) = words(
                n,
                shop.map_or("a shop", String::as_str),
                person.map_or("Someone", String::as_str),
            );
            NoticeOut {
                at: n.at,
                text,
                link,
                new: n.at > seen,
            }
        })
        .collect();
    let next = next(notices.last().map(|n| (n.at, n.id)), notices.len());
    Ok(Json(json!({ "items": items, "next": next })))
}

/// Where the next page starts, if this one was full.
fn next(last: Option<(DateTime<Utc>, uuid::Uuid)>, len: usize) -> Option<String> {
    let full = usize::try_from(PAGE).is_ok_and(|p| len >= p);
    last.filter(|_| full)
        .map(|(at, id)| Cursor { at, id }.to_string())
}

/// `GET /inbox/unread`: for the number in the menu. 100 means "more than 99".
pub async fn unread(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<Value>, ApiError> {
    let feeds = state.feeds.as_ref().ok_or(OFF)?;
    let seen = inbox::seen_at(&state.pool, user.id).await?;
    let count = ask(feeds.unread(user.id, seen, MOST_UNREAD)).await?;
    Ok(Json(json!({ "count": count })))
}

#[derive(Deserialize)]
pub struct Seen {
    /// The newest notice that was on screen. One that came since stays new.
    up_to: DateTime<Utc>,
}

/// `POST /inbox/seen`
pub async fn seen(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(body): ApiJson<Seen>,
) -> Result<StatusCode, ApiError> {
    inbox::mark_seen(&state.pool, user.id, body.up_to).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
pub struct Happened {
    at: DateTime<Utc>,
    friend: String,
    shop_id: ShopId,
    shop: String,
}

/// `GET /feed?before=`: where friends who share have ordered, newest first.
/// A page can hold fewer than 20 even when there are more.
pub async fn feed(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(page): Query<Before>,
) -> Result<Json<Value>, ApiError> {
    let feeds = state.feeds.as_ref().ok_or(OFF)?;
    let friends = inbox::sharing_friends(&state.pool, user.id).await?;
    let who: Vec<UserId> = friends.keys().copied().collect();
    let found = ask(feeds.activity(&who, page.cursor()?, PAGE)).await?;
    let shops: Vec<ShopId> = found.iter().map(|a| a.shop).collect();
    let shops = inbox::shops(&state.pool, &shops).await?;
    let items: Vec<Happened> = found
        .iter()
        .filter_map(|a| {
            let (friend, since) = friends.get(&a.person)?;
            (a.at >= *since).then_some(Happened {
                at: a.at,
                friend: friend.clone(),
                shop_id: a.shop,
                shop: shops.get(&a.shop)?.clone(),
            })
        })
        .collect();
    let next = next(found.last().map(|a| (a.at, a.id)), found.len());
    Ok(Json(json!({ "items": items, "next": next })))
}
