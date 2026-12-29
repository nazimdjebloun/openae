//! GitHub for openAE: [`GitHub`], the REST client behind `forge`'s
//! [`Forge`](forge::Forge) trait; sign-in ([`auth`]): the device flow,
//! or a token the user made; and the token kept in the OS keychain
//! ([`token`]), never in a file.
//!
//! A desktop app is a public client: no client secret or private key is in
//! the binary, and no client id either: every user signs in with a personal
//! access token they made, or with the device flow of their own GitHub App
//! (`OPENAE_GITHUB_CLIENT_ID`).

pub mod auth;
mod client;
mod net;
pub mod token;
mod wire;
mod workflow_file;

pub use client::GitHub;

/// The host signed in to when none is chosen.
pub const DEFAULT_HOST: &str = "github.com";

/// The REST API's root for `host`: `api.github.com` for github.com, the
/// Enterprise Server path otherwise.
pub fn api_root(host: &str) -> String {
    if host == DEFAULT_HOST {
        "https://api.github.com".to_owned()
    } else {
        format!("https://{host}/api/v3")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_public_github_api_is_github_com() {
        assert_eq!(api_root("github.com"), "https://api.github.com");
    }

    #[test]
    fn enterprise_hosts_get_their_own_v3_root() {
        assert_eq!(
            api_root("ghe.example.com"),
            "https://ghe.example.com/api/v3"
        );
        // The host is used as given; callers pass it lowercased.
        assert_eq!(
            api_root("github.com-work"),
            "https://github.com-work/api/v3"
        );
    }
}
