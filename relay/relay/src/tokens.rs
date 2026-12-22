//! Relay access tokens: short-lived, signed by the relay, checked without
//! the database. `v1.<claims>.<tag>`, both base64url; the tag is
//! HMAC-SHA256 of `v1.<claims>` under the current signing key (or the one
//! being rotated out). A session's revocation reaches a live connection
//! through the hub; a new connection also checks the session is live.

use serde::{Deserialize, Serialize};

use crate::config::Secret;
use crate::crypto::{b64url, from_b64url, hmac_sha256, hmac_sha256_verify, now};

/// What an access token says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    /// The session.
    pub sid: String,
    /// The GitHub account's id.
    pub uid: u64,
    /// Its login at sign-in.
    pub login: String,
    /// When it runs out, in seconds since 1970.
    pub exp: u64,
}

const PREFIX: &str = "v1.";

/// Signs `claims` with the first key.
pub fn issue(keys: &[Secret], claims: &Claims) -> String {
    let body = b64url(serde_json::to_string(claims).unwrap_or_default().as_bytes());
    let signed = format!("{PREFIX}{body}");
    let key = keys.first().map(Secret::expose).unwrap_or_default();
    let tag = b64url(&hmac_sha256(key, signed.as_bytes()));
    format!("{signed}.{tag}")
}

/// The claims of `token`, if a key signed it and it hasn't run out.
pub fn verify(keys: &[Secret], token: &str) -> Option<Claims> {
    if token.len() > 2048 {
        return None;
    }
    let (signed, tag) = token.rsplit_once('.')?;
    let body = signed.strip_prefix(PREFIX)?;
    let tag = from_b64url(tag)?;
    keys.iter()
        .any(|key| hmac_sha256_verify(key.expose(), signed.as_bytes(), &tag))
        .then_some(())?;
    let claims: Claims = serde_json::from_slice(&from_b64url(body)?).ok()?;
    (claims.exp > now()).then_some(claims)
}
