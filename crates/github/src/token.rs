//! The sign-in token, kept in the OS keychain: Windows Credential Manager,
//! macOS Keychain, or the Secret Service on Linux. One entry per host. The
//! token is never written to a file, a log or the state file.

use serde::{Deserialize, Serialize};

/// The keychain's service name for openAE's GitHub tokens.
const SERVICE: &str = "openAE GitHub";

/// How the token was got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TokenKind {
    /// From the device flow.
    DeviceFlow,
    /// A personal access token the user pasted.
    Personal,
}

/// A stored sign-in.
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredToken {
    /// The token itself. Never shown or logged.
    pub token: String,
    /// How it was got.
    pub kind: TokenKind,
    /// The login it belongs to, once read.
    #[serde(default)]
    pub login: Option<String>,
}

impl std::fmt::Debug for StoredToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredToken")
            .field("kind", &self.kind)
            .field("login", &self.login)
            .finish_non_exhaustive()
    }
}

fn entry(host: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, host).map_err(|error| error.to_string())
}

/// Keeps `token` for `host`, replacing any other.
pub fn save(host: &str, token: &StoredToken) -> Result<(), String> {
    let text = serde_json::to_string(token).map_err(|error| error.to_string())?;
    entry(host)?
        .set_password(&text)
        .map_err(|error| format!("couldn't save the sign-in to the keychain: {error}"))
}

/// The token kept for `host`, if any.
pub fn load(host: &str) -> Result<Option<StoredToken>, String> {
    match entry(host)?.get_password() {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|_| "the saved sign-in couldn't be read; sign in again".to_owned()),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(format!("couldn't read the keychain: {error}")),
    }
}

/// Forgets `host`'s token. Nothing kept is fine.
pub fn delete(host: &str) -> Result<(), String> {
    match entry(host)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(format!(
            "couldn't remove the sign-in from the keychain: {error}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_never_prints_the_token() {
        let token = StoredToken {
            token: "ghp_secret_value".to_owned(),
            kind: TokenKind::DeviceFlow,
            login: Some("octocat".to_owned()),
        };
        let shown = format!("{token:?}");
        assert!(!shown.contains("ghp_secret_value"), "{shown}");
        assert!(shown.contains("octocat"), "{shown}");
        assert!(shown.contains("DeviceFlow"), "{shown}");
    }

    #[test]
    fn tokens_round_trip_through_json_with_an_optional_login() {
        let token = StoredToken {
            token: "ghp_abc".to_owned(),
            kind: TokenKind::Personal,
            login: Some("octocat".to_owned()),
        };
        let text = serde_json::to_string(&token).expect("json");
        let back: StoredToken = serde_json::from_str(&text).expect("back");
        assert_eq!(back.token, "ghp_abc");
        assert_eq!(back.kind, TokenKind::Personal);
        assert_eq!(back.login.as_deref(), Some("octocat"));

        let old: StoredToken =
            serde_json::from_str(r#"{"token":"ghp_old","kind":"DeviceFlow"}"#).expect("old");
        assert_eq!(old.kind, TokenKind::DeviceFlow);
        assert_eq!(old.login, None);
    }
}
