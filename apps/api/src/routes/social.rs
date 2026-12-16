//! Friends, finding them, and where they order from (design §7.7).
//!
//! Neo4j only suggests. Before anyone's name or order is shown, Postgres is
//! asked whether they are still a friend and still sharing.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use adapters::{
    pg::{
        RepoError,
        social::{self, Asking, Friend},
        users,
    },
    social::Popular,
};
use axum::{Json, extract::State, http::StatusCode};
use chrono::{DateTime, Utc};
use domain::{Email, Phone, ShopId, UserId};
use serde::{Deserialize, Serialize};

use crate::{
    error::ApiError,
    extract::{AccountPath, ApiJson, CurrentUser},
    state::AppState,
};

const MAX_HASHES: usize = 2_000;
const MATCHES_A_DAY: u32 = 3;
const REQUESTS_A_DAY: u32 = 20;
/// Picks look back this far.
const PICK_DAYS: i64 = 14;
/// With fewer picks from friends than this, friends of friends fill in.
const FEW: usize = 3;
/// How many strangers must have ordered before a shop counts as popular, so
/// nobody can work out who it was.
const ENOUGH_STRANGERS: usize = 3;
const PATIENCE: Duration = Duration::from_secs(2);

#[derive(Serialize)]
pub struct Page {
    name: Option<String>,
    /// Only the end of it.
    phone: Option<String>,
    discoverable: bool,
    share_orders: bool,
    /// The bot that verifies numbers; `None` when it isn't set up.
    telegram: Option<String>,
    friends: Vec<Friend>,
    asking: Vec<Asking>,
}

