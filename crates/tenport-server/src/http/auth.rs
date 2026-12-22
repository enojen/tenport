use std::time::Instant;

use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;

use super::AppState;
use super::error::HttpError;
use crate::accounts::{self, Token, User, UserId};
use crate::runs::RunCaller;

const BEARER: &str = "Bearer ";

pub struct CurrentUser(pub User);

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, HttpError> {
        let token = bearer(parts).ok_or(HttpError::Unauthorized)?;
        let user = accounts::authenticate(&state.db, &token)
            .await
            .map_err(HttpError::internal)?
            .ok_or(HttpError::Unauthorized)?;
        state.limiter.take_request(&user.id, Instant::now())?;
        Ok(Self(user))
    }
}

pub enum Caller {
    User(User),
    Run(RunCaller),
}

impl Caller {
    pub fn user_id(&self) -> &UserId {
        match self {
            Self::User(user) => &user.id,
            Self::Run(caller) => &caller.user,
        }
    }
}

impl FromRequestParts<AppState> for Caller {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, HttpError> {
        let token = bearer(parts).ok_or(HttpError::Unauthorized)?;
        if !token.is_for_run() {
            let CurrentUser(user) = CurrentUser::from_request_parts(parts, state).await?;
            return Ok(Self::User(user));
        }
        let caller = state
            .runs
            .authenticate_run(&state.db, &token)
            .await
            .map_err(HttpError::internal)?
            .ok_or(HttpError::Unauthorized)?;
        state.limiter.take_request(&caller.user, Instant::now())?;
        Ok(Self::Run(caller))
    }
}

pub struct Injector;

impl FromRequestParts<AppState> for Injector {
    type Rejection = HttpError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, HttpError> {
        let token = bearer_text(parts).ok_or(HttpError::Unauthorized)?;
        if state.injector_token.matches(token) {
            Ok(Self)
        } else {
            Err(HttpError::Unauthorized)
        }
    }
}

fn bearer(parts: &Parts) -> Option<Token> {
    Token::parse(bearer_text(parts)?).ok()
}

fn bearer_text(parts: &Parts) -> Option<&str> {
    let header = parts.headers.get(AUTHORIZATION)?.to_str().ok()?;
    header.strip_prefix(BEARER)
}
