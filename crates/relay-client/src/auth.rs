//! Signing in to the relay through the browser, as a native app does with
//! OAuth (RFC 8252 with PKCE): openAE listens on a loopback port, the browser
//! goes through the relay to GitHub and comes back to that port with a
//! one-time grant, and openAE swaps the grant (with its PKCE verifier) for
//! relay tokens. No GitHub token is involved on openAE's side.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use aws_lc_rs::digest;
use aws_lc_rs::rand::{SecureRandom as _, SystemRandom};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use relay_protocol::{ErrorBody, RefreshRequest, TokenRequest, TokenResponse};

use crate::RelayError;

fn random(count: usize) -> Result<String, RelayError> {
    let mut bytes = vec![0u8; count];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| RelayError::Network("no randomness".to_owned()))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub(crate) fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent("openAE")
        .tls_config(tls)
        .build()
        .into()
}

/// A sign-in waiting for the browser.
pub struct PendingSignIn {
    listener: TcpListener,
    relay: String,
    verifier: String,
    state: String,
    /// Open this in the browser.
    pub url: String,
}

impl std::fmt::Debug for PendingSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingSignIn")
            .field("relay", &self.relay)
            .finish_non_exhaustive()
    }
}

/// Starts signing in to `relay` (its base URL): listens on a loopback port
/// and makes the URL to open in the browser.
///
/// # Errors
///
/// [`RelayError::Network`] when no loopback port can be had.
pub fn begin_sign_in(relay: &str) -> Result<PendingSignIn, RelayError> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| RelayError::Network(error.to_string()))?;
    let port = listener
        .local_addr()
        .map_err(|error| RelayError::Network(error.to_string()))?
        .port();
    let verifier = random(32)?;
    let state = random(24)?;
    let challenge =
        URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, verifier.as_bytes()).as_ref());
    let relay = relay.trim_end_matches('/').to_owned();
    let url = format!("{relay}/v1/auth/start?port={port}&challenge={challenge}&state={state}");
    Ok(PendingSignIn {
        listener,
        relay,
        verifier,
        state,
        url,
    })
}

