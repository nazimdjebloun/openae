//! `POST /webhooks/github`: check the signature over the raw body before
//! reading anything in it, then the headers, drop redeliveries, read the
//! payload for what changed, and route it.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use relay_protocol::{Event, RepoRef};

use crate::Shared;
use crate::crypto::{now, random_token};
use crate::normalize::{NormalizeError, normalize};
use crate::signature;

/// The largest webhook body taken. GitHub caps payloads at 25 MB; the
/// events the relay routes are far smaller, and a big `push` is still read
/// (its commits are skipped).
pub const MAX_BODY: usize = 5 * 1024 * 1024;

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// Takes one webhook.
pub async fn receive(State(relay): State<Shared>, headers: HeaderMap, body: Bytes) -> StatusCode {
    let json =
        header(&headers, "content-type").is_some_and(|kind| kind.starts_with("application/json"));
    if !json {
        relay.metrics.rejected();
        return StatusCode::UNSUPPORTED_MEDIA_TYPE;
    }
    let Some(signed) = header(&headers, "x-hub-signature-256") else {
        relay.metrics.bad_signature();
        return StatusCode::UNAUTHORIZED;
    };
    if !signature::verify(&relay.config.webhook_secrets, &body, signed) {
        relay.metrics.bad_signature();
        tracing::warn!("webhook with a bad signature");
        return StatusCode::UNAUTHORIZED;
    }
    let (Some(event), Some(delivery)) = (
        header(&headers, "x-github-event"),
        header(&headers, "x-github-delivery"),
    ) else {
        relay.metrics.rejected();
        return StatusCode::BAD_REQUEST;
    };
    let fine = |text: &str, most: usize| {
        !text.is_empty()
            && text.len() <= most
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    };
    if !fine(event, 64) || !fine(delivery, 64) {
        relay.metrics.rejected();
        return StatusCode::BAD_REQUEST;
    }
    relay.metrics.event(event);
    if event == "ping" {
        relay.metrics.accepted();
        return StatusCode::OK;
    }
    match relay.storage.first_delivery(delivery.to_owned()).await {
        Ok(true) => {}
        Ok(false) => {
            relay.metrics.duplicate();
            return StatusCode::OK;
        }
        Err(error) => {
            tracing::error!(%error, "couldn't record the delivery");
            // GitHub will redeliver if asked to; say so.
            return StatusCode::SERVICE_UNAVAILABLE;
        }
    }
    let normalized = match normalize(event, &body) {
        Ok(normalized) => normalized,
        Err(NormalizeError::Unhandled(_)) => {
            relay.metrics.accepted();
            return StatusCode::ACCEPTED;
        }
        Err(error) => {
            relay.metrics.rejected();
            tracing::warn!(%error, delivery, "webhook payload rejected");
            return StatusCode::BAD_REQUEST;
        }
    };
    relay.metrics.accepted();
    if !normalized.access.is_empty() {
        tokio::spawn(crate::access_changed(relay.clone(), normalized.access));
    }
    let Some(repo) = normalized.repo else {
        return StatusCode::ACCEPTED;
    };
    if normalized.resources.is_empty() {
        return StatusCode::ACCEPTED;
    }
    let Ok(message_id) = random_token(12) else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };
    let event = Event {
        message_id,
        event_id: delivery.to_owned(),
        event_type: event.to_owned(),
        action: normalized.action,
        repo: RepoRef {
            host: relay.config.github_host.clone(),
            id: repo,
        },
        resources: normalized.resources,
        occurred_at: now(),
    };
    let sent = relay.hub.route(&event);
    relay.metrics.routed(sent);
    tracing::debug!(
        delivery,
        event = event.event_type,
        repo,
        sent,
        "webhook routed"
    );
    StatusCode::ACCEPTED
}
