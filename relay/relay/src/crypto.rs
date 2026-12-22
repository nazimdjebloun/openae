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
