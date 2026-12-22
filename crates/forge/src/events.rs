//! Remote changes as invalidations, and where they come from.
//!
//! The app never takes remote state from an event: an [`Invalidation`] only
//! says which part to read again, so a duplicate, late or out-of-order event
//! costs one extra read and never shows older state. Polling sends them
//! today. A relay (webhooks to a server, pushed to the app) is a
//! [`RemoteEventSource`]: while one is live the app polls far less, and
//! when it drops, polling takes over again.

use crate::model::RepoKey;

/// A part of a repo's remote state that may have changed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Invalidation {
    /// The repo's metadata (description, default branch, permissions).
    Repository(RepoKey),
    /// Which pull requests there are, and their rows.
    PullRequests(RepoKey),
    /// One pull request: detail, files, checks.
    PullRequest(RepoKey, u64),
    /// Which issues there are.
    Issues(RepoKey),
    /// One issue and its comments.
    Issue(RepoKey, u64),
    /// CI runs.
    Runs(RepoKey),
    /// The checks on a commit.
    Checks(RepoKey, String),
    /// The account's notifications.
    Notifications,
    /// Anything: after reconnecting, read everything shown.
    Everything,
}

/// Where a source hands its invalidations. Callable from any thread.
pub type Sink = Box<dyn Fn(Invalidation) + Send + Sync>;

/// How a push source is doing, for the status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceStatus {
    /// Connecting for the first time.
    Connecting,
    /// Connected and delivering.
    Live,
    /// Lost; trying again (`attempt` times so far). Polling covers the gap.
    Retrying {
        /// Attempts so far.
        attempt: u32,
    },
    /// Its sign-in ran out or was revoked: sign in to it again.
    SignInNeeded,
    /// Stopped for good, with why (such as a protocol openAE doesn't speak).
    Stopped {
        /// For people.
        reason: String,
    },
}

/// Something that tells the app when remote state changed: the relay.
/// Polling isn't one: it is the app's fallback while no source is live.
pub trait RemoteEventSource: Send {
    /// A short name for diagnostics, such as `relay`.
    fn name(&self) -> &str;

    /// Starts delivering into `sink`, on the source's own thread. Delivery
    /// stops when the source is dropped.
    fn start(&mut self, sink: Sink);

    /// It is connected and delivering now. While it is, the app polls only
    /// as a safety net.
    fn is_live(&self) -> bool;

    /// How it is doing.
    fn status(&self) -> SourceStatus {
        if self.is_live() {
            SourceStatus::Live
        } else {
            SourceStatus::Connecting
        }
    }

    /// Deliver for exactly these repos from now on (the ones the app
    /// shows). Repos whose id isn't known yet can't be watched.
    fn watch(&mut self, repos: Vec<RepoKey>) {
        let _ = repos;
    }
}
