//! Sign-in to the relay, as a native app signs in with OAuth (RFC 8252 with
//! PKCE): see the protocol crate's docs for the steps. GitHub proves who the
//! user is; the relay hands out its own short access tokens and one-use
//! refresh tokens, and keeps no GitHub token.

use std::net::SocketAddr;

use axum::Json;
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use relay_protocol::{CloseCode, ErrorBody, RefreshRequest, TokenRequest, TokenResponse};
use serde::Deserialize;

use crate::Shared;
use crate::crypto::{now, pkce_challenge, random_token, same};
use crate::limits::client_address;
use crate::storage::{AuthStart, Grant, Refreshed, User};
use crate::tokens::{self, Claims};

/// A sign-in halfway through GitHub lasts this long.
const START_TTL: u64 = 10 * 60;
/// A grant must be swapped this soon.
const GRANT_TTL: u64 = 2 * 60;

fn error(status: StatusCode, code: &str, message: &str) -> Response {
    (
        status,
        Json(ErrorBody {
            error: code.to_owned(),
            message: message.to_owned(),
        }),
    )
        .into_response()
}

fn page(status: StatusCode, text: &str) -> Response {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>openAE</title>\
         <body style=\"font:15px system-ui;margin:3em\"><p>{text}</p></body>"
    );
    (status, Html(body)).into_response()
}

fn internal(what: &str, error: &dyn std::fmt::Display) -> Response {
    tracing::error!(%error, "{what}");
    error_page_or_json()
}

fn error_page_or_json() -> Response {
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "server_error",
        "the relay couldn't finish that",
    )
}

fn is_b64url(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// `GET /v1/auth/start`'s query.
#[derive(Deserialize)]
pub struct Start {
    port: u16,
    challenge: String,
    state: String,
}

/// Sends the browser to GitHub (or, in dev mode, straight back to openAE).
pub async fn start(
    State(relay): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<Start>,
) -> Response {
    if !relay
        .auth_limit
        .allow(client_address(peer, &headers, relay.config.trust_proxy))
    {
        relay.metrics.limited();
        return page(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many sign-ins. Wait a minute and try again.",
        );
    }
    if query.port < 1024
        || query.challenge.len() != 43
        || !is_b64url(&query.challenge)
        || !(16..=128).contains(&query.state.len())
        || !is_b64url(&query.state)
    {
        return page(
            StatusCode::BAD_REQUEST,
            "That sign-in link isn't right. Start again from openAE.",
        );
    }
    if relay.config.dev {
        let (login, id) = relay.config.dev_user.clone();
        return grant_and_return(
            &relay,
            User { id, login },
            query.challenge,
            query.port,
            &query.state,
        )
        .await;
    }
    let Ok(state) = random_token(24) else {
        return error_page_or_json();
    };
    let start = AuthStart {
        challenge: query.challenge,
        port: query.port,
        client_state: query.state,
    };
    if let Err(error) = relay
        .storage
        .put_auth_start(state.clone(), start, START_TTL)
        .await
    {
        return internal("couldn't keep the sign-in", &error);
    }
    match relay.github.authorize_url(&state, &callback_url(&relay)) {
        Ok(url) => Redirect::to(&url).into_response(),
        Err(error) => internal("couldn't build GitHub's sign-in link", &error),
    }
}

fn callback_url(relay: &Shared) -> String {
    format!("{}/v1/auth/callback", relay.config.public_url)
}

/// `GET /v1/auth/callback`'s query.
#[derive(Deserialize)]
pub struct Callback {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// GitHub sends the browser back here: learn who signed in, then send the
/// browser on to openAE with a one-time grant.
pub async fn callback(State(relay): State<Shared>, Query(query): Query<Callback>) -> Response {
    let Some(state) = query.state.filter(|state| state.len() <= 128) else {
        return page(
            StatusCode::BAD_REQUEST,
            "That sign-in link isn't right. Start again from openAE.",
        );
    };
    let start = match relay.storage.take_auth_start(state).await {
        Ok(Some(start)) => start,
        Ok(None) => {
            return page(
                StatusCode::BAD_REQUEST,
                "This sign-in has run out. Start again from openAE.",
            );
        }
        Err(error) => return internal("couldn't read the sign-in", &error),
    };
    let back = format!("http://127.0.0.1:{}/callback", start.port);
    if query.error.is_some() {
        let url = format!(
            "{back}?error=access_denied&state={}",
            crate::github::encode(&start.client_state)
        );
        return Redirect::to(&url).into_response();
    }
    let Some(code) = query.code.filter(|code| code.len() <= 256) else {
        return page(
            StatusCode::BAD_REQUEST,
            "GitHub didn't send a sign-in code. Start again from openAE.",
        );
    };
    let github = relay.github.clone();
    let redirect = callback_url(&relay);
    let user = tokio::task::spawn_blocking(move || github.sign_in(&code, &redirect)).await;
    match user {
        Ok(Ok(user)) => {
            grant_and_return(
                &relay,
                user,
                start.challenge,
                start.port,
                &start.client_state,
            )
            .await
        }
        Ok(Err(error)) => {
            relay.metrics.auth_failed();
            tracing::warn!(%error, "GitHub sign-in failed");
            page(
                StatusCode::BAD_GATEWAY,
                "GitHub didn't confirm the sign-in. Try again from openAE.",
            )
        }
        Err(error) => internal("sign-in task failed", &error),
    }
}

async fn grant_and_return(
    relay: &Shared,
    user: User,
    challenge: String,
    port: u16,
    client_state: &str,
) -> Response {
    let Ok(code) = random_token(32) else {
        return error_page_or_json();
    };
    let grant = Grant { user, challenge };
    if let Err(error) = relay.storage.put_grant(&code, grant, GRANT_TTL).await {
        return internal("couldn't keep the grant", &error);
    }
    let url = format!(
        "http://127.0.0.1:{port}/callback?code={code}&state={}",
        crate::github::encode(client_state)
    );
    Redirect::to(&url).into_response()
}

async fn issue(relay: &Shared, session: String, user: User, refresh: String) -> TokenResponse {
    let ttl = relay.config.access_ttl.as_secs();
    let access = tokens::issue(
        &relay.config.signing_keys,
        &Claims {
            sid: session,
            uid: user.id,
            login: user.login.clone(),
            exp: now() + ttl,
        },
    );
    TokenResponse {
        access_token: access,
        expires_in: ttl,
        refresh_token: refresh,
        login: user.login,
        user_id: user.id,
    }
}

async fn new_session(relay: &Shared, user: User) -> Response {
    let (Ok(session), Ok(refresh)) = (random_token(16), random_token(32)) else {
        return error_page_or_json();
    };
    if let Err(error) = relay
        .storage
        .create_session(
            session.clone(),
            user.clone(),
            &refresh,
            relay.config.session_ttl.as_secs(),
        )
        .await
    {
        return internal("couldn't start the session", &error);
    }
    relay.metrics.signed_in();
    tracing::info!(user = user.id, "session started");
    Json(issue(relay, session, user, refresh).await).into_response()
}

/// `POST /v1/auth/token`: a grant and its verifier for a session.
pub async fn token(
    State(relay): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<TokenRequest>,
) -> Response {
    if !relay
        .auth_limit
        .allow(client_address(peer, &headers, relay.config.trust_proxy))
    {
        relay.metrics.limited();
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "wait a minute",
        );
    }
    if request.grant.len() > 128 || request.verifier.len() > 128 || request.verifier.len() < 43 {
        return error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "bad grant or verifier",
        );
    }
    let grant = match relay.storage.take_grant(&request.grant).await {
        Ok(Some(grant)) => grant,
        Ok(None) => {
            relay.metrics.auth_failed();
            return error(
                StatusCode::BAD_REQUEST,
                "invalid_grant",
                "the grant is unknown or used",
            );
        }
        Err(error) => return internal("couldn't read the grant", &error),
    };
    if !same(
        pkce_challenge(&request.verifier).as_bytes(),
        grant.challenge.as_bytes(),
    ) {
        relay.metrics.auth_failed();
        return error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "the verifier doesn't match",
        );
    }
    new_session(&relay, grant.user).await
}

