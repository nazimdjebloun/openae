//! openAE's relay: GitHub webhooks in, compact invalidations out to the openAE
//! sessions allowed to see them.
//!
//! ```text
//! GitHub --webhook--> /webhooks/github   check signature, dedupe, normalize
//!                          |
//!                          v
//!                        hub             route by host + repo id to watchers
//!                          |
//! openAE <--WebSocket---- /v1/ws            authenticated, authorized per repo
//! ```
//!
//! The relay is an event pipe, not a GitHub proxy: openAE reads GitHub itself
//! with its own sign-in, and never sends that token here. See
//! [`Config::from_env`] for what it needs to run.

mod access;
mod auth;
mod config;
mod crypto;
mod github;
mod hub;
mod limits;
mod metrics;
mod normalize;
mod signature;
mod storage;
mod tokens;
mod webhooks;
mod ws;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use relay_protocol::CloseCode;

pub use config::{Config, ConfigError};

use crate::access::Access;
use crate::github::GitHub;
use crate::hub::Hub;
use crate::limits::Limiter;
use crate::metrics::Metrics;
use crate::normalize::AccessChange;
use crate::storage::Storage;

/// Why the relay couldn't start or stopped.
#[derive(Debug, thiserror::Error)]
pub enum RelayError {
    /// The database.
    #[error(transparent)]
    Storage(#[from] storage::StorageError),
    /// The GitHub App's key.
    #[error(transparent)]
    GitHub(#[from] github::GitHubError),
    /// The listener.
    #[error("listening: {0}")]
    Io(#[from] std::io::Error),
}

/// Everything a request may need.
pub(crate) struct Relay {
    config: Config,
    storage: Storage,
    github: Arc<GitHub>,
    access: Arc<Access>,
    hub: Arc<Hub>,
    metrics: Arc<Metrics>,
    /// Sign-in steps per address.
    auth_limit: Limiter,
    /// WebSocket connects per address.
    connect_limit: Limiter,
}

type Shared = Arc<Relay>;

/// Runs the relay until Ctrl+C or SIGTERM.
///
/// # Errors
///
/// [`RelayError`] when the database, the app key or the listener fails.
pub async fn serve(config: Config) -> Result<(), RelayError> {
    let storage = Storage::open(&config.database)?;
    let github = Arc::new(GitHub::new(&config)?);
    let metrics = Arc::new(Metrics::default());
    let relay: Shared = Arc::new(Relay {
        access: Arc::new(Access::new(
            github.clone(),
            config.github_host.clone(),
            config.dev,
        )),
        hub: Hub::new(
            config.github_host.clone(),
            config.max_connections,
            config.max_connections_per_user,
            config.queue_per_connection,
            metrics.clone(),
        ),
        storage,
        github,
        metrics,
        auth_limit: Limiter::new(30.0, 10.0),
        connect_limit: Limiter::new(60.0, 20.0),
        config,
    });
    if relay.config.dev {
        tracing::warn!("dev mode: no GitHub App, sign-in is automatic, every repo may be watched");
    }
    tokio::spawn(prune(relay.clone()));
    let app = router(relay.clone());
    let listener = tokio::net::TcpListener::bind(relay.config.bind).await?;
    tracing::info!(address = %relay.config.bind, "relay listening");
    let stopping = relay.clone();
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown_signal().await;
        let ended = stopping.hub.kick_all(CloseCode::Shutdown);
        tracing::info!(connections = ended, "relay stopping");
        // Let connections say goodbye.
        tokio::time::sleep(Duration::from_millis(500)).await;
    })
    .await?;
    Ok(())
}

fn router(relay: Shared) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(ready))
        .route("/metrics", get(metrics))
        .route(
            "/webhooks/github",
            post(webhooks::receive).layer(DefaultBodyLimit::max(webhooks::MAX_BODY)),
        )
        .route("/v1/auth/start", get(auth::start))
        .route("/v1/auth/callback", get(auth::callback))
        .route(
            "/v1/auth/token",
            post(auth::token).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/v1/auth/refresh",
            post(auth::refresh).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/v1/auth/revoke",
            post(auth::revoke).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/v1/auth/dev", post(auth::dev))
        .route("/v1/ws", get(ws::upgrade))
        .with_state(relay)
}

async fn ready(State(relay): State<Shared>) -> StatusCode {
    if relay.storage.ready().await {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

async fn metrics(State(relay): State<Shared>, headers: HeaderMap) -> axum::response::Response {
    let Some(expected) = &relay.config.metrics_token else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let given = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    if !crypto::same(given.as_bytes(), expected.expose()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    relay.metrics.render().into_response()
}

/// Drops old rows now and then.
async fn prune(relay: Shared) {
    let mut every = tokio::time::interval(Duration::from_secs(600));
    loop {
        every.tick().await;
        if let Err(error) = relay.storage.prune().await {
            tracing::warn!(%error, "pruning the database failed");
        }
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}

/// Access may have changed: forget kept answers and check every affected
/// watcher again, telling those who lost access.
pub(crate) async fn access_changed(relay: Shared, changes: Vec<AccessChange>) {
    let mut recheck_all = false;
    let mut repos = Vec::new();
    for change in changes {
        match change {
            AccessChange::Repo(repo) => {
                relay.access.forget_repo(repo);
                repos.push(repo);
            }
            AccessChange::Installation(installation) => {
                relay.access.forget_installation(installation);
                recheck_all = true;
            }
            AccessChange::User(user) => {
                relay.access.forget_user(user);
                // The account revoked openAE's app: its relay sessions end.
                match relay.storage.revoke_user(user).await {
                    Ok(ended) => tracing::info!(sessions = ended, "account revoked the app"),
                    Err(error) => tracing::warn!(%error, "couldn't revoke the account's sessions"),
                }
                relay.hub.kick_user(user, CloseCode::AuthRevoked);
            }
        }
    }
    let watches: Vec<(hub::ConnId, storage::User, u64)> = if recheck_all {
        relay
            .hub
            .all_watches()
            .into_iter()
            .flat_map(|(id, user, repos)| {
                repos.into_iter().map(move |repo| (id, user.clone(), repo))
            })
            .collect()
    } else {
        repos
            .iter()
            .flat_map(|repo| {
                relay
                    .hub
                    .watchers(*repo)
                    .into_iter()
                    .map(|(id, user)| (id, user, *repo))
            })
            .collect()
    };
    for (id, user, repo) in watches {
        let reference = relay_protocol::RepoRef {
            host: relay.config.github_host.clone(),
            id: repo,
        };
        match relay.access.check(&user, &reference).await {
            Ok(()) | Err(relay_protocol::DenyReason::Unavailable) => {}
            Err(_) => relay.hub.revoke(id, repo),
        }
    }
}
