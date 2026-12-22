//! openAE's end of the relay.
//!
//! [`begin_sign_in`] signs in through the browser; [`store`] keeps the
//! refresh token in the OS keychain; [`RelaySource`] is the
//! [`forge::RemoteEventSource`] that holds the WebSocket on its own
//! thread and hands forge invalidations to the app. The app's GitHub
//! token never comes near any of it.

mod auth;
mod source;
pub mod store;

pub use auth::{PendingSignIn, begin_sign_in, refresh, revoke};
pub use source::{RelayConfig, RelaySource};
pub use store::Credentials;

/// Something about the relay that failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RelayError {
    /// No answer.
    #[error("couldn't reach the relay: {0}")]
    Network(String),
    /// The relay answered with an error.
    #[error("the relay said: {0}")]
    Relay(String),
    /// The relay sign-in ran out or was revoked.
    #[error("sign in to live updates again")]
    SignInNeeded,
    /// The user turned the sign-in down in the browser.
    #[error("live updates weren't turned on")]
    Denied,
    /// The sign-in was stopped or took too long.
    #[error("the sign-in was stopped")]
    Cancelled,
}
