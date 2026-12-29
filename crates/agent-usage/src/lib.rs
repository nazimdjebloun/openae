//! Reads the coding agents' usage limits as percentage windows.
//!
//! openAE never asks for a new login: each reader uses the sign-in the provider's
//! own CLI already keeps on this machine and calls the same usage endpoint
//! that CLI's usage view calls.
//!
//! - Claude Code: the OAuth token in `~/.claude/.credentials.json`, against
//!   `GET https://api.anthropic.com/api/oauth/usage`.
//! - Codex: the OAuth token in `$CODEX_HOME/auth.json` (default
//!   `~/.codex/auth.json`), against `GET https://chatgpt.com/backend-api/wham/usage`.
//! - OpenCode: the running local OpenCode service's
//!   `GET /api/experimental/usage/limits`, or an OpenCode Go API key against
//!   `GET https://opencode.ai/zen/go/v1/usage`.
//! - Grok Build: the plan window `grok --no-auto-update usage --json` reports
//!   with its existing sign-in.
//! - Antigravity: the quota windows `agy usage --json` reports with its
//!   existing Google sign-in.
//!
//! Every call is blocking; the app runs them off the UI thread. Nothing here
//! touches settings: the caller decides which providers may be read.

mod antigravity;
mod claude;
mod codex;
mod grok;
mod http;
mod opencode;
mod reset;

use std::fmt;
use std::time::SystemTime;

/// A coding-agent provider whose usage limits can be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    /// Anthropic's Claude Code.
    Claude,
    /// OpenAI's Codex.
    Codex,
    /// OpenCode.
    OpenCode,
    /// SpaceXSI's Grok Build.
    Grok,
    /// Google's Antigravity.
    Antigravity,
}

impl Provider {
    /// Every provider, in the order the usage window lists them.
    pub const ALL: [Self; 5] = [
        Self::Claude,
        Self::Codex,
        Self::OpenCode,
        Self::Grok,
        Self::Antigravity,
    ];

    /// The stable provider id shared with settings and the chat harnesses.
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Grok => "grok",
            Self::Antigravity => "antigravity",
        }
    }

    /// The provider's display name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
            Self::Grok => "Grok",
            Self::Antigravity => "Antigravity",
        }
    }
}

/// One rolling usage window, as a percentage of the limit used.
#[derive(Clone, Debug, PartialEq)]
pub struct LimitWindow {
    /// The window's label, such as `Session`, `Weekly` or `Monthly`.
    pub label: String,
    /// How much of the window's limit has been used, from `0.0` to `100.0`.
    pub used_percent: f32,
    /// When the window resets, when the provider says.
    pub resets_at: Option<SystemTime>,
}

/// Every limit window read for one provider.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderUsage {
    /// Which provider this reading is for.
    pub provider: Provider,
    /// Its limit windows, shortest first.
    pub windows: Vec<LimitWindow>,
}

/// Why a provider's usage couldn't be read. The message is fit to show the
/// person as-is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsageError {
    /// The provider's CLI isn't signed in on this machine.
    NotSignedIn(String),
    /// The saved sign-in is no longer accepted.
    AuthExpired(String),
    /// The provider is limiting how often usage may be read.
    RateLimited(String),
    /// The provider or endpoint couldn't be reached or answered badly.
    Unavailable(String),
    /// The device is offline or the request failed before an answer.
    Network(String),
}

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSignedIn(message)
            | Self::AuthExpired(message)
            | Self::RateLimited(message)
            | Self::Unavailable(message)
            | Self::Network(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for UsageError {}

/// Reads `provider`'s current usage limits from the sign-in already on this
/// machine.
///
/// # Errors
///
/// [`UsageError`] says why: not signed in, expired, rate limited, offline, or
/// an unexpected answer.
pub fn read(provider: Provider) -> Result<ProviderUsage, UsageError> {
    let windows = match provider {
        Provider::Claude => claude::read()?,
        Provider::Codex => codex::read()?,
        Provider::OpenCode => opencode::read()?,
        Provider::Grok => grok::read()?,
        Provider::Antigravity => antigravity::read()?,
    };
    Ok(ProviderUsage { provider, windows })
}

#[cfg(test)]
mod tests {
    use super::Provider;

    #[test]
    fn provider_ids_match_the_settings_and_harness_ids() {
        assert_eq!(Provider::Claude.id(), "claude");
        assert_eq!(Provider::Codex.id(), "codex");
        assert_eq!(Provider::OpenCode.id(), "opencode");
        assert_eq!(Provider::Grok.id(), "grok");
        assert_eq!(Provider::Antigravity.id(), "antigravity");
        assert_eq!(Provider::ALL.len(), 5);
    }
}
