//! The relay sign-in, kept in the OS keychain next to openAE's GitHub token:
//! one entry per relay. Only the refresh token and who it belongs to; the
//! short access token lives in memory.

use serde::{Deserialize, Serialize};

const SERVICE: &str = "openAE Relay";

/// A kept relay sign-in.
#[derive(Clone, Serialize, Deserialize)]
pub struct Credentials {
    /// Swaps once for a new pair. Never shown or logged.
    pub refresh_token: String,
    /// The GitHub account it belongs to.
    pub login: String,
    /// Its GitHub id.
    pub user_id: u64,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("login", &self.login)
            .field("user_id", &self.user_id)
            .finish_non_exhaustive()
    }
}

fn entry(relay: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, relay).map_err(|error| error.to_string())
}

/// Keeps `credentials` for relay `relay` (its base URL).
///
/// # Errors
///
/// The keychain's complaint, as text.
pub fn save(relay: &str, credentials: &Credentials) -> Result<(), String> {
    let text = serde_json::to_string(credentials).map_err(|error| error.to_string())?;
    entry(relay)?
        .set_password(&text)
        .map_err(|error| format!("couldn't save the relay sign-in: {error}"))
}

/// The sign-in kept for `relay`, if any.
///
/// # Errors
///
/// The keychain's complaint, as text.
pub fn load(relay: &str) -> Result<Option<Credentials>, String> {
    match entry(relay)?.get_password() {
        Ok(text) => Ok(serde_json::from_str(&text).ok()),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(format!("couldn't read the keychain: {error}")),
    }
}

/// Forgets `relay`'s sign-in. Nothing kept is fine.
///
/// # Errors
///
/// The keychain's complaint, as text.
pub fn delete(relay: &str) -> Result<(), String> {
    match entry(relay)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(format!("couldn't remove the relay sign-in: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_never_prints_the_refresh_token() {
        let credentials = Credentials {
            refresh_token: "secret-refresh".to_owned(),
            login: "octocat".to_owned(),
            user_id: 7,
        };
        let shown = format!("{credentials:?}");
        assert!(!shown.contains("secret-refresh"), "{shown}");
        assert!(shown.contains("octocat"), "{shown}");
        assert!(shown.contains('7'), "{shown}");
    }

    #[test]
    fn credentials_round_trip_through_json() {
        let credentials = Credentials {
            refresh_token: "refresh".to_owned(),
            login: "octocat".to_owned(),
            user_id: 7,
        };
        let text = serde_json::to_string(&credentials).expect("json");
        let back: Credentials = serde_json::from_str(&text).expect("back");
        assert_eq!(back.refresh_token, credentials.refresh_token);
        assert_eq!(back.login, credentials.login);
        assert_eq!(back.user_id, credentials.user_id);
    }
}
