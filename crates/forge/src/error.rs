//! Why a forge call failed, sorted the way the UI explains it.

use std::time::SystemTime;

/// A failed forge call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ForgeError {
    /// No account is connected.
    #[error("not signed in to GitHub")]
    SignedOut,
    /// The token was refused: expired, revoked, or wrong. Sign in again.
    #[error("GitHub refused the sign-in; sign in again")]
    Unauthorized,
    /// The account may not do this, or the app isn't installed on the repo.
    #[error("no access: {0}")]
    Forbidden(String),
    /// The repo, or the thing asked for, isn't there (or is hidden from the
    /// account, which GitHub reports the same way).
    #[error("not found, or not visible to this account")]
    NotFound,
    /// Too many requests: wait until `reset` (when known).
    #[error("GitHub's rate limit is used up for now")]
    RateLimited {
        /// When the limit resets.
        reset: Option<SystemTime>,
    },
    /// The host couldn't be reached.
    #[error("couldn't reach GitHub: {0}")]
    Network(String),
    /// Any other answer the host gave.
    #[error("GitHub answered {status}: {message}")]
    Http {
        /// The HTTP status.
        status: u16,
        /// The host's message.
        message: String,
    },
    /// The answer wasn't what was expected.
    #[error("couldn't read GitHub's answer: {0}")]
    Decode(String),
}

impl ForgeError {
    /// Signing in again is the fix.
    pub fn needs_sign_in(&self) -> bool {
        matches!(self, Self::SignedOut | Self::Unauthorized)
    }

    /// Worth trying again later on its own (polling backs off meanwhile).
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Network(_) | Self::RateLimited { .. })
            || matches!(self, Self::Http { status, .. } if *status >= 500)
    }
}
