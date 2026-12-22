//! What openAE and its relay say to each other.
//!
//! The relay takes GitHub's webhooks and tells each connected openAE which part
//! of a repo it watches may have changed. A message is an invalidation, never
//! state: openAE reads the part again from GitHub with its own sign-in, so a
//! duplicate, late or lost message costs one read at most and never shows
//! wrong data. GitHub tokens never travel over this protocol.
//!
//! # The connection
//!
//! 1. openAE opens `wss://<relay>/v1/ws` with `Authorization: Bearer <access>`
//!    (a relay access token, see [`TokenResponse`]).
//! 2. openAE sends [`ClientMessage::Hello`] with [`PROTOCOL_VERSION`]; the relay
//!    answers [`ServerMessage::Welcome`], or [`ServerMessage::Bye`] with
//!    [`CloseCode::UnsupportedVersion`].
//! 3. openAE sends [`ClientMessage::Watch`] with every repo it shows, each time
//!    that set changes. The relay checks the account may read each one and
//!    answers [`ServerMessage::Watching`].
//! 4. The relay sends [`ServerMessage::Event`]s for watched repos,
//!    [`ServerMessage::Ping`]s openAE answers with [`ClientMessage::Pong`], and
//!    [`ServerMessage::Resync`] when it had to drop messages for a slow
//!    connection.
//! 5. Before the access token runs out openAE refreshes it and sends
//!    [`ClientMessage::Reauth`]; otherwise the relay ends the connection
//!    with [`CloseCode::AuthExpired`].
//!
//! Delivery is best effort: there are no acknowledgements. After any
//! reconnect openAE reads everything it shows again, so a missed message is
//! never missed for long.
//!
//! # Compatibility
//!
//! Every message is one JSON object, tagged by `type`. Unknown fields are
//! ignored, so a newer peer may add fields; a new message type or a changed
//! meaning needs a new [`PROTOCOL_VERSION`]. Unknown event resources are
//! skipped (see [`Resource::Unknown`]) so the relay can name new kinds without
//! breaking older clients.

use serde::{Deserialize, Serialize};

/// The protocol this crate speaks.
pub const PROTOCOL_VERSION: u16 = 1;

/// The largest message either side sends or accepts, in bytes.
pub const MAX_MESSAGE_BYTES: usize = 16 * 1024;

/// The most repos one connection may watch.
pub const MAX_WATCHED: usize = 64;

/// The most resources one event names; more means "everything" instead.
pub const MAX_RESOURCES: usize = 16;

/// How often the relay pings, in seconds, unless its Welcome says otherwise.
pub const DEFAULT_HEARTBEAT_SECS: u64 = 25;

/// A repo by host and the host's immutable id: names change, ids don't.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RepoRef {
    /// The host, such as `github.com`, lowercased.
    pub host: String,
    /// The host's id for the repo.
    pub id: u64,
}

impl RepoRef {
    /// Checks the host looks like a host name.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::Invalid`] for an empty, overlong or odd host, or a
    /// zero id.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        let host_ok = !self.host.is_empty()
            && self.host.len() <= 253
            && self.host.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b".-:".contains(&byte)
            });
        if !host_ok {
            return Err(ProtocolError::Invalid("host"));
        }
        if self.id == 0 {
            return Err(ProtocolError::Invalid("repository id"));
        }
        Ok(())
    }
}

/// A part of a repo that may have changed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Resource {
    /// The repo's metadata: description, default branch, visibility.
    Repository,
    /// Which pull requests there are, and their rows.
    PullRequests,
    /// One pull request: detail, files, reviews, comments.
    PullRequest {
        /// Its number.
        number: u64,
    },
    /// Which issues there are.
    Issues,
    /// One issue and its comments.
    Issue {
        /// Its number.
        number: u64,
    },
    /// The CI runs.
    Runs,
    /// One CI run and its jobs.
    Run {
        /// The run's id.
        id: u64,
    },
    /// The checks on one commit.
    Checks {
        /// The commit, as 40 (SHA-1) or 64 (SHA-256) lowercase hex digits.
        sha: String,
    },
    /// Anything in the repo.
    Everything,
    /// A kind this version doesn't know: skipped.
    #[serde(other)]
    Unknown,
}

impl Resource {
    /// Checks numbers and commit ids.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::Invalid`] for a zero number or id, or a commit id
    /// that isn't hex of the right length.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::PullRequest { number } | Self::Issue { number } if *number == 0 => {
                Err(ProtocolError::Invalid("number"))
            }
            Self::Run { id } if *id == 0 => Err(ProtocolError::Invalid("run id")),
            Self::Checks { sha } if !is_commit_id(sha) => Err(ProtocolError::Invalid("commit")),
            _ => Ok(()),
        }
    }
}

