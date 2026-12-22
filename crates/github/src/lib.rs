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
pub mod token;
mod wire;
mod workflow_file;

pub use client::GitHub;

/// An HTTP client for GitHub: answers of any status come back as answers.
/// TLS is rustls (aws-lc-rs), trusting what the OS trusts.
pub(crate) fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(std::time::Duration::from_secs(30)))
        // Opening a pull request or a CI run asks for seven or more reads
        // at once. The defaults (3 idle connections per host, kept 15 s)
        // throw most of those connections away, so the next burst pays
        // fresh TLS handshakes. Keep a burst's worth warm for a minute,
        // past a poll interval.
        .max_idle_connections(16)
        .max_idle_connections_per_host(8)
        .max_idle_age(std::time::Duration::from_secs(60))
        .user_agent("openAE")
        .tls_config(tls)
        .build()
        .into()
}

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
