//! The relay connection, on its own thread. It keeps the access token fresh,
//! reconnects with jittered backoff, answers pings, drops duplicates, turns
//! events into [`Invalidation`]s and hands them over in small batches (so a
//! burst of webhooks for one pull request costs one read). After every
//! (re)connect it asks the app to read everything shown, since events may
//! have been missed while it was away.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use aws_lc_rs::rand::{SecureRandom as _, SystemRandom};
use crossbeam_channel::{Receiver, Sender};
use forge::{Invalidation, RemoteEventSource, RepoKey, Sink, SourceStatus};
use host::log::LogErr as _;
use parking_lot::Mutex;
use relay_protocol::{
    ClientMessage, CloseCode, MAX_MESSAGE_BYTES, PROTOCOL_VERSION, RepoRef, Resource,
    ServerMessage, TokenResponse,
};
use rustls_platform_verifier::ConfigVerifierExt as _;
use tungstenite::client::IntoClientRequest as _;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

use crate::store::{self, Credentials};
use crate::{RelayError, auth};

/// How a [`RelaySource`] connects.
#[derive(Debug, Clone)]
pub struct RelayConfig {
    /// The relay's base URL, such as `https://relay.example.com`.
    pub relay: String,
    /// The sign-in to start from.
    pub credentials: Credentials,
    /// Keep rotated refresh tokens in the keychain. Off for a sign-in given
    /// for one run (such as from the environment while testing).
    pub persist: bool,
    /// The client's name and version for the relay's logs, such as
    /// `openae/0.1.0`.
    pub client: String,
}

struct Shared {
    status: Mutex<SourceStatus>,
    live: AtomicBool,
    stop: AtomicBool,
}

impl Shared {
    fn set(&self, status: SourceStatus) {
        self.live
            .store(status == SourceStatus::Live, Ordering::Relaxed);
        *self.status.lock() = status;
    }
}

enum Command {
    Watch(Vec<RepoKey>),
}

/// The relay as a push source. Dropping it ends the connection.
pub struct RelaySource {
    config: RelayConfig,
    shared: Arc<Shared>,
    commands: Sender<Command>,
    inbox: Option<Receiver<Command>>,
}

impl RelaySource {
    /// A source for `config`; it connects once started.
    pub fn new(config: RelayConfig) -> Self {
        let (commands, inbox) = crossbeam_channel::unbounded();
        Self {
            config,
            shared: Arc::new(Shared {
                status: Mutex::new(SourceStatus::Connecting),
                live: AtomicBool::new(false),
                stop: AtomicBool::new(false),
            }),
            commands,
            inbox: Some(inbox),
        }
    }
}

