//! GitHub's webhook signature: `X-Hub-Signature-256: sha256=<hex>`, the
//! HMAC-SHA256 of the exact raw body under the webhook secret.

use crate::config::Secret;
use crate::crypto::hmac_sha256_verify;

/// `header` signs `body` under one of `secrets` (the current one, or one
/// being rotated out). The comparison is constant time.
pub fn verify(secrets: &[Secret], body: &[u8], header: &str) -> bool {
    let Some(hex) = header.strip_prefix("sha256=") else {
        return false;
    };
    let Some(tag) = from_hex(hex) else {
        return false;
    };
    secrets
        .iter()
        .any(|secret| hmac_sha256_verify(secret.expose(), body, &tag))
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if text.len() != 64 {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}
