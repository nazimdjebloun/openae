//! The few crypto pieces the relay needs, all from aws-lc-rs.

use aws_lc_rs::{
    constant_time, digest, hmac, rand::SecureRandom as _, rand::SystemRandom, signature,
};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};

/// `bytes` as unpadded base64url.
pub fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Unpadded base64url back to bytes.
pub fn from_b64url(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}

/// `count` random bytes as base64url: tokens, codes, ids.
///
/// # Errors
///
/// When the OS has no randomness to give, which ends the request.
pub fn random_token(count: usize) -> Result<String, CryptoError> {
    let mut bytes = vec![0u8; count];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| CryptoError::Random)?;
    Ok(b64url(&bytes))
}

/// A random number, for ping nonces.
pub fn random_u64() -> u64 {
    let mut bytes = [0u8; 8];
    // A failed fill leaves zeros: a nonce only has to differ now and then.
    SystemRandom::new().fill(&mut bytes).ok();
    u64::from_le_bytes(bytes)
}

/// SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> Vec<u8> {
    digest::digest(&digest::SHA256, bytes).as_ref().to_vec()
}

/// HMAC-SHA256 of `message` under `key`.
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), message)
        .as_ref()
        .to_vec()
}

/// `tag` is `message`'s HMAC-SHA256 under `key`, compared in constant time.
pub fn hmac_sha256_verify(key: &[u8], message: &[u8], tag: &[u8]) -> bool {
    hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, key), message, tag).is_ok()
}

/// `a == b`, in time that depends only on the lengths.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    constant_time::verify_slices_are_equal(a, b).is_ok()
}

/// The PKCE S256 challenge of `verifier`.
pub fn pkce_challenge(verifier: &str) -> String {
    b64url(&sha256(verifier.as_bytes()))
}

/// The GitHub App's key, for RS256 JWTs.
pub struct AppKey(signature::RsaKeyPair);

impl AppKey {
    /// Reads a PEM private key: PKCS#1 (`RSA PRIVATE KEY`, as GitHub hands
    /// them out) or PKCS#8 (`PRIVATE KEY`).
    ///
    /// # Errors
    ///
    /// [`CryptoError::Key`] when it isn't an RSA key in either form.
    pub fn from_pem(pem: &str) -> Result<Self, CryptoError> {
        let body: String = pem
            .lines()
            .filter(|line| !line.starts_with("-----"))
            .map(str::trim)
            .collect();
        let der = STANDARD.decode(body).map_err(|_| CryptoError::Key)?;
        let pair = if pem.contains("BEGIN RSA PRIVATE KEY") {
            signature::RsaKeyPair::from_der(&der)
        } else {
            signature::RsaKeyPair::from_pkcs8(&der)
        }
        .map_err(|_| CryptoError::Key)?;
        Ok(Self(pair))
    }

    /// An RS256 JWT for GitHub: issued a minute ago (clock drift), valid for
    /// nine minutes (GitHub allows ten).
    ///
    /// # Errors
    ///
    /// [`CryptoError::Sign`] if signing fails.
    pub fn jwt(&self, app_id: u64, now: u64) -> Result<String, CryptoError> {
        let header = b64url(br#"{"alg":"RS256","typ":"JWT"}"#);
        let claims = b64url(
            serde_json::json!({
                "iat": now.saturating_sub(60),
                "exp": now + 9 * 60,
                "iss": app_id.to_string(),
            })
            .to_string()
            .as_bytes(),
        );
        let message = format!("{header}.{claims}");
        let mut signed = vec![0u8; self.0.public_modulus_len()];
        self.0
            .sign(
                &signature::RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                message.as_bytes(),
                &mut signed,
            )
            .map_err(|_| CryptoError::Sign)?;
        Ok(format!("{message}.{}", b64url(&signed)))
    }
}

/// A crypto step that failed.
#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    /// No randomness.
    #[error("the system has no randomness to give")]
    Random,
    /// The app key can't be read.
    #[error("the GitHub App private key isn't an RSA key in PEM")]
    Key,
    /// Signing failed.
    #[error("couldn't sign")]
    Sign,
}

/// Seconds since 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn base64url_round_trips_and_stays_unpadded() {
        for bytes in [&b""[..], b"a", b"ab", b"abc", &[0, 255, 17, 254][..]] {
            let text = b64url(bytes);
            assert!(!text.contains('='), "{text}");
            assert!(!text.contains('+') && !text.contains('/'), "{text}");
            assert_eq!(from_b64url(&text).as_deref(), Some(bytes));
        }
        assert_eq!(from_b64url("not*base64"), None);
    }

    #[test]
    fn sha256_matches_the_standard_vector() {
        // FIPS 180-2 test vector for "abc".
        let digest = sha256(b"abc");
        assert_eq!(
            hex(&digest),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            b64url(&digest),
            "ungWv48Bz-pBQUDeXa4iI7ADYaOWF3qctBD_YfIAFa0"
        );
        assert_eq!(sha256(b"").len(), 32);
    }

    #[test]
    fn hmac_matches_rfc_4231_and_verifies() {
        // RFC 4231, test case 2.
        let tag = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex(&tag),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert!(hmac_sha256_verify(
            b"Jefe",
            b"what do ya want for nothing?",
            &tag
        ));
        assert!(!hmac_sha256_verify(
            b"Jefe",
            b"what do ya want for nothing?",
            b"short"
        ));
        assert!(!hmac_sha256_verify(
            b"other",
            b"what do ya want for nothing?",
            &tag
        ));
        let mut altered = tag.clone();
        altered[0] ^= 1;
        assert!(!hmac_sha256_verify(
            b"Jefe",
            b"what do ya want for nothing?",
            &altered
        ));
    }

    #[test]
    fn pkce_challenge_matches_rfc_7636() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn random_tokens_differ_and_keep_their_length() {
        let one = random_token(32).expect("randomness");
        let two = random_token(32).expect("randomness");
        assert_ne!(one, two);
        assert_eq!(from_b64url(&one).map(|bytes| bytes.len()), Some(32));
    }

    #[test]
    fn an_unreadable_key_is_refused() {
        assert!(AppKey::from_pem("not a pem").is_err());
        assert!(
            AppKey::from_pem("-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----")
                .is_err()
        );
    }
}