impl Drop for RelaySource {
    fn drop(&mut self) {
        // The thread sees it within a second and closes the socket.
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

impl RemoteEventSource for RelaySource {
    fn name(&self) -> &str {
        "relay"
    }

    fn start(&mut self, sink: Sink) {
        let Some(inbox) = self.inbox.take() else {
            return;
        };
        let worker = Worker {
            config: self.config.clone(),
            shared: self.shared.clone(),
            inbox,
            sink,
            watched: HashMap::new(),
            access: None,
            attempt: 0,
            seen: VecDeque::new(),
            seen_set: HashSet::new(),
            pending: HashSet::new(),
            pending_since: None,
        };
        let spawned = std::thread::Builder::new()
            .name("openae-relay".to_owned())
            .spawn(move || worker.run());
        if let Err(error) = spawned {
            self.shared.set(SourceStatus::Stopped {
                reason: error.to_string(),
            });
        }
    }

    fn is_live(&self) -> bool {
        self.shared.live.load(Ordering::Relaxed)
    }

    fn status(&self) -> SourceStatus {
        self.shared.status.lock().clone()
    }

    fn watch(&mut self, repos: Vec<RepoKey>) {
        // A gone thread means a stopped source: nothing to watch for.
        self.commands.send(Command::Watch(repos)).ok();
    }
}

/// How a connection ended.
enum End {
    /// The source was dropped.
    Stopped,
    /// Connect again after a pause.
    Retry,
    /// The access token was turned down: refresh it, then connect again.
    Reauthorize,
    /// Don't connect again: the user has to act.
    Fatal(SourceStatus),
}

/// How long a pending batch waits for more before it goes.
const BATCH: Duration = Duration::from_millis(300);
/// How long one socket read waits, so the loop can do its other jobs.
const TICK: Duration = Duration::from_millis(250);
/// Message ids remembered for dropping duplicates.
const SEEN: usize = 512;

struct Worker {
    config: RelayConfig,
    shared: Arc<Shared>,
    inbox: Receiver<Command>,
    sink: Sink,
    /// The repos to watch, by id.
    watched: HashMap<u64, RepoKey>,
    /// The access token and when to refresh it.
    access: Option<(String, Instant)>,
    attempt: u32,
    seen: VecDeque<String>,
    seen_set: HashSet<String>,
    pending: HashSet<Invalidation>,
    pending_since: Option<Instant>,
}

enum Stream {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Stream {
    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(stream) => stream,
            Self::Tls(stream) => stream.get_ref(),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.read(buffer),
            Self::Tls(stream) => stream.read(buffer),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.write(buffer),
            Self::Tls(stream) => stream.write(buffer),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Plain(stream) => stream.flush(),
            Self::Tls(stream) => stream.flush(),
        }
    }
}

fn would_block(error: &tungstenite::Error) -> bool {
    matches!(error, tungstenite::Error::Io(io)
        if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

fn jitter() -> f64 {
    let mut byte = [0u8; 1];
    SystemRandom::new().fill(&mut byte).ok();
    0.5 + f64::from(byte[0]) / 510.0
}

impl Worker {
    fn stopped(&self) -> bool {
        self.shared.stop.load(Ordering::Relaxed)
    }

    fn run(mut self) {
        loop {
            if self.stopped() {
                return;
            }
            if self.access_due() {
                match self.refresh() {
                    Ok(()) => {}
                    Err(RelayError::SignInNeeded) => {
                        self.give_up(SourceStatus::SignInNeeded);
                        return;
                    }
                    Err(_) => {
                        if !self.pause() {
                            return;
                        }
                        continue;
                    }
                }
            }
            match self.connect() {
                End::Stopped => return,
                End::Fatal(status) => {
                    self.give_up(status);
                    return;
                }
                End::Reauthorize => self.access = None,
                End::Retry => {
                    if !self.pause() {
                        return;
                    }
                }
            }
        }
    }

    fn give_up(&mut self, status: SourceStatus) {
        if status == SourceStatus::SignInNeeded && self.config.persist {
            // Useless now; a new sign-in replaces it.
            store::delete(&self.config.relay).ok();
        }
        self.shared.set(status);
    }

    fn access_due(&self) -> bool {
        self.access
            .as_ref()
            .is_none_or(|(_, refresh_at)| Instant::now() >= *refresh_at)
    }

    /// Swaps the refresh token for a new pair, keeping the new refresh
    /// token.
    fn refresh(&mut self) -> Result<(), RelayError> {
        let tokens = auth::refresh(&self.config.relay, &self.config.credentials.refresh_token)?;
        self.took(tokens);
        Ok(())
    }

    fn took(&mut self, tokens: TokenResponse) {
        // Refresh a minute before it runs out (or halfway, for short ones).
        let lead = (tokens.expires_in / 2).min(60);
        let refresh_at =
            Instant::now() + Duration::from_secs(tokens.expires_in.saturating_sub(lead));
        self.access = Some((tokens.access_token, refresh_at));
        self.config.credentials = Credentials {
            refresh_token: tokens.refresh_token,
            login: tokens.login,
            user_id: tokens.user_id,
        };
        if self.config.persist {
            store::save(&self.config.relay, &self.config.credentials)
                .log_err("relay", "keep the sign-in");
        }
    }

    /// Waits before the next attempt, taking watch changes meanwhile.
    /// `false` when the source was dropped.
    fn pause(&mut self) -> bool {
        self.attempt = self.attempt.saturating_add(1);
        self.shared.set(SourceStatus::Retrying {
            attempt: self.attempt,
        });
        let base = 2f64
            .powi(i32::try_from(self.attempt.min(6)).unwrap_or(6))
            .min(60.0);
        let until = Instant::now() + Duration::from_secs_f64(base * jitter());
        while Instant::now() < until {
            if self.stopped() {
                return false;
            }
            self.take_commands();
            std::thread::sleep(Duration::from_millis(200));
        }
        true
    }

    /// Applies watch changes; `true` when the set changed.
    fn take_commands(&mut self) -> bool {
        let mut changed = false;
        while let Ok(Command::Watch(repos)) = self.inbox.try_recv() {
            self.watched = repos
                .into_iter()
                .filter_map(|repo| Some((repo.id?, repo)))
                .collect();
            changed = true;
        }
        changed
    }

    fn watch_message(&self) -> ClientMessage {
        let host = self.watched.values().next().map(|repo| repo.host.clone());
        ClientMessage::Watch {
            repos: self
                .watched
                .values()
                .filter(|repo| Some(&repo.host) == host.as_ref())
                .take(relay_protocol::MAX_WATCHED)
                .filter_map(|repo| {
                    Some(RepoRef {
                        host: repo.host.to_ascii_lowercase(),
                        id: repo.id?,
                    })
                })
                .collect(),
        }
    }

    fn open(&self) -> Result<WebSocket<Stream>, End> {
        let (secure, rest) = if let Some(rest) = self.config.relay.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = self.config.relay.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err(End::Fatal(SourceStatus::Stopped {
                reason: "the relay address must start with https://".to_owned(),
            }));
        };
        let authority = rest.split('/').next().unwrap_or_default();
        let host = authority
            .rsplit_once(':')
            .filter(|(_, port)| port.parse::<u16>().is_ok())
            .map_or(authority, |(host, _)| host)
            .to_owned();
        let address = if authority.contains(':') {
            authority.to_owned()
        } else {
            format!("{authority}:{}", if secure { 443 } else { 80 })
        };
        let resolved = address
            .to_socket_addrs()
            .ok()
            .and_then(|mut addresses| addresses.next())
            .ok_or(End::Retry)?;
        let tcp = TcpStream::connect_timeout(&resolved, Duration::from_secs(10))
            .map_err(|_| End::Retry)?;
        tcp.set_nodelay(true).ok();
        tcp.set_read_timeout(Some(Duration::from_secs(15))).ok();
        tcp.set_write_timeout(Some(Duration::from_secs(15))).ok();
        let stream = if secure {
            let config = rustls::ClientConfig::with_platform_verifier().map_err(|error| {
                End::Fatal(SourceStatus::Stopped {
                    reason: error.to_string(),
                })
            })?;
            let name = rustls::pki_types::ServerName::try_from(host.clone()).map_err(|_| {
                End::Fatal(SourceStatus::Stopped {
                    reason: "the relay's host name isn't valid".to_owned(),
                })
            })?;
            let connection =
                rustls::ClientConnection::new(Arc::new(config), name).map_err(|_| End::Retry)?;
            Stream::Tls(Box::new(rustls::StreamOwned::new(connection, tcp)))
        } else {
            Stream::Plain(tcp)
        };
        let scheme = if secure { "wss" } else { "ws" };
        let mut request = format!("{scheme}://{authority}/v1/ws")
            .into_client_request()
            .map_err(|_| End::Retry)?;
        let Some((token, _)) = &self.access else {
            return Err(End::Reauthorize);
        };
        let bearer = tungstenite::http::HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| End::Reauthorize)?;
        request.headers_mut().insert("Authorization", bearer);
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE_BYTES))
            .max_frame_size(Some(MAX_MESSAGE_BYTES));
        match tungstenite::client::client_with_config(request, stream, Some(config)) {
            Ok((socket, _)) => Ok(socket),
            Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response))) => {
                match response.status().as_u16() {
                    401 => Err(End::Reauthorize),
                    _ => Err(End::Retry),
                }
            }
            Err(_) => Err(End::Retry),
        }
    }

    fn send(socket: &mut WebSocket<Stream>, message: &ClientMessage) -> Result<(), End> {
        socket
            .send(Message::Text(message.to_json().into()))
            .map_err(|_| End::Retry)
    }

    /// Reads one message, `None` on a quiet tick.
    fn read(socket: &mut WebSocket<Stream>) -> Result<Option<ServerMessage>, End> {
        match socket.read() {
            Ok(Message::Text(text)) => ServerMessage::parse(text.as_str())
                .map(Some)
                .map_err(|_| End::Retry),
            Ok(Message::Close(_)) => Err(End::Retry),
            Ok(_) => Ok(None),
            Err(error) if would_block(&error) => Ok(None),
            Err(_) => Err(End::Retry),
        }
    }

    /// One connection, from handshake to its end.
    fn connect(&mut self) -> End {
        let mut socket = match self.open() {
            Ok(socket) => socket,
            Err(end) => return end,
        };
        let result = self.serve(&mut socket);
        // Say goodbye if the socket still works.
        socket.close(None).ok();
        socket.flush().ok();
        self.shared.live.store(false, Ordering::Relaxed);
        match result {
            Ok(()) => End::Stopped,
            Err(end) => end,
        }
    }

    fn serve(&mut self, socket: &mut WebSocket<Stream>) -> Result<(), End> {
        let hello = ClientMessage::Hello {
            protocol_version: PROTOCOL_VERSION,
            client: self.config.client.clone(),
        };
        Self::send(socket, &hello)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let heartbeat = loop {
            if Instant::now() > deadline {
                return Err(End::Retry);
            }
            match Self::read(socket)? {
                Some(ServerMessage::Welcome {
                    protocol_version,
                    heartbeat_secs,
                    ..
                }) if protocol_version == PROTOCOL_VERSION => {
                    break Duration::from_secs(heartbeat_secs);
                }
                Some(ServerMessage::Bye { code, .. }) => return Err(bye(code)),
                Some(_) => return Err(End::Retry),
                None => {}
            }
        };
        socket.get_ref().tcp().set_read_timeout(Some(TICK)).ok();
        self.take_commands();
        Self::send(socket, &self.watch_message())?;
        // Back after a gap: read everything shown.
        (self.sink)(Invalidation::Everything);
        self.attempt = 0;
        self.shared.set(SourceStatus::Live);
        log(&format!("live, watching {} repos", self.watched.len()));
        let mut heard = Instant::now();
        loop {
            if self.stopped() {
                return Ok(());
            }
            if self.take_commands() {
                log(&format!("watching {} repos", self.watched.len()));
                Self::send(socket, &self.watch_message())?;
            }
            if self.access_due() {
                match self.refresh() {
                    Ok(()) => {
                        if let Some((token, _)) = &self.access {
                            let reauth = ClientMessage::Reauth {
                                access_token: token.clone(),
                            };
                            Self::send(socket, &reauth)?;
                        }
                    }
                    Err(RelayError::SignInNeeded) => {
                        return Err(End::Fatal(SourceStatus::SignInNeeded));
                    }
                    // Try again shortly; the relay ends the connection if
                    // the old token runs out first.
                    Err(_) => {
                        if let Some((_, refresh_at)) = &mut self.access {
                            *refresh_at = Instant::now() + Duration::from_secs(15);
                        }
                    }
                }
            }
            if let Some(message) = Self::read(socket)? {
                heard = Instant::now();
                self.take(socket, message)?;
            } else if heard.elapsed() > heartbeat * 3 {
                // Nothing at all, not even pings: the link is dead.
                return Err(End::Retry);
            }
            self.flush_pending(false);
        }
    }

    fn take(&mut self, socket: &mut WebSocket<Stream>, message: ServerMessage) -> Result<(), End> {
        match message {
            ServerMessage::Ping { nonce } => Self::send(socket, &ClientMessage::Pong { nonce }),
            ServerMessage::Event(event) => {
                if !self.first_sight(&event.message_id) {
                    return Ok(());
                }
                let Some(repo) = self.watched.get(&event.repo.id).cloned() else {
                    return Ok(());
                };
                let before = self.pending.len();
                for resource in &event.resources {
                    self.queue(invalidations(&repo, resource));
                }
                log(&format!(
                    "{} {} on {}: {} to read again",
                    event.event_type,
                    event.action.as_deref().unwrap_or(""),
                    repo.full_name,
                    self.pending.len() - before
                ));
                Ok(())
            }
            ServerMessage::Resync { repos } => {
                for reference in repos {
                    if let Some(repo) = self.watched.get(&reference.id).cloned() {
                        self.queue(invalidations(&repo, &Resource::Everything));
                    }
                }
                Ok(())
            }
            ServerMessage::Revoked { repo } => {
                self.watched.remove(&repo.id);
                Ok(())
            }
            ServerMessage::Bye { code, .. } => Err(bye(code)),
            ServerMessage::Welcome { .. } | ServerMessage::Watching { .. } => Ok(()),
        }
    }

    fn first_sight(&mut self, id: &str) -> bool {
        if !self.seen_set.insert(id.to_owned()) {
            return false;
        }
        self.seen.push_back(id.to_owned());
        if self.seen.len() > SEEN
            && let Some(old) = self.seen.pop_front()
        {
            self.seen_set.remove(&old);
        }
        true
    }

    fn queue(&mut self, invalidations: Vec<Invalidation>) {
        if invalidations.is_empty() {
            return;
        }
        self.pending.extend(invalidations);
        self.pending_since.get_or_insert_with(Instant::now);
    }

    fn flush_pending(&mut self, now: bool) {
        let due = self
            .pending_since
            .is_some_and(|since| now || since.elapsed() >= BATCH);
        if !due {
            return;
        }
        self.pending_since = None;
        for invalidation in std::mem::take(&mut self.pending) {
            (self.sink)(invalidation);
        }
    }
}