/// `GET /friends`: your friends, who is asking, and your own settings.
pub async fn page(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<Page>, ApiError> {
    let me = social::profile(&state.pool, user.id).await?;
    let phone = me.phone.and_then(|p| Phone::parse(&p).ok());
    Ok(Json(Page {
        name: me.display_name,
        phone: phone.map(|p| p.masked()),
        discoverable: me.discoverable,
        share_orders: me.share_orders,
        telegram: state.telegram.clone(),
        friends: social::friends(&state.pool, user.id).await?,
        asking: social::asking(&state.pool, user.id).await?,
    }))
}

#[derive(Deserialize)]
pub struct NameBody {
    name: String,
}

/// `PUT /me/name`: what friends see.
pub async fn set_name(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(body): ApiJson<NameBody>,
) -> Result<StatusCode, ApiError> {
    let name = body.name.trim();
    let plain = !name.chars().any(char::is_control);
    if name.is_empty() || name.chars().count() > 80 || !plain {
        return Err(ApiError::Unprocessable("invalid_name"));
    }
    social::set_name(&state.pool, user.id, name).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct OnOff {
    on: bool,
}

/// `PUT /me/sharing`: whether friends see which shops you order from.
pub async fn set_sharing(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(body): ApiJson<OnOff>,
) -> Result<StatusCode, ApiError> {
    social::set_sharing(&state.pool, user.id, body.on).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /me/discoverable`: whether people who have your number can find you.
pub async fn set_discoverable(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(body): ApiJson<OnOff>,
) -> Result<StatusCode, ApiError> {
    match social::set_discoverable(&state.pool, user.id, body.on).await {
        Err(RepoError::NotFound) => Err(ApiError::Conflict("no_phone")),
        other => Ok(other.map(|()| StatusCode::NO_CONTENT)?),
    }
}

#[derive(Deserialize)]
pub struct PhoneBody {
    code: String,
    discoverable: bool,
}

/// `POST /me/phone`: the code the Telegram bot gave proves the number.
pub async fn verify_phone(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(body): ApiJson<PhoneBody>,
) -> Result<StatusCode, ApiError> {
    // Not cleared by a right code, or someone with a phone of their own could
    // keep guessing at other people's.
    if !state
        .limiter
        .attempt(&format!("phone-code:{}", user.id.0))
        .await?
    {
        return Err(ApiError::Conflict("code_locked"));
    }
    let phone = state
        .phones
        .redeem(&body.code)
        .await?
        .ok_or(ApiError::Unprocessable("wrong_phone_code"))?;
    social::set_phone(&state.pool, user.id, &phone, body.discoverable).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /me/phone`
pub async fn remove_phone(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<StatusCode, ApiError> {
    social::remove_phone(&state.pool, user.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn needs_name(state: &AppState, user: UserId) -> Result<(), ApiError> {
    match social::profile(&state.pool, user).await?.display_name {
        Some(_) => Ok(()),
        None => Err(ApiError::Conflict("name_needed")),
    }
}

#[derive(Deserialize)]
pub struct Contacts {
    /// SHA-256 of each number, in hex. Never stored or logged.
    hashes: Vec<String>,
}

#[derive(Serialize)]
pub struct Match {
    id: UserId,
    name: String,
}

/// `POST /friends/match`: which of these contacts use Mandi and agreed to be
/// found. Only suggests; nobody becomes a friend without saying yes.
pub async fn find_contacts(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(body): ApiJson<Contacts>,
) -> Result<Json<Vec<Match>>, ApiError> {
    if body.hashes.len() > MAX_HASHES {
        return Err(ApiError::Unprocessable("too_many_contacts"));
    }
    if !state
        .phones
        .within_day(user.id, "match", MATCHES_A_DAY)
        .await?
    {
        return Err(ApiError::Limited("too_many_matches"));
    }
    let theirs: HashSet<String> = body.hashes.into_iter().collect();
    let mut found: Vec<Match> = social::findable(&state.pool, user.id)
        .await?
        .into_iter()
        .filter(|f| Phone::parse(&f.phone).is_ok_and(|p| theirs.contains(&p.hash())))
        .map(|f| Match {
            id: UserId(f.id),
            name: f.name,
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(found))
}

/// Who to ask: an email someone typed, or a person `find_contacts` returned.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Whom {
    Email(String),
    UserId(UserId),
}

/// `POST /friends/requests`. The answer is always the same, so it can't be
/// used to find out who has an account.
pub async fn ask(
    State(state): State<AppState>,
    user: CurrentUser,
    ApiJson(whom): ApiJson<Whom>,
) -> Result<StatusCode, ApiError> {
    needs_name(&state, user.id).await?;
    let whom = match whom {
        Whom::UserId(id) => Ok(id),
        Whom::Email(e) => {
            Err(Email::parse(&e).map_err(|_| ApiError::Unprocessable("invalid_email"))?)
        }
    };
    if !state
        .phones
        .within_day(user.id, "ask", REQUESTS_A_DAY)
        .await?
    {
        return Err(ApiError::Limited("too_many_requests"));
    }
    let id = match whom {
        Ok(id) => Some(id),
        Err(email) => users::find_by_email(&state.pool, &email)
            .await?
            .map(|u| u.id),
    };
    if let Some(id) = id {
        social::ask(&state.pool, user.id, id).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

fn changed(done: bool) -> Result<StatusCode, ApiError> {
    if done {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound)
    }
}

/// `POST /friends/requests/{uid}/accept`
pub async fn accept(
    State(state): State<AppState>,
    user: CurrentUser,
    AccountPath(from): AccountPath,
) -> Result<StatusCode, ApiError> {
    needs_name(&state, user.id).await?;
    changed(social::accept(&state.pool, user.id, from).await?)
}

/// `POST /friends/requests/{uid}/decline`. The sender isn't told.
pub async fn decline(
    State(state): State<AppState>,
    user: CurrentUser,
    AccountPath(from): AccountPath,
) -> Result<StatusCode, ApiError> {
    changed(social::decline(&state.pool, user.id, from).await?)
}

/// `DELETE /friends/{uid}`
pub async fn unfriend(
    State(state): State<AppState>,
    user: CurrentUser,
    AccountPath(other): AccountPath,
) -> Result<StatusCode, ApiError> {
    changed(social::unfriend(&state.pool, user.id, other).await?)
}

/// "Priya and 2 other friends ordered from Aahar Kitchen."
#[derive(Serialize)]
pub struct FriendsPick {
    shop_id: ShopId,
    shop: String,
    /// The friend who ordered most recently.
    friend: String,
    others: usize,
    last: DateTime<Utc>,
}

/// "Popular in your circle." Says nothing about who, how many or when.
#[derive(Serialize)]
pub struct CirclePick {
    shop_id: ShopId,
    shop: String,
}

#[derive(Serialize)]
pub struct Picks {
    friends: Vec<FriendsPick>,
    circle: Vec<CirclePick>,
}

const OFF: ApiError = ApiError::ServiceUnavailable("social_unavailable");

async fn graph<T>(what: impl Future<Output = anyhow::Result<T>>) -> Result<T, ApiError> {
    match tokio::time::timeout(PATIENCE, what).await {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "friends graph failed");
            Err(OFF)
        }
        Err(_) => {
            tracing::warn!("friends graph did not answer in time");
            Err(OFF)
        }
    }
}

/// Keeps only the people `allowed`, and drops shops left with fewer than
/// `least` of them.
fn only(found: Vec<Popular>, allowed: &HashSet<UserId>, least: usize) -> Vec<Popular> {
    found
        .into_iter()
        .filter_map(|mut p| {
            p.people.retain(|(who, _)| allowed.contains(who));
            (p.people.len() >= least).then_some(p)
        })
        .collect()
}

/// Everyone in `found` who is sharing their orders right now.
async fn sharing(state: &AppState, found: &[Popular]) -> Result<HashSet<UserId>, ApiError> {
    let all: HashSet<UserId> = found
        .iter()
        .flat_map(|p| p.people.iter().map(|(who, _)| *who))
        .collect();
    let all: Vec<UserId> = all.into_iter().collect();
    let on = social::still_sharing(&state.pool, &all).await?;
    Ok(on.into_iter().collect())
}

/// `GET /picks`: shops your friends ordered from in the last two weeks, and,
/// if that isn't many, ones popular with their friends.
pub async fn picks(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<Picks>, ApiError> {
    let engine = state.social.as_ref().ok_or(OFF)?;
    let since = Utc::now() - chrono::Duration::days(PICK_DAYS);
    let zone = social::last_zone(&state.pool, user.id).await?;
    let names: HashMap<UserId, String> = social::friends(&state.pool, user.id)
        .await?
        .into_iter()
        .map(|f| (UserId(f.id), f.name))
        .collect();

    let found = graph(engine.from_friends(user.id, since)).await?;
    let mut allowed = sharing(&state, &found).await?;
    allowed.retain(|who| names.contains_key(who));
    let found = only(found, &allowed, 1);
    let shops: Vec<ShopId> = found.iter().map(|p| p.shop).collect();
    let shop_names = social::shop_names(&state.pool, &shops, zone).await?;
    let mut friends: Vec<FriendsPick> = found
        .iter()
        .filter_map(|p| {
            let (who, last) = p.people.iter().max_by_key(|(_, at)| *at)?;
            Some(FriendsPick {
                shop_id: p.shop,
                shop: shop_names.get(&p.shop)?.clone(),
                friend: names.get(who)?.clone(),
                others: p.people.len() - 1,
                last: *last,
            })
        })
        .collect();
    friends.sort_by_key(|p| std::cmp::Reverse((p.others, p.last)));

    let mut circle = Vec::new();
    if friends.len() < FEW {
        let found = graph(engine.from_circle(user.id, since)).await?;
        let mut allowed = sharing(&state, &found).await?;
        allowed.retain(|who| !names.contains_key(who) && *who != user.id);
        let found = only(found, &allowed, ENOUGH_STRANGERS);
        let shown: HashSet<ShopId> = friends.iter().map(|p| p.shop_id).collect();
        let shops: Vec<ShopId> = found.iter().map(|p| p.shop).collect();
        let shop_names = social::shop_names(&state.pool, &shops, zone).await?;
        circle = shops
            .into_iter()
            .filter(|s| !shown.contains(s))
            .filter_map(|shop_id| {
                let shop = shop_names.get(&shop_id)?.clone();
                Some(CirclePick { shop_id, shop })
            })
            .collect();
        // Alphabetical: an order by popularity would hint at how many.
        circle.sort_by(|a, b| a.shop.cmp(&b.shop));
    }
    Ok(Json(Picks { friends, circle }))
}
