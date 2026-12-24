//! The connections to GitHub, and how long an answer may take.
//!
//! Connections are kept between requests, and a kept one can die without a
//! word: the computer slept, the Wi-Fi or VPN changed, a router forgot it.
//! Whatever is asked on it then is never answered. So a read that gets no
//! answer is given up early and asked once more on a new connection, and
//! the other kept ones, which likely died with it, are dropped.
//!
//! What changes something is never asked twice: the first may have gone
//! through. It gets a connection of its own instead, which can't have died
//! while it was kept.

use std::io::ErrorKind;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use forge::ForgeError;
use parking_lot::{Mutex, MutexGuard};
use ureq::config::ConfigBuilder;
use ureq::http::Response;
use ureq::typestate::{AgentScope, WithBody, WithoutBody};
use ureq::{Agent, Body, Error, RequestBuilder, Timeout};

/// Finding the host.
const RESOLVE: Duration = Duration::from_secs(5);
/// Connecting to it, TLS included.
const CONNECT: Duration = Duration::from_secs(8);
/// A read's first try: no answer, or nothing more of one, for this long
/// means the connection is dead. GitHub usually answers well within a
/// second, and takes a few for a long list.
const FIRST_TRY: Duration = Duration::from_secs(8);
/// Its second, on a new connection. GitHub itself gives a request up after
/// ten seconds, and says so.
const SECOND_TRY: Duration = Duration::from_secs(15);
/// Everything about one request, its whole answer included.
const WHOLE: Duration = Duration::from_secs(30);
/// The same for a log or an artifact, which can be large. One that stops
/// coming is given up as early as any other.
const WHOLE_DOWNLOAD: Duration = Duration::from_secs(30 * 60);
/// A read that took this long is worth a line in the log.
const SLOW: Duration = Duration::from_secs(5);
/// Lines about failed reads until one works again: an outage of hours must
/// not push everything else out of the log.
const TROUBLE_LINES: u32 = 30;

const NO_HOST: &str = "its address wasn't found; are you online?";

/// What the requests go out on.
pub(crate) struct Net {
    kept: Mutex<Kept>,
    /// Failed reads since one worked.
    troubles: AtomicU32,
    /// For what changes something: a new connection each time.
    writes: Agent,
}

#[derive(Default)]
struct Kept {
    /// The client holding the kept connections, made when next needed.
    agent: Option<Agent>,
    /// Counts the clients, so that several reads failing on one of them
    /// drop its connections once.
    turn: u64,
}

/// How large an answer may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Size {
    /// JSON.
    Answer,
    /// A log, or an artifact.
    Download,
}

/// One try at a read: the client to ask with and how long it may take.
pub(crate) struct Try<'a> {
    agent: &'a Agent,
    quiet: Duration,
    whole: Duration,
}

impl Try<'_> {
    /// A GET of `url` within this try's limits.
    pub(crate) fn get(&self, url: &str) -> RequestBuilder<WithoutBody> {
        self.limited(self.agent.get(url))
    }

    /// A POST that only reads, within the same limits.
    pub(crate) fn post(&self, url: &str) -> RequestBuilder<WithBody> {
        self.limited(self.agent.post(url))
    }

    fn limited<B>(&self, request: RequestBuilder<B>) -> RequestBuilder<B> {
        request
            .config()
            .timeout_recv_response(Some(self.quiet))
            .timeout_per_read(Some(self.quiet))
            .timeout_global(Some(self.whole))
            .build()
    }
}

/// Why a try at a read came to nothing.
pub(crate) enum Failure {
    /// Nothing, or not all of it, came back.
    Net(Error),
    /// GitHub answered, and this is what that means.
    Answer(ForgeError),
}

impl From<ForgeError> for Failure {
    fn from(error: ForgeError) -> Self {
        Self::Answer(error)
    }
}

impl Net {
    pub(crate) fn new() -> Self {
        let kept = Kept {
            agent: Some(agent()),
            turn: 0,
        };
        Self {
            kept: Mutex::new(kept),
            troubles: AtomicU32::new(0),
            writes: config().max_idle_connections(0).build().into(),
        }
    }

    /// The client for what changes something.
    pub(crate) fn writes(&self) -> &Agent {
        &self.writes
    }

    /// Drops every kept connection. Requests under way on them carry on.
    pub(crate) fn reconnect(&self) {
        let mut kept = self.kept();
        kept.agent = None;
        kept.turn += 1;
    }

    /// Logs a failed read, unless there have been many since one worked.
    fn trouble(&self, line: std::fmt::Arguments) {
        let before = self.troubles.fetch_add(1, Ordering::Relaxed);
        if before < TROUBLE_LINES {
            host::log::warn("github", line);
        }
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock()
    }

    fn agent(&self) -> (Agent, u64) {
        let mut kept = self.kept();
        let turn = kept.turn;
        (kept.agent.get_or_insert_with(agent).clone(), turn)
    }

    /// Drops the connections of the client of `turn`, unless another read
    /// already did.
    fn drop_kept(&self, turn: u64) {
        let mut kept = self.kept();
        if kept.turn == turn {
            kept.agent = None;
            kept.turn += 1;
        }
    }