/// A line on stderr when `OPENAE_RELAY_LOG` is set, for trying a local relay.
fn log(line: &str) {
    if std::env::var_os("OPENAE_RELAY_LOG").is_some() {
        eprintln!("relay: {line}");
    }
}

fn bye(code: CloseCode) -> End {
    match code {
        CloseCode::AuthExpired => End::Reauthorize,
        CloseCode::AuthRevoked => End::Fatal(SourceStatus::SignInNeeded),
        CloseCode::UnsupportedVersion => End::Fatal(SourceStatus::Stopped {
            reason: "this openAE is too old for the relay; update openAE".to_owned(),
        }),
        _ => End::Retry,
    }
}

/// What `resource` in `repo` means for the app.
fn invalidations(repo: &RepoKey, resource: &Resource) -> Vec<Invalidation> {
    let key = repo.clone();
    match resource {
        Resource::Repository => vec![Invalidation::Repository(key)],
        Resource::PullRequests => vec![Invalidation::PullRequests(key)],
        Resource::PullRequest { number } => vec![Invalidation::PullRequest(key, *number)],
        Resource::Issues => vec![Invalidation::Issues(key)],
        Resource::Issue { number } => vec![Invalidation::Issue(key, *number)],
        Resource::Runs | Resource::Run { .. } => vec![Invalidation::Runs(key)],
        Resource::Checks { sha } => vec![Invalidation::Checks(key, sha.clone())],
        Resource::Everything => vec![
            Invalidation::Repository(key.clone()),
            Invalidation::PullRequests(key.clone()),
            Invalidation::Issues(key.clone()),
            Invalidation::Runs(key),
        ],
        Resource::Unknown => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use forge::{Invalidation, RepoKey, SourceStatus};
    use parking_lot::Mutex;
    use relay_protocol::TokenResponse;

    use super::*;

    fn key(host: &str, name: &str, id: Option<u64>) -> RepoKey {
        RepoKey {
            host: host.to_owned(),
            full_name: name.to_owned(),
            id,
        }
    }

    fn repo() -> RepoKey {
        key("github.com", "octo/app", Some(10))
    }

    fn config() -> RelayConfig {
        RelayConfig {
            relay: "http://127.0.0.1:1".to_owned(),
            credentials: Credentials {
                refresh_token: "refresh-1".to_owned(),
                login: "octocat".to_owned(),
                user_id: 1,
            },
            persist: false,
            client: "openae/test".to_owned(),
        }
    }

    fn worker() -> Worker {
        let (commands, inbox) = crossbeam_channel::unbounded();
        drop(commands);
        Worker {
            config: config(),
            shared: Arc::new(Shared {
                status: Mutex::new(SourceStatus::Connecting),
                live: AtomicBool::new(false),
                stop: AtomicBool::new(false),
            }),
            inbox,
            sink: Box::new(|_| {}),
            watched: HashMap::new(),
            access: None,
            attempt: 0,
            seen: VecDeque::new(),
            seen_set: HashSet::new(),
            pending: HashSet::new(),
            pending_since: None,
        }
    }

    #[test]
    fn every_resource_maps_to_what_the_app_reads_again() {
        let r = repo();
        assert_eq!(
            invalidations(&r, &Resource::Repository),
            [Invalidation::Repository(r.clone())]
        );
        assert_eq!(
            invalidations(&r, &Resource::PullRequests),
            [Invalidation::PullRequests(r.clone())]
        );
        assert_eq!(
            invalidations(&r, &Resource::PullRequest { number: 5 }),
            [Invalidation::PullRequest(r.clone(), 5)]
        );
        assert_eq!(
            invalidations(&r, &Resource::Issues),
            [Invalidation::Issues(r.clone())]
        );
        assert_eq!(
            invalidations(&r, &Resource::Issue { number: 7 }),
            [Invalidation::Issue(r.clone(), 7)]
        );
        assert_eq!(
            invalidations(&r, &Resource::Runs),
            [Invalidation::Runs(r.clone())]
        );
        assert_eq!(
            invalidations(&r, &Resource::Run { id: 9 }),
            [Invalidation::Runs(r.clone())]
        );
        assert_eq!(
            invalidations(
                &r,
                &Resource::Checks {
                    sha: "abc".to_owned()
                }
            ),
            [Invalidation::Checks(r.clone(), "abc".to_owned())]
        );
        assert_eq!(
            invalidations(&r, &Resource::Everything),
            [
                Invalidation::Repository(r.clone()),
                Invalidation::PullRequests(r.clone()),
                Invalidation::Issues(r.clone()),
                Invalidation::Runs(r.clone()),
            ]
        );
        assert!(invalidations(&r, &Resource::Unknown).is_empty());
    }

    #[test]
    fn bye_codes_decide_whether_to_reconnect() {
        assert!(matches!(bye(CloseCode::AuthExpired), End::Reauthorize));
        assert!(matches!(
            bye(CloseCode::AuthRevoked),
            End::Fatal(SourceStatus::SignInNeeded)
        ));
        match bye(CloseCode::UnsupportedVersion) {
            End::Fatal(SourceStatus::Stopped { reason }) => {
                assert!(reason.contains("update openAE"), "{reason}");
            }
            other => {
                let _ = other;
                panic!("unexpected end for an unsupported version");
            }
        }
        for code in [
            CloseCode::ProtocolError,
            CloseCode::MessageTooLarge,
            CloseCode::HeartbeatTimeout,
            CloseCode::Overloaded,
            CloseCode::Shutdown,
            CloseCode::Other,
        ] {
            assert!(matches!(bye(code), End::Retry), "{code:?}");
        }
    }

    #[test]
    fn a_quiet_socket_read_is_not_a_failure() {
        use std::io;
        for kind in [io::ErrorKind::WouldBlock, io::ErrorKind::TimedOut] {
            let error = tungstenite::Error::Io(io::Error::new(kind, "wait"));
            assert!(would_block(&error), "{kind:?}");
        }
        for kind in [io::ErrorKind::ConnectionReset, io::ErrorKind::BrokenPipe] {
            let error = tungstenite::Error::Io(io::Error::new(kind, "gone"));
            assert!(!would_block(&error), "{kind:?}");
        }
    }

    #[test]
    fn seen_message_ids_are_remembered_and_old_ones_forgotten() {
        let mut worker = worker();
        assert!(worker.first_sight("a"));
        assert!(!worker.first_sight("a"));
        for number in 0..SEEN - 1 {
            assert!(worker.first_sight(&format!("m{number}")));
        }
        // Still remembered while it is inside the window.
        assert!(!worker.first_sight("a"));
        // A new id pushes the oldest out.
        assert!(worker.first_sight("m-new"));
        assert!(worker.seen_set.len() <= SEEN);
        assert!(!worker.seen_set.contains("a"));
        assert!(worker.first_sight("a"));
    }

    #[test]
    fn watch_commands_keep_only_repos_with_ids() {
        let (commands, inbox) = crossbeam_channel::unbounded();
        let mut worker = worker();
        worker.inbox = inbox;
        assert!(!worker.take_commands());

        commands
            .send(Command::Watch(vec![
                repo(),
                key("github.com", "octo/unknown", None),
            ]))
            .expect("send");
        assert!(worker.take_commands());
        assert!(worker.watched.contains_key(&10));
        assert_eq!(worker.watched.len(), 1);
        assert!(!worker.take_commands());
    }

    #[test]
    fn watch_messages_lowercase_the_host_and_skip_id_less_repos() {
        let mut worker = worker();
        worker
            .watched
            .insert(1, key("GitHub.com", "octo/one", Some(1)));
        worker
            .watched
            .insert(2, key("GitHub.com", "octo/two", Some(2)));
        worker
            .watched
            .insert(3, key("GitHub.com", "octo/new", None));
        let ClientMessage::Watch { repos } = worker.watch_message() else {
            panic!("expected Watch");
        };
        let mut ids: Vec<u64> = repos.iter().map(|repo| repo.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, [1, 2]);
        assert!(repos.iter().all(|repo| repo.host == "github.com"));
    }

    #[test]
    fn watch_messages_are_capped() {
        let mut worker = worker();
        for id in 1..=80u64 {
            worker
                .watched
                .insert(id, key("github.com", &format!("octo/r{id}"), Some(id)));
        }
        let ClientMessage::Watch { repos } = worker.watch_message() else {
            panic!("expected Watch");
        };
        assert_eq!(repos.len(), relay_protocol::MAX_WATCHED);
        let unique: HashSet<u64> = repos.iter().map(|repo| repo.id).collect();
        assert_eq!(unique.len(), relay_protocol::MAX_WATCHED);
    }

    #[test]
    fn welcome_settles_into_live_and_took_stores_the_tokens() {
        let mut worker = worker();
        worker.took(TokenResponse {
            access_token: "access-2".to_owned(),
            expires_in: 600,
            refresh_token: "refresh-2".to_owned(),
            login: "octocat".to_owned(),
            user_id: 42,
        });
        assert_eq!(worker.config.credentials.refresh_token, "refresh-2");
        assert_eq!(worker.config.credentials.login, "octocat");
        assert_eq!(worker.config.credentials.user_id, 42);
        let (token, refresh_at) = worker.access.clone().expect("access");
        assert_eq!(token, "access-2");
        let now = Instant::now();
        assert!(refresh_at > now);
        assert!(refresh_at <= now + Duration::from_secs(600));
        assert!(!worker.access_due());

        worker.took(TokenResponse {
            access_token: "expired".to_owned(),
            expires_in: 0,
            refresh_token: "refresh-3".to_owned(),
            login: "octocat".to_owned(),
            user_id: 42,
        });
        assert!(worker.access_due());
    }

    #[test]
    fn pending_invalidations_are_deduplicated_and_flushed_on_time() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let into = seen.clone();
        let mut worker = worker();
        worker.sink = Box::new(move |invalidation| into.lock().push(invalidation));
        let r = repo();

        worker.queue(Vec::new());
        assert!(worker.pending_since.is_none());

        worker.queue(vec![
            Invalidation::Repository(r.clone()),
            Invalidation::Repository(r.clone()),
        ]);
        assert_eq!(worker.pending.len(), 1);
        worker.flush_pending(false);
        assert!(seen.lock().is_empty());

        worker.pending_since = Some(Instant::now() - BATCH - Duration::from_millis(1));
        worker.flush_pending(false);
        assert_eq!(*seen.lock(), [Invalidation::Repository(r)]);
        assert!(worker.pending.is_empty());
        assert!(worker.pending_since.is_none());
    }
}
