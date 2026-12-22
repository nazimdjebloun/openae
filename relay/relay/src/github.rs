//! The relay's few calls to GitHub, blocking (run them with
//! `spawn_blocking`). Sign-in: swap an OAuth code for a user token, read the
//! user, revoke the token. Access: as the GitHub App, find a repo's
//! installation and ask whether an account may read the repo.

use std::collections::HashMap;
use std::time::Duration;

use parking_lot::Mutex;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::config::{AppConfig, Config};
use crate::crypto::{AppKey, CryptoError, now};
use crate::storage::User;

/// A call that failed.
#[derive(Debug, thiserror::Error)]
pub enum GitHubError {
    /// No answer.
    #[error("network: {0}")]
    Network(String),
    /// An answer that isn't what was asked for.
    #[error("GitHub answered {status}")]
    Status {
        /// The HTTP status.
        status: u16,
    },
    /// An answer that can't be read.
    #[error("unexpected answer: {0}")]
    Decode(String),
    /// GitHub turned the OAuth code down.
    #[error("GitHub refused the sign-in: {0}")]
    OAuth(String),
    /// The app key failed.
    #[error(transparent)]
    Crypto(#[from] CryptoError),
}

fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .user_agent("openae-relay")
        .tls_config(tls)
        .build()
        .into()
}