/// `POST /v1/auth/refresh`: a refresh token for a new pair.
pub async fn refresh(
    State(relay): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<RefreshRequest>,
) -> Response {
    if !relay
        .auth_limit
        .allow(client_address(peer, &headers, relay.config.trust_proxy))
    {
        relay.metrics.limited();
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "wait a minute",
        );
    }
    let Ok(new) = random_token(32) else {
        return error_page_or_json();
    };
    match relay
        .storage
        .refresh_session(
            &request.refresh_token,
            &new,
            relay.config.session_ttl.as_secs(),
        )
        .await
    {
        Ok(Refreshed::Session { id, user }) => {
            Json(issue(&relay, id, user, new).await).into_response()
        }
        Ok(Refreshed::Reused) => {
            relay.metrics.auth_failed();
            tracing::warn!("a used refresh token came back: session revoked");
            error(StatusCode::UNAUTHORIZED, "invalid_grant", "sign in again")
        }
        Ok(Refreshed::Unknown) => {
            relay.metrics.auth_failed();
            error(StatusCode::UNAUTHORIZED, "invalid_grant", "sign in again")
        }
        Err(error) => internal("couldn't refresh the session", &error),
    }
}

/// `POST /v1/auth/revoke`: ends the session and its connections.
pub async fn revoke(State(relay): State<Shared>, Json(request): Json<RefreshRequest>) -> Response {
    match relay
        .storage
        .revoke_by_refresh(&request.refresh_token)
        .await
    {
        Ok(Some(session)) => {
            relay.hub.kick_session(&session, CloseCode::AuthRevoked);
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => internal("couldn't revoke the session", &error),
    }
}

/// `POST /v1/auth/dev`: dev mode only, a session for the dev account with
/// no browser, for local testing.
pub async fn dev(State(relay): State<Shared>) -> Response {
    if !relay.config.dev {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (login, id) = relay.config.dev_user.clone();
    new_session(&relay, User { id, login }).await
}
