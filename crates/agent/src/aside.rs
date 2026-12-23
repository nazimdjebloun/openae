//! Asking a session's agent something on the side.
//!
//! [`crate::Harness::ask_aside`] has the agent answer from what it knows of
//! the session, without the question or the answer becoming part of it, and
//! without letting it do anything. It takes as long as the model does, so the
//! caller holds a [`GiveUp`] to end the wait.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::harness::HarnessError;

/// How often a wait looks whether to go on.
pub(crate) const LOOK: Duration = Duration::from_millis(100);

/// When to stop waiting for an answer. Its clones share it.
#[derive(Clone, Debug)]
pub struct GiveUp {
    stopped: Arc<AtomicBool>,
    until: Instant,
}

impl GiveUp {
    /// Waits for `long` at most.
    pub fn after(long: Duration) -> Self {
        Self {
            stopped: Arc::default(),
            until: Instant::now() + long,
        }
    }

    /// Ends the wait now.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    /// Whether [`Self::stop`] was called.
    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    /// An error once the wait is over.
    pub(crate) fn check(&self) -> Result<(), HarnessError> {
        if self.stopped() {
            return Err(HarnessError::Failed("stopped".to_string()));
        }
        if Instant::now() >= self.until {
            return Err(HarnessError::Failed("it took too long".to_string()));
        }
        Ok(())
    }

    /// How long is left.
    pub(crate) fn left(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }
}

/// `text`, unless there is nothing in it.
pub(crate) fn answer(text: &str) -> Result<String, HarnessError> {
    match text.trim() {
        "" => Err(HarnessError::Failed("it gave no answer".to_string())),
        text => Ok(text.to_string()),
    }
}
