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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::hmac_sha256;

    fn secret(bytes: &[u8]) -> Secret {
        Secret::from_bytes(bytes)
    }

    fn signed(key: &[u8], body: &[u8]) -> String {
        let tag = hmac_sha256(key, body);
        format!(
            "sha256={}",
            tag.iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        )
    }

    #[test]
    fn a_valid_signature_under_the_current_secret_is_accepted() {
        let body = br#"{"zen":"keep it logically awesome"}"#;
        let header = signed(b"current-secret", body);
        assert!(verify(&[secret(b"current-secret")], body, &header));
    }

    #[test]
    fn a_valid_signature_under_a_rotating_out_secret_is_accepted() {
        let body = b"payload";
        let header = signed(b"old-secret", body);
        let secrets = [secret(b"new-secret"), secret(b"old-secret")];
        assert!(verify(&secrets, body, &header));
    }

    #[test]
    fn a_wrong_or_changed_body_or_secret_is_rejected() {
        let body = b"payload";
        let header = signed(b"secret", body);
        assert!(!verify(&[secret(b"other-secret")], body, &header));
        assert!(!verify(&[secret(b"secret")], b"payloaD", &header));
        assert!(!verify(&[secret(b"secret")], body, "sha256=00"));
        assert!(!verify(&[], body, &header));
    }

    #[test]
    fn the_header_shape_is_checked() {
        let body = b"payload";
        let good = signed(b"secret", body);
        assert!(verify(&[secret(b"secret")], body, &good));

        let bad_prefix = good.replace("sha256=", "SHA256=");
        assert!(!verify(&[secret(b"secret")], body, &bad_prefix));
        let no_prefix = good.trim_start_matches("sha256=");
        assert!(!verify(&[secret(b"secret")], body, no_prefix));
        let shorter = good.trim_end_matches(|c| c != '0');
        assert!(!verify(&[secret(b"secret")], body, shorter));
        let non_hex = format!("sha256={}", "zz".repeat(32));
        assert!(!verify(&[secret(b"secret")], body, &non_hex));
    }

    #[test]
    fn hex_requires_exactly_32_bytes() {
        assert_eq!(
            from_hex(&"ab".repeat(32)).map(|bytes| bytes.len()),
            Some(32)
        );
        assert_eq!(from_hex(&"ab".repeat(31)), None);
        assert_eq!(from_hex(&"zz".repeat(32)), None);
        assert_eq!(from_hex(&"a".repeat(63)), None);
    }
}
