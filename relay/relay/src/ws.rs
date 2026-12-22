//! `GET /v1/ws`: one openAE's connection. The access token comes in the
//! `Authorization` header (never the URL); the session must be live. Then
//! Hello and Welcome, Watch requests checked repo by repo, events from the
//! hub, pings, and an end with a [`CloseCode`].

use std::collections::HashSet;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use relay_protocol::{
    ClientMessage, CloseCode, Denied, MAX_MESSAGE_BYTES, PROTOCOL_VERSION, ProtocolError, RepoRef,
    ServerMessage,
};
use tokio::task::JoinSet;

use crate::Shared;
use crate::crypto::{now, random_u64};
use crate::hub::ConnHandle;
use crate::limits::client_address;
use crate::storage::User;
use crate::tokens::{self, Claims};

/// The client must say Hello this soon.
const HELLO_WITHIN: Duration = Duration::from_secs(10);

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
}

/// Checks the token and session, then upgrades.
pub async fn upgrade(
    State(relay): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !relay
        .connect_limit
        .allow(client_address(peer, &headers, relay.config.trust_proxy))
    {
        relay.metrics.limited();
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    let Some(claims) =
        bearer(&headers).and_then(|token| tokens::verify(&relay.config.signing_keys, token))
    else {
        relay.metrics.auth_failed();
        return StatusCode::UNAUTHORIZED.into_response();
    };
    match relay.storage.session_live(claims.sid.clone()).await {
        Ok(true) => {}
        Ok(false) => {
            relay.metrics.auth_failed();
            return StatusCode::UNAUTHORIZED.into_response();
        }
        Err(error) => {
            tracing::error!(%error, "couldn't check the session");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    }
    let user = User {
        id: claims.uid,
        login: claims.login.clone(),
    };
    let handle = match relay.hub.join(user, claims.sid.clone()) {
        Ok(handle) => handle,
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    relay.metrics.connected();
    upgrade
        .max_message_size(MAX_MESSAGE_BYTES)
        .max_frame_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            let id = handle.id;
            let ended = Session {
                relay,
                socket,
                handle,
                claims,
            }
            .run()
            .await;
            tracing::debug!(connection = %id, ?ended, "connection ended");
        })
}

struct Session {
    relay: Shared,
    socket: WebSocket,
    handle: ConnHandle,
    claims: Claims,
}

/// What woke the connection's loop.
enum Step {
    Wake,
    Routed(Option<ServerMessage>),
    Incoming(Option<Result<Message, axum::Error>>),
    Tick,
}

/// Why a connection ended.
#[derive(Debug)]
enum Ended {
    Said,
    Gone,
}

impl Session {
    async fn send(&mut self, message: &ServerMessage) -> Result<(), Ended> {
        self.socket
            .send(Message::Text(message.to_json().into()))
            .await
            .map_err(|_| Ended::Gone)
    }

    async fn bye(&mut self, code: CloseCode, words: &str) -> Ended {
        let message = ServerMessage::Bye {
            code,
            message: words.to_owned(),
        };
        // Best effort: the peer may be gone already.
        self.send(&message).await.ok();
        self.socket.send(Message::Close(None)).await.ok();
        tracing::debug!(connection = %self.handle.id, ?code, "relay ended the connection");
        Ended::Said
    }

    fn user(&self) -> User {
        User {
            id: self.claims.uid,
            login: self.claims.login.clone(),
        }
    }

    async fn run(mut self) -> Ended {
        match self.hello().await {
            Ok(()) => {}
            Err(ended) => return ended,
        }
        let heartbeat = self.relay.config.heartbeat;
        let mut ping = tokio::time::interval(heartbeat);
        ping.tick().await;
        // The ping not yet answered, and when it went.
        let mut waiting: Option<(u64, Instant)> = None;
        loop {
            let step = tokio::select! {
                () = self.handle.wake.notified() => Step::Wake,
                routed = self.handle.receiver.recv() => Step::Routed(routed),
                incoming = self.socket.recv() => Step::Incoming(incoming),
                _ = ping.tick() => Step::Tick,
            };
            match step {
                Step::Wake => {
                    if let Some(code) = self.relay.hub.kicked(self.handle.id) {
                        return self.bye(code, "the relay ended this connection").await;
                    }
                    let repos = self.relay.hub.take_lagged(self.handle.id);
                    if !repos.is_empty()
                        && let Err(ended) = self.send(&ServerMessage::Resync { repos }).await
                    {
                        return ended;
                    }
                }
                Step::Routed(None) => return Ended::Gone,
                Step::Routed(Some(message)) => {
                    if let Err(ended) = self.send(&message).await {
                        return ended;
                    }
                }
                Step::Incoming(incoming) => {
                    let text = match incoming {
                        Some(Ok(Message::Text(text))) => text,
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                        Some(Ok(Message::Binary(_))) => {
                            return self
                                .bye(CloseCode::ProtocolError, "text messages only")
                                .await;
                        }
                        Some(Ok(Message::Close(_)) | Err(_)) | None => return Ended::Gone,
                    };
                    match ClientMessage::parse(text.as_str()) {
                        Ok(ClientMessage::Watch { repos }) => {
                            if let Err(ended) = self.watch(repos).await {
                                return ended;
                            }
                        }
                        Ok(ClientMessage::Reauth { access_token }) => {
                            if let Err(ended) = self.reauth(&access_token).await {
                                return ended;
                            }
                        }
                        Ok(ClientMessage::Pong { nonce }) => {
                            if waiting.is_some_and(|(sent, _)| sent == nonce) {
                                waiting = None;
                            }
                        }
                        Ok(ClientMessage::Hello { .. }) => {
                            return self.bye(CloseCode::ProtocolError, "hello twice").await;
                        }
                        Err(ProtocolError::TooLarge) => {
                            return self
                                .bye(CloseCode::MessageTooLarge, "message too large")
                                .await;
                        }
                        Err(error) => {
                            let words = error.to_string();
                            return self.bye(CloseCode::ProtocolError, &words).await;
                        }
                    }
                }
                Step::Tick => {
                    if waiting.is_some_and(|(_, sent)| sent.elapsed() > heartbeat * 2) {
                        return self
                            .bye(CloseCode::HeartbeatTimeout, "no answer to pings")
                            .await;
                    }
                    if self.claims.exp <= now() {
                        return self
                            .bye(CloseCode::AuthExpired, "the access token ran out")
                            .await;
                    }
                    if waiting.is_none() {
                        let nonce = random_u64();
                        waiting = Some((nonce, Instant::now()));
                        if let Err(ended) = self.send(&ServerMessage::Ping { nonce }).await {
                            return ended;
                        }
                    }
                }
            }
        }
    }

    async fn hello(&mut self) -> Result<(), Ended> {
        let first = tokio::time::timeout(HELLO_WITHIN, self.socket.recv()).await;
        let text = match first {
            Ok(Some(Ok(Message::Text(text)))) => text,
            Ok(Some(Ok(_))) => {
                return Err(self.bye(CloseCode::ProtocolError, "say hello first").await);
            }
            Err(_) => return Err(self.bye(CloseCode::ProtocolError, "no hello").await),
            Ok(None | Some(Err(_))) => return Err(Ended::Gone),
        };
        match ClientMessage::parse(text.as_str()) {
            Ok(ClientMessage::Hello {
                protocol_version, ..
            }) if protocol_version == PROTOCOL_VERSION => {}
            Ok(ClientMessage::Hello { .. }) => {
                return Err(self
                    .bye(
                        CloseCode::UnsupportedVersion,
                        "this relay speaks protocol version 1",
                    )
                    .await);
            }
            _ => return Err(self.bye(CloseCode::ProtocolError, "say hello first").await),
        }
        let welcome = ServerMessage::Welcome {
            protocol_version: PROTOCOL_VERSION,
            connection: self.handle.id.to_string(),
            heartbeat_secs: self.relay.config.heartbeat.as_secs(),
        };
        self.send(&welcome).await
    }

    /// Checks each repo, then watches the ones allowed.
    async fn watch(&mut self, repos: Vec<RepoRef>) -> Result<(), Ended> {
        let unique: Vec<RepoRef> = {
            let mut seen = HashSet::new();
            repos
                .into_iter()
                .filter(|repo| seen.insert(repo.clone()))
                .collect()
        };
        let mut checks = JoinSet::new();
        for repo in unique {
            let (access, user) = (self.relay.access.clone(), self.user());
            checks.spawn(async move {
                let answer = access.check(&user, &repo).await;
                (repo, answer)
            });
        }
        let (mut allowed, mut denied) = (Vec::new(), Vec::new());
        while let Some(done) = checks.join_next().await {
            let Ok((repo, answer)) = done else {
                continue;
            };
            match answer {
                Ok(()) => allowed.push(repo),
                Err(reason) => {
                    self.relay.metrics.denied_watch();
                    denied.push(Denied { repo, reason });
                }
            }
        }
        self.relay
            .hub
            .watch(self.handle.id, allowed.iter().map(|repo| repo.id).collect());
        self.send(&ServerMessage::Watching { allowed, denied })
            .await
    }

    /// Swaps in a fresh access token for the same session.
    async fn reauth(&mut self, token: &str) -> Result<(), Ended> {
        let Some(claims) = tokens::verify(&self.relay.config.signing_keys, token) else {
            return Err(self
                .bye(CloseCode::AuthExpired, "that access token doesn't work")
                .await);
        };
        if claims.sid != self.claims.sid || claims.uid != self.claims.uid {
            return Err(self
                .bye(CloseCode::ProtocolError, "another session's token")
                .await);
        }
        match self.relay.storage.session_live(claims.sid.clone()).await {
            Ok(true) => {
                self.claims = claims;
                Ok(())
            }
            Ok(false) => Err(self
                .bye(CloseCode::AuthRevoked, "the session was revoked")
                .await),
            // Keep the old token's time; the next check may work.
            Err(_) => Ok(()),
        }
    }
}
