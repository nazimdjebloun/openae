//! The small HTTP surface the readers share: one GET that keeps error
//! statuses as answers (so each reader can word its own message), over TLS
//! that trusts what the OS trusts.

use std::time::Duration;

use serde_json::Value;

use crate::UsageError;

/// A request's status and body.
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) body: String,
}

/// Sends a GET with `headers` and reads the whole body (at most 1 MiB).
pub(crate) fn get(url: &str, headers: &[(&str, &str)]) -> Result<Answer, UsageError> {
    ask(url, &[], headers)
}

/// As [`get`], with `query` added to `url`.
pub(crate) fn ask(
    url: &str,
    query: &[(&str, &str)],
    headers: &[(&str, &str)],
) -> Result<Answer, UsageError> {
    let agent = agent();
    let mut request = agent.get(url).query_pairs(query.iter().copied());
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut response = request
        .call()
        .map_err(|error| UsageError::Network(format!("Couldn't reach the provider: {error}")))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_string()
        .map_err(|error| UsageError::Unavailable(format!("Couldn't read usage: {error}")))?;
    Ok(Answer { status, body })
}

/// Parses `answer.body` as JSON.
pub(crate) fn json(answer: &Answer) -> Result<Value, UsageError> {
    serde_json::from_str(&answer.body)
        .map_err(|error| UsageError::Unavailable(format!("Unexpected usage answer: {error}")))
}

fn agent() -> ureq::Agent {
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