/// `text` is a full commit id: 40 or 64 lowercase hex digits.
pub fn is_commit_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64)
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Something changed in a watched repo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    /// Unique per message: a client drops one it has seen.
    pub message_id: String,
    /// GitHub's delivery id for the webhook behind it.
    pub event_id: String,
    /// GitHub's event name, such as `pull_request`.
    pub event_type: String,
    /// The event's action, such as `synchronize`, when it has one.
    #[serde(default)]
    pub action: Option<String>,
    /// The repo.
    pub repo: RepoRef,
    /// What to read again.
    pub resources: Vec<Resource>,
    /// When the relay took the webhook, in seconds since 1970.
    pub occurred_at: u64,
}

impl Event {
    /// Checks the repo and every resource.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::Invalid`] for an empty id, a bad repo, too many
    /// resources or a bad resource.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.message_id.is_empty() || self.message_id.len() > 128 {
            return Err(ProtocolError::Invalid("message id"));
        }
        if self.event_type.is_empty() || self.event_type.len() > 64 {
            return Err(ProtocolError::Invalid("event type"));
        }
        self.repo.validate()?;
        if self.resources.len() > MAX_RESOURCES {
            return Err(ProtocolError::Invalid("resources"));
        }
        self.resources.iter().try_for_each(Resource::validate)
    }
}

/// Why a repo can't be watched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    /// The account can't read it, or it doesn't exist.
    NoAccess,
    /// openAE's GitHub App isn't installed on it: no webhooks come from it.
    NotInstalled,
    /// The relay serves another host.
    WrongHost,
    /// The relay couldn't check just now; ask again later.
    Unavailable,
    /// A reason this version doesn't know.
    #[serde(other)]
    Other,
}

/// A repo that can't be watched, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Denied {
    /// The repo.
    pub repo: RepoRef,
    /// Why.
    pub reason: DenyReason,
}

/// Why the relay ends a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseCode {
    /// The client speaks a protocol version the relay doesn't.
    UnsupportedVersion,
    /// The access token ran out: refresh it and connect again.
    AuthExpired,
    /// The session was revoked: sign in to the relay again.
    AuthRevoked,
    /// The client broke the protocol.
    ProtocolError,
    /// A message was over [`MAX_MESSAGE_BYTES`].
    MessageTooLarge,
    /// The client didn't answer pings.
    HeartbeatTimeout,
    /// Too many connections for this account, or the relay is full.
    Overloaded,
    /// The relay is restarting: connect again.
    Shutdown,
    /// A code this version doesn't know: connect again later.
    #[serde(other)]
    Other,
}

impl CloseCode {
    /// Connecting again (after a pause) may work; otherwise the user has
    /// to act first: sign in again, or update openAE.
    pub fn may_retry(self) -> bool {
        !matches!(self, Self::UnsupportedVersion | Self::AuthRevoked)
    }
}

/// From the client to the relay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// The first message.
    Hello {
        /// The client's [`PROTOCOL_VERSION`].
        protocol_version: u16,
        /// The client's name and version, such as `openae/0.1.0`, for logs.
        client: String,
    },
    /// Watch exactly these repos from now on (an empty list watches none).
    Watch {
        /// At most [`MAX_WATCHED`].
        repos: Vec<RepoRef>,
    },
    /// A fresh access token for this connection.
    Reauth {
        /// The relay access token.
        access_token: String,
    },
    /// The answer to a [`ServerMessage::Ping`].
    Pong {
        /// The ping's nonce.
        nonce: u64,
    },
}

impl ClientMessage {
    /// Reads and checks one message.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::TooLarge`], [`ProtocolError::Malformed`] or
    /// [`ProtocolError::Invalid`].
    pub fn parse(text: &str) -> Result<Self, ProtocolError> {
        let message: Self = parse_json(text)?;
        message.validate()?;
        Ok(message)
    }

    /// Checks one message.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::Invalid`] for an out-of-range field.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::Hello { client, .. } if client.len() > 64 => {
                Err(ProtocolError::Invalid("client"))
            }
            Self::Watch { repos } if repos.len() > MAX_WATCHED => {
                Err(ProtocolError::Invalid("too many repos"))
            }
            Self::Watch { repos } => repos.iter().try_for_each(RepoRef::validate),
            Self::Reauth { access_token }
                if access_token.is_empty() || access_token.len() > 2048 =>
            {
                Err(ProtocolError::Invalid("access token"))
            }
            _ => Ok(()),
        }
    }

    /// The message as JSON.
    pub fn to_json(&self) -> String {
        to_json(self)
    }
}

/// From the relay to the client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    /// The answer to [`ClientMessage::Hello`].
    Welcome {
        /// The relay's [`PROTOCOL_VERSION`] for this connection.
        protocol_version: u16,
        /// The connection's id, for diagnostics.
        connection: String,
        /// The relay pings this often; a client that hears nothing for
        /// about three times as long should reconnect.
        heartbeat_secs: u64,
    },
    /// The answer to [`ClientMessage::Watch`].
    Watching {
        /// Watched now.
        allowed: Vec<RepoRef>,
        /// Not watched, with why.
        denied: Vec<Denied>,
    },
    /// Something changed.
    Event(Event),
    /// Messages for these repos were dropped: read everything in them.
    Resync {
        /// The repos.
        repos: Vec<RepoRef>,
    },
    /// The account lost access to a repo: it's no longer watched.
    Revoked {
        /// The repo.
        repo: RepoRef,
    },
    /// Answer with [`ClientMessage::Pong`].
    Ping {
        /// Echoed back.
        nonce: u64,
    },
    /// The relay is ending the connection.
    Bye {
        /// Why.
        code: CloseCode,
        /// For people, not for code.
        message: String,
    },
}

