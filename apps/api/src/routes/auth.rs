use adapters::pg::users;
use auth::password;
use axum::{
    Json,
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use domain::{DomainError, Email, Password, UserId};
use serde::{Deserialize, Serialize};

use crate::{
    error::ApiError,
    extract::{ApiJson, CurrentUser, SESSION_COOKIE},
    state::AppState,
};

const SESSION_TTL_SECS: u64 = 604_800;

#[derive(Deserialize)]
pub struct Credentials {
    email: String,
    password: String,
}

#[derive(Serialize)]
pub struct Me {
    id: UserId,
    email: String,
}

fn session_cookie(token: &str, max_age: u64, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{SESSION_COOKIE}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}{secure}")
}

fn with_session(status: StatusCode, token: &str, state: &AppState, me: Me) -> Response {
    let cookie = session_cookie(token, SESSION_TTL_SECS, state.cookie_secure);
    (status, [(header::SET_COOKIE, cookie)], Json(me)).into_response()
}

/// Argon2 is deliberately slow; run it off the async worker threads.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| {
        tracing::error!(error = %e, "blocking task failed");
        ApiError::Internal
    })
}

pub async fn signup(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<Credentials>,
) -> Result<Response, ApiError> {
    let email = Email::parse(&body.email).map_err(|_| ApiError::Unprocessable("invalid_email"))?;
    let pw = Password::parse(&body.password).map_err(|e| match e {
        DomainError::PasswordTooLong => ApiError::Unprocessable("password_too_long"),
        _ => ApiError::Unprocessable("password_too_short"),
    })?;
    let hash = blocking(move || password::hash(&pw)).await??;
    let id = users::create(&state.pool, &email, &hash).await?;
    let token = state.sessions.create(id).await?;
    let me = Me {
        id,
        email: email.as_str().to_owned(),
    };
    Ok(with_session(
        StatusCode::CREATED,
        token.as_str(),
        &state,
        me,
    ))
}

pub async fn login(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<Credentials>,
) -> Result<Response, ApiError> {
    let Ok(email) = Email::parse(&body.email) else {
        return Err(ApiError::InvalidCredentials);
    };
    if state.limiter.is_blocked(email.as_str()).await? {
        return Err(ApiError::TooManyRequests);
    }
    // A password outside the allowed length can't match any account; treat it as wrong.
    let pw = Password::parse(&body.password).ok();
    let user = users::find_by_email(&state.pool, &email).await?;
    let ok = match (user.as_ref(), pw) {
        (Some(u), Some(pw)) => {
            let phc = u.password_hash.clone();
            blocking(move || password::verify(&pw, &phc)).await?
        }
        (None, Some(pw)) => {
            blocking(move || password::verify_dummy(&pw)).await?;
            false
        }
        (_, None) => false,
    };
    match (ok, user) {
        (true, Some(u)) => {
            state.limiter.clear(email.as_str()).await?;
            let token = state.sessions.create(u.id).await?;
            Ok(with_session(
                StatusCode::OK,
                token.as_str(),
                &state,
                Me {
                    id: u.id,
                    email: u.email,
                },
            ))
        }
        _ => {
            state.limiter.record_failure(email.as_str()).await?;
            Err(ApiError::InvalidCredentials)
        }
    }
}

pub async fn logout(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Response, ApiError> {
    state.sessions.revoke(&user.token).await?;
    let cookie = session_cookie("", 0, state.cookie_secure);
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

pub async fn me(user: CurrentUser) -> Json<Me> {
    Json(Me {
        id: user.id,
        email: user.email,
    })
}