fn read<T: DeserializeOwned>(
    response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<Option<T>, GitHubError> {
    let mut response = response.map_err(|error| GitHubError::Network(error.to_string()))?;
    match response.status().as_u16() {
        200..=299 => response
            .body_mut()
            .read_json()
            .map(Some)
            .map_err(|error| GitHubError::Decode(error.to_string())),
        404 => Ok(None),
        status => Err(GitHubError::Status { status }),
    }
}

/// Talks to GitHub for the relay.
pub struct GitHub {
    agent: ureq::Agent,
    web: String,
    api: String,
    app: Option<(AppConfig, AppKey)>,
    /// Installation tokens by installation, with when they run out.
    installation_tokens: Mutex<HashMap<u64, (String, u64)>>,
}

impl GitHub {
    /// A client for `config`'s host and app.
    ///
    /// # Errors
    ///
    /// [`GitHubError::Crypto`] when the app's private key can't be read.
    pub fn new(config: &Config) -> Result<Self, GitHubError> {
        let app = match &config.app {
            Some(app) => Some((app.clone(), AppKey::from_pem(app.private_key.expose_str())?)),
            None => None,
        };
        Ok(Self {
            agent: agent(),
            web: config.github_web.clone(),
            api: config.github_api.clone(),
            app,
            installation_tokens: Mutex::new(HashMap::new()),
        })
    }

    fn app(&self) -> Result<&(AppConfig, AppKey), GitHubError> {
        self.app
            .as_ref()
            .ok_or_else(|| GitHubError::OAuth("no GitHub App configured".to_owned()))
    }

    /// Where the browser goes to authorize the app.
    pub fn authorize_url(&self, state: &str, redirect: &str) -> Result<String, GitHubError> {
        let (app, _) = self.app()?;
        Ok(format!(
            "{}/login/oauth/authorize?client_id={}&state={}&redirect_uri={}",
            self.web,
            encode(&app.client_id),
            encode(state),
            encode(redirect),
        ))
    }

    /// Swaps an OAuth `code` for who signed in, revoking the user token it
    /// gave at once: the relay keeps no GitHub token.
    pub fn sign_in(&self, code: &str, redirect: &str) -> Result<User, GitHubError> {
        #[derive(Deserialize)]
        struct TokenAnswer {
            access_token: Option<String>,
            error: Option<String>,
        }
        #[derive(Deserialize)]
        struct Me {
            id: u64,
            login: String,
        }
        let (app, _) = self.app()?;
        let response = self
            .agent
            .post(&format!("{}/login/oauth/access_token", self.web))
            .header("Accept", "application/json")
            .send_form([
                ("client_id", app.client_id.as_str()),
                ("client_secret", app.client_secret.expose_str()),
                ("code", code),
                ("redirect_uri", redirect),
            ]);
        let answer: TokenAnswer = read(response)?.ok_or(GitHubError::Status { status: 404 })?;
        let token = match (answer.access_token, answer.error) {
            (Some(token), _) => token,
            (None, error) => return Err(GitHubError::OAuth(error.unwrap_or_default())),
        };
        let me: Result<Option<Me>, GitHubError> = read(
            self.agent
                .get(&format!("{}/user", self.api))
                .header("Authorization", &format!("Bearer {token}"))
                .header("Accept", "application/vnd.github+json")
                .call(),
        );
        // Revoke whatever happened above; a failure here only leaves a
        // token GitHub expires by itself.
        let revoked = self
            .agent
            .delete(&format!(
                "{}/applications/{}/token",
                self.api, app.client_id
            ))
            .header(
                "Authorization",
                &format!(
                    "Basic {}",
                    base64_basic(&app.client_id, app.client_secret.expose_str())
                ),
            )
            .header("Accept", "application/vnd.github+json")
            .force_send_body()
            .send_json(serde_json::json!({ "access_token": token }));
        if let Err(error) = revoked {
            tracing::warn!(%error, "couldn't revoke the sign-in's user token");
        }
        let me = me?.ok_or(GitHubError::Status { status: 404 })?;
        Ok(User {
            id: me.id,
            login: me.login,
        })
    }

    fn app_get<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>, GitHubError> {
        let (app, key) = self.app()?;
        let jwt = key.jwt(app.app_id, now())?;
        read(
            self.agent
                .get(&format!("{}{path}", self.api))
                .header("Authorization", &format!("Bearer {jwt}"))
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .call(),
        )
    }

    /// The app's installation on repo `id`, if it is installed there.
    pub fn installation(&self, repo_id: u64) -> Result<Option<u64>, GitHubError> {
        #[derive(Deserialize)]
        struct Installation {
            id: u64,
        }
        Ok(self
            .app_get::<Installation>(&format!("/repositories/{repo_id}/installation"))?
            .map(|installation| installation.id))
    }

    fn installation_token(&self, installation: u64) -> Result<String, GitHubError> {
        #[derive(Deserialize)]
        struct Token {
            token: String,
        }
        if let Some((token, until)) = self.installation_tokens.lock().get(&installation)
            && *until > now() + 5 * 60
        {
            return Ok(token.clone());
        }
        let (app, key) = self.app()?;
        let jwt = key.jwt(app.app_id, now())?;
        let token: Token = read(
            self.agent
                .post(&format!(
                    "{}/app/installations/{installation}/access_tokens",
                    self.api
                ))
                .header("Authorization", &format!("Bearer {jwt}"))
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .send_empty(),
        )?
        .ok_or(GitHubError::Status { status: 404 })?;
        // GitHub gives an hour; count on 55 minutes.
        self.installation_tokens
            .lock()
            .insert(installation, (token.token.clone(), now() + 55 * 60));
        Ok(token.token)
    }

    /// Forgets installation tokens, after the app was removed somewhere.
    pub fn forget_installation(&self, installation: u64) {
        self.installation_tokens.lock().remove(&installation);
    }

    /// Whether `user` may read repo `repo_id`, seen from installation
    /// `installation`: a public repo yes; a private one when GitHub gives
    /// the account any permission on it.
    pub fn can_read(
        &self,
        installation: u64,
        repo_id: u64,
        user: &User,
    ) -> Result<bool, GitHubError> {
        #[derive(Deserialize)]
        struct Repo {
            full_name: String,
            private: bool,
        }
        #[derive(Deserialize)]
        struct Permission {
            permission: String,
        }
        let token = self.installation_token(installation)?;
        let get = |path: String| {
            self.agent
                .get(&format!("{}{path}", self.api))
                .header("Authorization", &format!("Bearer {token}"))
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .call()
        };
        let Some(repo) = read::<Repo>(get(format!("/repositories/{repo_id}")))? else {
            return Ok(false);
        };
        if !repo.private {
            return Ok(true);
        }
        let permission = read::<Permission>(get(format!(
            "/repos/{}/collaborators/{}/permission",
            repo.full_name,
            encode(&user.login)
        )))?;
        Ok(permission.is_some_and(|permission| permission.permission != "none"))
    }
}

/// Percent-encodes `text` for a query value or path segment.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn base64_basic(user: &str, password: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"))
}