impl ServerMessage {
    /// Reads and checks one message.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::TooLarge`], [`ProtocolError::Malformed`] or
    /// [`ProtocolError::Invalid`].
    pub fn parse(text: &str) -> Result<Self, ProtocolError> {
        let message: Self = parse_json(text)?;
        message.validate()?;
        Ok(message)
    }

    /// Checks one message.
    ///
    /// # Errors
    ///
    /// [`ProtocolError::Invalid`] for an out-of-range field.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::Welcome { heartbeat_secs, .. } if !(5..=300).contains(heartbeat_secs) => {
                Err(ProtocolError::Invalid("heartbeat"))
            }
            Self::Watching { allowed, denied } => {
                allowed.iter().try_for_each(RepoRef::validate)?;
                denied.iter().try_for_each(|denied| denied.repo.validate())
            }
            Self::Event(event) => event.validate(),
            Self::Resync { repos } => repos.iter().try_for_each(RepoRef::validate),
            Self::Revoked { repo } => repo.validate(),
            _ => Ok(()),
        }
    }

    /// The message as JSON.
    pub fn to_json(&self) -> String {
        to_json(self)
    }
}

/// A message that can't be taken.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    /// Over [`MAX_MESSAGE_BYTES`].
    #[error("message over {MAX_MESSAGE_BYTES} bytes")]
    TooLarge,
    /// Not JSON of a known message.
    #[error("malformed message: {0}")]
    Malformed(String),
    /// A field out of range.
    #[error("invalid {0}")]
    Invalid(&'static str),
}

fn parse_json<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, ProtocolError> {
    if text.len() > MAX_MESSAGE_BYTES {
        return Err(ProtocolError::TooLarge);
    }
    serde_json::from_str(text).map_err(|error| ProtocolError::Malformed(error.to_string()))
}

fn to_json<T: Serialize>(value: &T) -> String {
    // Plain structs of strings and numbers always serialize.
    serde_json::to_string(value).unwrap_or_default()
}

// Sign-in -------------------------------------------------------------------
//
// openAE is a public client: it holds no relay secret. It signs in to the relay
// like a native app does with OAuth (RFC 8252, with PKCE):
//
// 1. openAE listens on `http://127.0.0.1:<port>/callback` and opens the browser
//    at `GET /v1/auth/start?port=<port>&challenge=<S256 of a verifier>&state=<random>`.
// 2. The relay sends the browser to GitHub to authorize openAE's GitHub App;
//    GitHub sends it back to the relay with a code. The relay swaps the code
//    for a user token, reads who the user is, then revokes that token at
//    once: it keeps no GitHub token.
// 3. The relay sends the browser to openAE's loopback address with a one-time
//    grant. openAE posts the grant and the verifier to `POST /v1/auth/token`
//    and gets a [`TokenResponse`].
// 4. The refresh token is kept in the OS keychain and swapped for a new pair
//    at `POST /v1/auth/refresh`; each refresh token works once.
//    `POST /v1/auth/revoke` ends the session.

/// `POST /v1/auth/token`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenRequest {
    /// The one-time grant the loopback redirect carried.
    pub grant: String,
    /// The PKCE verifier whose S256 challenge started the sign-in.
    pub verifier: String,
}

/// `POST /v1/auth/refresh` and `POST /v1/auth/revoke`.
#[derive(Clone, Serialize, Deserialize)]
pub struct RefreshRequest {
    /// The refresh token.
    pub refresh_token: String,
}

impl std::fmt::Debug for RefreshRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RefreshRequest").finish_non_exhaustive()
    }
}

/// A session's tokens.
#[derive(Clone, Serialize, Deserialize)]
pub struct TokenResponse {
    /// For `Authorization: Bearer` and [`ClientMessage::Reauth`].
    pub access_token: String,
    /// Seconds until the access token runs out.
    pub expires_in: u64,
    /// Swaps once for a new pair.
    pub refresh_token: String,
    /// The GitHub account the session belongs to.
    pub login: String,
    /// Its GitHub id.
    pub user_id: u64,
}

impl std::fmt::Debug for TokenResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenResponse")
            .field("expires_in", &self.expires_in)
            .field("login", &self.login)
            .field("user_id", &self.user_id)
            .finish_non_exhaustive()
    }
}

/// An HTTP error's body.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorBody {
    /// A stable code, such as `invalid_grant`.
    pub error: String,
    /// For people.
    #[serde(default)]
    pub message: String,
}
