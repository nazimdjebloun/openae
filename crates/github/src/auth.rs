//! Signing in with GitHub's device flow: the app asks for a code, the user
//! enters it at github.com/login/device in their browser, and the app polls
//! until GitHub hands over a token. No password passes through the app, and
//! no client secret is needed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use forge::ForgeError;
use serde::Deserialize;

/// What the token may do. Ignored by GitHub Apps, which use the app's
/// permissions instead.
pub const SCOPES: &str = "repo read:org notifications workflow";

/// The client id of the user's own GitHub App or OAuth app, from
/// `OPENAE_GITHUB_CLIENT_ID`. openAE ships none on purpose: there is no
/// shared app between a user and GitHub. Without one, they sign in with a
/// token they made.
pub fn client_id() -> Option<String> {
    std::env::var("OPENAE_GITHUB_CLIENT_ID")
        .ok()
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
}

/// The code to show the user, and what the app polls with.
#[derive(Debug, Clone)]
pub struct DeviceCode {
    /// Kept by the app; never shown.
    device_code: String,
    /// What the user types at `verification_uri`.
    pub user_code: String,
    /// Where the user enters it.
    pub verification_uri: String,
    /// When the code stops working.
    pub expires_at: Instant,
    /// How often GitHub lets the app ask.
    interval: Duration,
}

/// Why signing in with the device flow ended without a token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DeviceFlowError {
    /// The user said no.
    #[error("the sign-in was declined on GitHub")]
    Denied,
    /// The code ran out before the user entered it.
    #[error("the code expired; start again")]
    Expired,
    /// Stopped from the app.
    #[error("cancelled")]
    Cancelled,
    /// Anything else.
    #[error("{0}")]
    Failed(String),
}

#[derive(Deserialize)]
struct CodeAnswer {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: Option<u64>,
}

#[derive(Deserialize)]
struct TokenAnswer {
    access_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
    interval: Option<u64>,
}

use crate::net::agent;

/// Asks `host` for a device code.
pub fn start(host: &str, client_id: &str) -> Result<DeviceCode, ForgeError> {
    let url = format!("https://{host}/login/device/code");
    let mut response = agent()
        .post(&url)
        .header("Accept", "application/json")
        .send_form([("client_id", client_id), ("scope", SCOPES)])
        .map_err(|error| ForgeError::Network(error.to_string()))?;
    let status = response.status().as_u16();
    if status != 200 {
        let message = response.body_mut().read_to_string().unwrap_or_default();
        return Err(ForgeError::Http { status, message });
    }
    let answer: CodeAnswer = response
        .body_mut()
        .read_json()
        .map_err(|error| ForgeError::Decode(error.to_string()))?;
    Ok(DeviceCode {
        device_code: answer.device_code,
        user_code: answer.user_code,
        verification_uri: answer.verification_uri,
        expires_at: Instant::now() + Duration::from_secs(answer.expires_in),
        interval: Duration::from_secs(answer.interval.unwrap_or(5).max(1)),
    })
}

/// Polls until the user enters `code` (the token), declines, the code
/// expires, or `cancel` is set. Blocks: run it on a background thread.
pub fn finish(
    host: &str,
    client_id: &str,
    code: &DeviceCode,
    cancel: &AtomicBool,
) -> Result<String, DeviceFlowError> {
    let url = format!("https://{host}/login/oauth/access_token");
    let agent = agent();
    let mut interval = code.interval;
    loop {
        // Sleep in short steps, so a cancel lands quickly.
        let wake = Instant::now() + interval;
        while Instant::now() < wake {
            if cancel.load(Ordering::Relaxed) {
                return Err(DeviceFlowError::Cancelled);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        if Instant::now() >= code.expires_at {
            return Err(DeviceFlowError::Expired);
        }
        let response = agent
            .post(&url)
            .header("Accept", "application/json")
            .send_form([
                ("client_id", client_id),
                ("device_code", code.device_code.as_str()),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ]);
        let mut response = match response {
            Ok(response) => response,
            // A dropped connection: try again at the next interval.
            Err(_) => continue,
        };
        let Ok(answer) = response.body_mut().read_json::<TokenAnswer>() else {
            continue;
        };
        if let Some(token) = answer.access_token {
            return Ok(token);
        }
        match answer.error.as_deref() {
            Some("authorization_pending") | None => {}
            Some("slow_down") => {
                interval = answer
                    .interval
                    .map_or(interval + Duration::from_secs(5), Duration::from_secs);
            }
            Some("expired_token") => return Err(DeviceFlowError::Expired),
            Some("access_denied") => return Err(DeviceFlowError::Denied),
            Some(other) => {
                return Err(DeviceFlowError::Failed(
                    answer.error_description.unwrap_or_else(|| other.to_owned()),
                ));
            }
        }
    }
}
