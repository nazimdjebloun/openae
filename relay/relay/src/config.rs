//! Configuration, from the environment. Secrets are held in [`Secret`],
//! which never prints its value.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

/// A value that must never reach a log.
#[derive(Clone)]
pub struct Secret(Vec<u8>);

impl Secret {
    /// The secret's bytes.
    pub fn expose(&self) -> &[u8] {
        &self.0
    }

    /// The secret as text, for values GitHub gives as text.
    pub fn expose_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }

    /// A secret made in a test.
    #[cfg(test)]
    pub(crate) fn from_bytes(bytes: &[u8]) -> Self {
        Self(bytes.to_vec())
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// The GitHub App the relay works for.
#[derive(Debug, Clone)]
pub struct AppConfig {
    /// The app's numeric id, for its JWT.
    pub app_id: u64,
    /// The app's private key (PEM, PKCS#1 or PKCS#8), for its JWT.
    pub private_key: Secret,
    /// The app's OAuth client id.
    pub client_id: String,
    /// The app's OAuth client secret.
    pub client_secret: Secret,
}

/// How the relay runs.
#[derive(Debug, Clone)]
pub struct Config {
    /// Where to listen. Behind a TLS proxy in production.
    pub bind: SocketAddr,
    /// The relay's public base URL, such as `https://relay.example.com`:
    /// GitHub's OAuth callback goes to `<public_url>/v1/auth/callback`.
    pub public_url: String,
    /// The SQLite file.
    pub database: PathBuf,
    /// The GitHub host served, such as `github.com`.
    pub github_host: String,
    /// GitHub's web base, such as `https://github.com`.
    pub github_web: String,
    /// GitHub's REST base, such as `https://api.github.com`.
    pub github_api: String,
    /// Webhook secrets: the current one first, then one being rotated out.
    pub webhook_secrets: Vec<Secret>,
    /// Keys that sign access tokens: the current one first, then one being
    /// rotated out.
    pub signing_keys: Vec<Secret>,
    /// The GitHub App, unless in dev mode.
    pub app: Option<AppConfig>,
    /// Dev mode: no GitHub App; sign-in hands out a session for
    /// [`Config::dev_user`] and every repo may be watched. Loopback only.
    pub dev: bool,
    /// The account dev mode signs in as: login and id.
    pub dev_user: (String, u64),
    /// Trust `X-Forwarded-For` for client addresses (behind a proxy).
    pub trust_proxy: bool,
    /// A bearer token for `/metrics`; none hides it.
    pub metrics_token: Option<Secret>,
    /// How long an access token lasts.
    pub access_ttl: Duration,
    /// How long a session lasts without being refreshed.
    pub session_ttl: Duration,
    /// The most WebSocket connections at once.
    pub max_connections: usize,
    /// The most WebSocket connections one account may hold.
    pub max_connections_per_user: usize,
    /// Messages queued for one connection before it counts as slow.
    pub queue_per_connection: usize,
    /// How often to ping.
    pub heartbeat: Duration,
}

/// A missing or bad setting.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// A required variable is unset.
    #[error("{0} is not set")]
    Missing(&'static str),
    /// A variable can't be read.
    #[error("{0}: {1}")]
    Bad(&'static str, String),
}

fn var(name: &'static str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn required(name: &'static str) -> Result<String, ConfigError> {
    var(name).ok_or(ConfigError::Missing(name))
}

fn parsed<T: std::str::FromStr>(name: &'static str, default: T) -> Result<T, ConfigError>
where
    T::Err: std::fmt::Display,
{
    match var(name) {
        Some(text) => text
            .trim()
            .parse()
            .map_err(|error: T::Err| ConfigError::Bad(name, error.to_string())),
        None => Ok(default),
    }
}

/// A secret given inline, or read from the file a `<NAME>_FILE` variable
/// names (the usual way to pass container secrets).
fn secret(name: &'static str, file_name: &'static str) -> Result<Option<Secret>, ConfigError> {
    if let Some(path) = var(file_name) {
        let bytes =
            std::fs::read(&path).map_err(|error| ConfigError::Bad(file_name, error.to_string()))?;
        let text = String::from_utf8_lossy(&bytes).trim().as_bytes().to_vec();
        return Ok(Some(Secret(text)));
    }
    Ok(var(name).map(|text| Secret(text.trim().as_bytes().to_vec())))
}

impl Config {
    /// Reads the configuration from the environment.
    ///
    /// Required: `RELAY_PUBLIC_URL`, `RELAY_SIGNING_KEY` (at least 32
    /// bytes), `GITHUB_WEBHOOK_SECRET`; outside dev mode also
    /// `GITHUB_APP_ID`, `GITHUB_APP_PRIVATE_KEY` (or `_FILE`),
    /// `GITHUB_CLIENT_ID` and `GITHUB_CLIENT_SECRET`. Every secret may be
    /// given as `<NAME>_FILE` instead.
    ///
    /// # Errors
    ///
    /// [`ConfigError`] for a missing or bad value, or dev mode on an
    /// address that isn't loopback.
    pub fn from_env() -> Result<Self, ConfigError> {
        let dev = parsed("RELAY_DEV_MODE", false)?;
        let bind: SocketAddr = parsed("RELAY_BIND", SocketAddr::from(([127, 0, 0, 1], 8787)))?;
        if dev && !bind.ip().is_loopback() {
            return Err(ConfigError::Bad(
                "RELAY_DEV_MODE",
                "dev mode only listens on a loopback address".to_owned(),
            ));
        }
        let public_url = required("RELAY_PUBLIC_URL")?
            .trim_end_matches('/')
            .to_owned();
        if !dev && !public_url.starts_with("https://") {
            return Err(ConfigError::Bad(
                "RELAY_PUBLIC_URL",
                "must be https:// outside dev mode".to_owned(),
            ));
        }
        let mut webhook_secrets = vec![
            secret("GITHUB_WEBHOOK_SECRET", "GITHUB_WEBHOOK_SECRET_FILE")?
                .ok_or(ConfigError::Missing("GITHUB_WEBHOOK_SECRET"))?,
        ];
        webhook_secrets.extend(secret(
            "GITHUB_WEBHOOK_SECRET_PREVIOUS",
            "GITHUB_WEBHOOK_SECRET_PREVIOUS_FILE",
        )?);
        let mut signing_keys = vec![
            secret("RELAY_SIGNING_KEY", "RELAY_SIGNING_KEY_FILE")?
                .ok_or(ConfigError::Missing("RELAY_SIGNING_KEY"))?,
        ];
        signing_keys.extend(secret(
            "RELAY_SIGNING_KEY_PREVIOUS",
            "RELAY_SIGNING_KEY_PREVIOUS_FILE",
        )?);
        if signing_keys.iter().any(|key| key.expose().len() < 32) {
            return Err(ConfigError::Bad(
                "RELAY_SIGNING_KEY",
                "needs at least 32 bytes".to_owned(),
            ));
        }
        let app = if dev {
            None
        } else {
            Some(AppConfig {
                app_id: parsed("GITHUB_APP_ID", 0u64)?,
                private_key: secret("GITHUB_APP_PRIVATE_KEY", "GITHUB_APP_PRIVATE_KEY_FILE")?
                    .ok_or(ConfigError::Missing("GITHUB_APP_PRIVATE_KEY"))?,
                client_id: required("GITHUB_CLIENT_ID")?,
                client_secret: secret("GITHUB_CLIENT_SECRET", "GITHUB_CLIENT_SECRET_FILE")?
                    .ok_or(ConfigError::Missing("GITHUB_CLIENT_SECRET"))?,
            })
        };
        if app.as_ref().is_some_and(|app| app.app_id == 0) {
            return Err(ConfigError::Missing("GITHUB_APP_ID"));
        }
        let github_host = var("GITHUB_HOST").unwrap_or_else(|| "github.com".to_owned());
        let (default_web, default_api) = if github_host == "github.com" {
            (
                "https://github.com".to_owned(),
                "https://api.github.com".to_owned(),
            )
        } else {
            (
                format!("https://{github_host}"),
                format!("https://{github_host}/api/v3"),
            )
        };
        Ok(Self {
            bind,
            public_url,
            database: PathBuf::from(var("RELAY_DATABASE").unwrap_or_else(|| "relay.db".to_owned())),
            github_host: github_host.to_ascii_lowercase(),
            github_web: var("GITHUB_WEB_URL").unwrap_or(default_web),
            github_api: var("GITHUB_API_URL").unwrap_or(default_api),
            webhook_secrets,
            signing_keys,
            app,
            dev,
            dev_user: (
                var("RELAY_DEV_LOGIN").unwrap_or_else(|| "dev".to_owned()),
                parsed("RELAY_DEV_USER_ID", 1u64)?,
            ),
            trust_proxy: parsed("RELAY_TRUST_PROXY", false)?,
            metrics_token: secret("RELAY_METRICS_TOKEN", "RELAY_METRICS_TOKEN_FILE")?,
            access_ttl: Duration::from_secs(parsed("RELAY_ACCESS_TTL_SECS", 15 * 60)?),
            session_ttl: Duration::from_secs(parsed("RELAY_SESSION_TTL_SECS", 30 * 24 * 3600)?),
            max_connections: parsed("RELAY_MAX_CONNECTIONS", 10_000)?,
            max_connections_per_user: parsed("RELAY_MAX_CONNECTIONS_PER_USER", 8)?,
            queue_per_connection: parsed("RELAY_QUEUE_PER_CONNECTION", 256)?,
            heartbeat: Duration::from_secs(parsed(
                "RELAY_HEARTBEAT_SECS",
                relay_protocol::DEFAULT_HEARTBEAT_SECS,
            )?),
        })
    }
}

#[cfg(test)]
mod secret_tests {
    use super::Secret;

    #[test]
    fn secrets_do_not_print_their_value() {
        let secret = Secret::from_bytes(b"very-secret-value");
        assert_eq!(secret.expose(), b"very-secret-value");
        assert_eq!(secret.expose_str(), "very-secret-value");
        let shown = format!("{secret:?}");
        assert!(!shown.contains("very-secret"), "{shown}");
        assert_eq!(shown, "Secret(..)");
    }

    #[test]
    fn a_non_utf8_secret_exposes_no_text() {
        let secret = Secret(vec![0xff, 0xfe]);
        assert_eq!(secret.expose(), [0xff, 0xfe]);
        assert_eq!(secret.expose_str(), "");
    }
}