    /// Reads `path`, `ask` being one try at it: once more on a new
    /// connection when the first got lost on the way.
    pub(crate) fn read<T>(
        &self,
        path: &str,
        size: Size,
        ask: impl Fn(&Try<'_>) -> Result<T, Failure>,
    ) -> Result<T, ForgeError> {
        let whole = match size {
            Size::Answer => WHOLE,
            Size::Download => WHOLE_DOWNLOAD,
        };
        let started = Instant::now();
        let (agent, turn) = self.agent();
        let first = ask(&Try {
            agent: &agent,
            quiet: FIRST_TRY,
            whole,
        });
        let answer = match first {
            Err(Failure::Net(error)) if lost(&error) => {
                self.trouble(format_args!(
                    "read {path}: {} after {}; asking again on a new connection",
                    words(&error),
                    secs(started.elapsed()),
                ));
                self.drop_kept(turn);
                let (agent, _) = self.agent();
                ask(&Try {
                    agent: &agent,
                    quiet: SECOND_TRY,
                    whole,
                })
            }
            answer => answer,
        };
        let took = started.elapsed();
        match answer {
            Ok(value) => {
                let unsaid = self.troubles.swap(0, Ordering::Relaxed);
                if let Some(unsaid @ 1..) = unsaid.checked_sub(TROUBLE_LINES) {
                    host::log::info(
                        "github",
                        format_args!("reads work again; {unsaid} more failed meanwhile"),
                    );
                }
                if size == Size::Answer && took >= SLOW {
                    host::log::info("github", format_args!("read {path}: took {}", secs(took)));
                }
                Ok(value)
            }
            Err(failure) => {
                let error = match failure {
                    Failure::Net(error) => ForgeError::Network(words(&error)),
                    Failure::Answer(error) => error,
                };
                // Asking for what may not be there is how some reads work.
                if !matches!(error, ForgeError::NotFound) {
                    self.trouble(format_args!(
                        "couldn't read {path} in {}: {error}",
                        secs(took)
                    ));
                }
                Err(error)
            }
        }
    }
}

/// The whole body of `response`, up to `limit` bytes.
pub(crate) fn body(response: &mut Response<Body>, limit: u64) -> Result<Vec<u8>, Failure> {
    response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(Failure::Net)
}

/// The request or its answer got lost on a connection that was there: a new
/// one may do better. Not so when none could be made to begin with.
fn lost(error: &Error) -> bool {
    match error {
        Error::Timeout(which) => !matches!(
            which,
            Timeout::Resolve | Timeout::Connect | Timeout::Global | Timeout::PerCall
        ),
        Error::Io(_)
        | Error::Protocol(_)
        | Error::ConnectionFailed
        | Error::Decompress(..)
        | Error::BodyStalled => true,
        _ => false,
    }
}

/// What was sent when `error` happened may have reached GitHub.
pub(crate) fn may_have_arrived(error: &Error) -> bool {
    lost(error) || matches!(error, Error::Timeout(Timeout::Global))
}

/// `error` as shown and logged. An address isn't part of it: a log's is
/// signed, which makes it a key to that log.
pub(crate) fn words(error: &Error) -> String {
    match error {
        Error::Timeout(Timeout::Resolve | Timeout::Connect) => "no connection in time".to_owned(),
        Error::Timeout(Timeout::Global | Timeout::PerCall | Timeout::RecvBody) => {
            "the answer took too long".to_owned()
        }
        Error::Timeout(_) => "no answer in time".to_owned(),
        Error::HostNotFound => NO_HOST.to_owned(),
        Error::Io(error) if error.kind() == ErrorKind::UnexpectedEof => {
            "the connection was closed".to_owned()
        }
        // Windows says it this way.
        Error::Io(error) if matches!(error.raw_os_error(), Some(11001..=11004)) => {
            NO_HOST.to_owned()
        }
        Error::BadUri(_) | Error::RequireHttpsOnly(_) => "it led to a bad address".to_owned(),
        other => other.to_string(),
    }
}

fn secs(took: Duration) -> String {
    format!("{:.1} s", took.as_secs_f32())
}

/// An HTTP client for GitHub that keeps its connections.
pub(crate) fn agent() -> Agent {
    // Opening a pull request or a CI run asks for seven or more reads at
    // once. The defaults (3 idle connections per host, kept 15 s) throw
    // most of those connections away, so the next burst pays fresh TLS
    // handshakes. Keep a burst's worth warm for a minute, past a poll
    // interval.
    config()
        .max_idle_connections(16)
        .max_idle_connections_per_host(8)
        .max_idle_age(Duration::from_secs(60))
        .build()
        .into()
}

/// What every client for GitHub has in common: answers of any status come
/// back as answers. TLS is rustls (aws-lc-rs), trusting what the OS trusts.
fn config() -> ConfigBuilder<AgentScope> {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    Agent::config_builder()
        .http_status_as_error(false)
        .timeout_resolve(Some(RESOLVE))
        .timeout_connect(Some(CONNECT))
        .timeout_global(Some(WHOLE))
        .user_agent("openAE")
        .tls_config(tls)
}