impl PendingSignIn {
    /// Waits (blocking) for the browser to come back, then swaps the grant.
    /// Gives up after `timeout`, or when `cancel` is set.
    ///
    /// # Errors
    ///
    /// [`RelayError::Cancelled`], [`RelayError::Denied`] when the user
    /// turned it down, or a network or relay error.
    pub fn finish(
        self,
        cancel: &AtomicBool,
        timeout: Duration,
    ) -> Result<TokenResponse, RelayError> {
        self.listener
            .set_nonblocking(true)
            .map_err(|error| RelayError::Network(error.to_string()))?;
        let until = Instant::now() + timeout;
        loop {
            if cancel.load(Ordering::Relaxed) || Instant::now() > until {
                return Err(RelayError::Cancelled);
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(answer) = self.answer(stream)? {
                        return answer;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(error) => return Err(RelayError::Network(error.to_string())),
            }
        }
    }

    /// Reads one request: `None` for one that isn't the callback (such as a
    /// favicon), else the outcome.
    #[allow(clippy::type_complexity)]
    fn answer(
        &self,
        mut stream: TcpStream,
    ) -> Result<Option<Result<TokenResponse, RelayError>>, RelayError> {
        stream.set_nonblocking(false).ok();
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
        let mut line = String::new();
        BufReader::new((&stream).take(8 * 1024))
            .read_line(&mut line)
            .map_err(|error| RelayError::Network(error.to_string()))?;
        let target = line.split_whitespace().nth(1).unwrap_or_default();
        let Some(query) = target.strip_prefix("/callback?") else {
            reply(&mut stream, "404 Not Found", "Not here.");
            return Ok(None);
        };
        let field = |name: &str| {
            query.split('&').find_map(|pair| {
                let (key, value) = pair.split_once('=')?;
                (key == name).then(|| decode(value))
            })
        };
        if field("state").as_deref() != Some(self.state.as_str()) {
            reply(
                &mut stream,
                "400 Bad Request",
                "This sign-in doesn't match. Start again from openAE.",
            );
            return Ok(Some(Err(RelayError::Denied)));
        }
        if field("error").is_some() {
            reply(
                &mut stream,
                "200 OK",
                "Live updates weren't turned on. You can close this tab.",
            );
            return Ok(Some(Err(RelayError::Denied)));
        }
        let Some(grant) = field("code") else {
            reply(
                &mut stream,
                "400 Bad Request",
                "No sign-in code came back. Start again from openAE.",
            );
            return Ok(Some(Err(RelayError::Denied)));
        };
        let tokens = swap_grant(&self.relay, &grant, &self.verifier);
        match &tokens {
            Ok(_) => reply(
                &mut stream,
                "200 OK",
                "openAE's live updates are on. You can close this tab.",
            ),
            Err(_) => reply(
                &mut stream,
                "200 OK",
                "openAE couldn't finish signing in. Try again from openAE.",
            ),
        }
        Ok(Some(tokens))
    }
}

fn reply(stream: &mut TcpStream, status: &str, text: &str) {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>openAE</title>\
         <body style=\"font:15px system-ui;margin:3em\"><p>{text}</p></body>"
    );
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
        body.len()
    );
    // The browser may have gone; nothing to do about it.
    stream.write_all(response.as_bytes()).ok();
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'%' => {
                let hex = text
                    .get(at + 1..at + 3)
                    .and_then(|hex| u8::from_str_radix(hex, 16).ok());
                if let Some(byte) = hex {
                    out.push(byte);
                    at += 3;
                } else {
                    out.push(b'%');
                    at += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                at += 1;
            }
            byte => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn post<T: serde::Serialize>(
    relay: &str,
    path: &str,
    body: &T,
) -> Result<ureq::http::Response<ureq::Body>, RelayError> {
    agent()
        .post(&format!("{relay}{path}"))
        .header("Accept", "application/json")
        .send_json(body)
        .map_err(|error| RelayError::Network(error.to_string()))
}

fn tokens(mut response: ureq::http::Response<ureq::Body>) -> Result<TokenResponse, RelayError> {
    let status = response.status().as_u16();
    match status {
        200 => response
            .body_mut()
            .read_json()
            .map_err(|error| RelayError::Relay(error.to_string())),
        400 | 401 => Err(RelayError::SignInNeeded),
        _ => {
            let message = response
                .body_mut()
                .read_json::<ErrorBody>()
                .map(|body| body.message)
                .unwrap_or_default();
            Err(RelayError::Relay(format!("{status} {message}")))
        }
    }
}

fn swap_grant(relay: &str, grant: &str, verifier: &str) -> Result<TokenResponse, RelayError> {
    tokens(post(
        relay,
        "/v1/auth/token",
        &TokenRequest {
            grant: grant.to_owned(),
            verifier: verifier.to_owned(),
        },
    )?)
}

/// Swaps `refresh_token` for a new pair (the old one stops working).
///
/// # Errors
///
/// [`RelayError::SignInNeeded`] when the relay turns it down; a network or
/// relay error otherwise.
pub fn refresh(relay: &str, refresh_token: &str) -> Result<TokenResponse, RelayError> {
    tokens(post(
        relay,
        "/v1/auth/refresh",
        &RefreshRequest {
            refresh_token: refresh_token.to_owned(),
        },
    )?)
}

/// Ends the session `refresh_token` belongs to.
///
/// # Errors
///
/// A network error.
pub fn revoke(relay: &str, refresh_token: &str) -> Result<(), RelayError> {
    post(
        relay,
        "/v1/auth/revoke",
        &RefreshRequest {
            refresh_token: refresh_token.to_owned(),
        },
    )
    .map(drop)
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::digest;

    use super::*;

    #[test]
    fn percent_decoding_restores_query_values() {
        assert_eq!(decode("plain"), "plain");
        assert_eq!(decode("two%20words"), "two words");
        assert_eq!(decode("a+b"), "a b");
        assert_eq!(decode("a%2Bb"), "a+b");
        assert_eq!(decode("caf%C3%A9"), "café");
        // Malformed escapes are kept as written rather than dropped.
        assert_eq!(decode("100%zz"), "100%zz");
        assert_eq!(decode("a%"), "a%");
        assert_eq!(decode("a%2"), "a%2");
    }

    #[test]
    fn sign_in_starts_with_a_pkce_challenge_and_its_own_port() {
        let pending = begin_sign_in("https://relay.example.com/").expect("pending");
        let port = pending.listener.local_addr().expect("local address").port();
        let prefix = format!("https://relay.example.com/v1/auth/start?port={port}&challenge=");
        assert!(pending.url.starts_with(&prefix), "{}", pending.url);
        let challenge = pending.url[prefix.len()..]
            .split('&')
            .next()
            .expect("challenge");
        let expected =
            URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, pending.verifier.as_bytes()));
        assert_eq!(challenge, expected);
        assert!(pending.url.ends_with(&format!("&state={}", pending.state)));
        assert!(!pending.verifier.is_empty());
        assert!(!pending.state.is_empty());
    }

    #[test]
    fn each_sign_in_gets_fresh_secrets() {
        let one = begin_sign_in("https://relay.example.com").expect("pending");
        let two = begin_sign_in("https://relay.example.com").expect("pending");
        assert_ne!(one.verifier, two.verifier);
        assert_ne!(one.state, two.state);
    }

    #[test]
    fn a_cancelled_sign_in_stops() {
        let pending = begin_sign_in("https://relay.invalid").expect("pending");
        let cancel = AtomicBool::new(true);
        let result = pending.finish(&cancel, Duration::from_secs(1));
        assert!(matches!(result, Err(RelayError::Cancelled)), "{result:?}");
        assert!(cancel.load(Ordering::Relaxed));
    }

    /// Sends one request to the listener and lets `pending` answer it.
    fn exchange(
        pending: &PendingSignIn,
        target: &str,
    ) -> (
        Result<Option<Result<TokenResponse, RelayError>>, RelayError>,
        String,
    ) {
        let mut client =
            TcpStream::connect(pending.listener.local_addr().expect("address")).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        write!(client, "GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").expect("request");
        let (stream, _) = pending.listener.accept().expect("accept");
        let result = pending.answer(stream);
        let mut response = String::new();
        client.read_to_string(&mut response).expect("response");
        (result, response)
    }

    #[test]
    fn requests_that_are_not_the_callback_get_a_not_found() {
        let pending = begin_sign_in("https://relay.invalid").expect("pending");
        let (result, response) = exchange(&pending, "/favicon.ico");
        assert!(result.expect("answer").is_none());
        assert!(response.starts_with("HTTP/1.1 404 Not Found"), "{response}");
    }

    #[test]
    fn a_mismatched_state_is_denied_before_any_network_call() {
        let pending = begin_sign_in("https://relay.invalid").expect("pending");
        let (result, response) = exchange(&pending, "/callback?state=wrong&code=abc");
        assert!(
            matches!(result, Ok(Some(Err(RelayError::Denied)))),
            "{result:?}"
        );
        assert!(
            response.starts_with("HTTP/1.1 400 Bad Request"),
            "{response}"
        );
    }

    #[test]
    fn a_callback_without_a_code_is_denied() {
        let pending = begin_sign_in("https://relay.invalid").expect("pending");
        let target = format!("/callback?state={}", pending.state);
        let (result, response) = exchange(&pending, &target);
        assert!(
            matches!(result, Ok(Some(Err(RelayError::Denied)))),
            "{result:?}"
        );
        assert!(
            response.starts_with("HTTP/1.1 400 Bad Request"),
            "{response}"
        );
    }

    #[test]
    fn a_declined_callback_is_denied_with_a_friendly_page() {
        let pending = begin_sign_in("https://relay.invalid").expect("pending");
        let target = format!("/callback?state={}&error=access_denied", pending.state);
        let (result, response) = exchange(&pending, &target);
        assert!(
            matches!(result, Ok(Some(Err(RelayError::Denied)))),
            "{result:?}"
        );
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(
            response.contains("Live updates weren't turned on"),
            "{response}"
        );
    }
}
