//! How a request reaches GitHub: transport, rate limits, and reading answers.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use forge::{CommentKind, Fetched, ForgeError, RateLimit, RemoteRepo};

use serde::de::DeserializeOwned;
use serde_json::json;
use ureq::Body;
use ureq::http::Response;

use crate::api_root;
use crate::net::{self, Failure, Net, Size, Try};
use crate::wire;

use super::{GitHub, LIST_PAGES, MAX_PAGES, PAGE};

/// The rate-limit headers of the last read, kept without a lock; `remaining`
/// is `u32::MAX` until an answer carries them.
pub(super) struct Limits {
    remaining: AtomicU32,
    limit: AtomicU32,
    /// Unix seconds.
    reset: AtomicU64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            remaining: AtomicU32::new(u32::MAX),
            limit: AtomicU32::new(0),
            reset: AtomicU64::new(0),
        }
    }
}

impl Limits {
    pub(super) fn record(&self, response: &Response<Body>) {
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse::<u64>().ok())
        };
        let (Some(remaining), Some(limit), Some(reset)) = (
            header("x-ratelimit-remaining"),
            header("x-ratelimit-limit"),
            header("x-ratelimit-reset"),
        ) else {
            return;
        };
        self.remaining.store(
            u32::try_from(remaining).unwrap_or(u32::MAX - 1),
            Ordering::Relaxed,
        );
        self.limit
            .store(u32::try_from(limit).unwrap_or(u32::MAX), Ordering::Relaxed);
        self.reset.store(reset, Ordering::Relaxed);
    }

    pub(super) fn get(&self) -> Option<RateLimit> {
        let remaining = self.remaining.load(Ordering::Relaxed);
        (remaining != u32::MAX).then(|| RateLimit {
            remaining,
            limit: self.limit.load(Ordering::Relaxed),
            reset: UNIX_EPOCH + Duration::from_secs(self.reset.load(Ordering::Relaxed)),
        })
    }
}

/// A read's answer: the JSON, its ETag, or "not modified".
pub(super) enum Answer<T> {
    Fresh(T, Option<String>),
    NotModified,
}

impl GitHub {
    /// A client for `host` signed in with `token`.
    pub fn new(host: &str, token: String) -> Self {
        Self {
            host: host.to_owned(),
            api: api_root(host),
            token,
            net: Net::new(),
            limits: Limits::default(),
        }
    }

    pub(super) fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        etag: Option<&str>,
    ) -> Result<Answer<T>, ForgeError> {
        self.net.read(path, Size::Answer, |attempt| {
            let mut request = self.asking(attempt, path, "application/vnd.github+json");
            for (key, value) in query {
                request = request.query(*key, value);
            }
            if let Some(etag) = etag {
                request = request.header("If-None-Match", etag);
            }
            let mut response = request.call().map_err(Failure::Net)?;
            self.limits.record(&response);
            read(&mut response)
        })
    }

    /// `attempt`'s GET of `path`, signed in.
    fn asking(
        &self,
        attempt: &Try<'_>,
        path: &str,
        accept: &str,
    ) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        attempt
            .get(&format!("{}{path}", self.api))
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", accept)
            .header("X-GitHub-Api-Version", "2022-11-28")
    }

    pub(super) fn get_fresh<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, ForgeError> {
        match self.get(path, query, None)? {
            Answer::Fresh(value, _) => Ok(value),
            Answer::NotModified => Err(ForgeError::Decode("unexpected 304".to_owned())),
        }
    }

    /// Every page of a list, up to [`MAX_PAGES`].
    pub(super) fn get_all<T: DeserializeOwned>(&self, path: &str) -> Result<Vec<T>, ForgeError> {
        self.get_all_in(path, |rows: Vec<T>| rows)
    }

    /// [`Self::get_all`] for a list that comes inside an object, which
    /// `rows` takes it out of.
    pub(super) fn get_all_in<W: DeserializeOwned, T>(
        &self,
        path: &str,
        rows: fn(W) -> Vec<T>,
    ) -> Result<Vec<T>, ForgeError> {
        let mut all = Vec::new();
        for page in 1..=MAX_PAGES {
            let page = rows(self.get_fresh(path, &paged(&[], page))?);
            let last = page.len() < PAGE;
            all.extend(page);
            if last {
                break;
            }
        }
        Ok(all)
    }

    /// The first [`LIST_PAGES`] pages of a list sorted by last change. Any
    /// change moves its row to the first page, so that page's ETag stands
    /// for them all. The others are read side by side: GitHub takes a second
    /// or two for each.
    pub(super) fn get_recent<T: DeserializeOwned + Send>(
        &self,
        path: &str,
        query: &[(&str, String)],
        etag: Option<&str>,
    ) -> Result<Answer<Vec<T>>, ForgeError> {
        let first: Answer<Vec<T>> = self.get(path, &paged(query, 1), etag)?;
        let Answer::Fresh(mut all, etag) = first else {
            return Ok(Answer::NotModified);
        };
        if all.len() < PAGE {
            return Ok(Answer::Fresh(all, etag));
        }
        let rest: Vec<Result<Vec<T>, ForgeError>> = std::thread::scope(|scope| {
            let reads: Vec<_> = (2..=LIST_PAGES)
                .map(|page| scope.spawn(move || self.get_fresh(path, &paged(query, page))))
                .collect();
            reads
                .into_iter()
                .map(|read| {
                    read.join()
                        .unwrap_or_else(|_| Err(ForgeError::Decode("reading failed".to_owned())))
                })
                .collect()
        });
        for rows in rest {
            all.extend(rows?);
        }
        Ok(Answer::Fresh(all, etag))
    }

    /// A text answer, such as a log or a raw README; `None` on 404.
    pub(super) fn get_text(&self, path: &str, accept: &str) -> Result<Option<String>, ForgeError> {
        match self.get_bytes(path, &[], accept, 64 * 1024 * 1024) {
            // A log holds whatever a job printed, not always clean UTF-8.
            Ok(bytes) => Ok(Some(String::from_utf8(bytes).unwrap_or_else(|error| {
                String::from_utf8_lossy(error.as_bytes()).into_owned()
            }))),
            Err(ForgeError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// An answer as it comes from a whole URL on GitHub's own hosts, such as
    /// a picture in a comment. The caller has already checked the host.
    pub(super) fn get_url_bytes(
        &self,
        url: &str,
        accept: &str,
        limit: u64,
    ) -> Result<Vec<u8>, ForgeError> {
        self.net.read(url, Size::Download, |attempt| {
            let mut response = attempt
                .get(url)
                .header("Authorization", &format!("Bearer {}", self.token))
                .header("Accept", accept)
                .header("X-GitHub-Api-Version", "2022-11-28")
                .call()
                .map_err(Failure::Net)?;
            self.limits.record(&response);
            match response.status().as_u16() {
                200..=299 => net::body(&mut response, limit),
                _ => match read::<serde_json::Value>(&mut response) {
                    Err(error) => Err(error),
                    Ok(_) => Err(ForgeError::Decode("unexpected answer".to_owned()).into()),
                },
            }
        })
    }

    /// An answer as it comes, up to `limit` bytes, such as an artifact or a
    /// file on a branch.
    pub(super) fn get_bytes(
        &self,
        path: &str,
        query: &[(&str, String)],
        accept: &str,
        limit: u64,
    ) -> Result<Vec<u8>, ForgeError> {
        self.net.read(path, Size::Download, |attempt| {
            // Logs and artifacts redirect to a signed storage URL; ureq
            // drops the token on the way, as that host needs none.
            let mut request = self.asking(attempt, path, accept);
            for (key, value) in query {
                request = request.query(*key, value);
            }
            let mut response = request.call().map_err(Failure::Net)?;
            match response.status().as_u16() {
                200..=299 => net::body(&mut response, limit),
                _ => match read::<serde_json::Value>(&mut response) {
                    Err(error) => Err(error),
                    Ok(_) => Err(ForgeError::Decode("unexpected answer".to_owned()).into()),
                },
            }
        })
    }

    /// Sends a write: `method` on `path` with `body` as JSON (or nothing).
    /// The answer's JSON, `Null` when it has none. Sent once: a write that
    /// got no answer may still have gone through.
    pub(super) fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, ForgeError> {
        let url = format!("{}{path}", self.api);
        self.send_to(method, &url, body)
            .inspect_err(|error| unsent(path, error))
    }

    /// [`Self::send`] to a whole URL.
    fn send_to(
        &self,
        method: Method,
        url: &str,
        body: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, ForgeError> {
        let agent = self.net.writes();
        let request = match method {
            Method::Post => agent.post(url),
            Method::Put => agent.put(url),
            Method::Patch => agent.patch(url),
            Method::Delete => agent.delete(url).force_send_body(),
        }
        .header("Authorization", &format!("Bearer {}", self.token))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
        let mut response = match body {
            Some(body) => request.send_json(&body),
            None => request.send_empty(),
        }
        .map_err(|error| failed(Failure::Net(error)))?;
        json_of(&mut response).map_err(failed)
    }

    pub(super) fn send_as<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: serde_json::Value,
    ) -> Result<T, ForgeError> {
        let value = self.send(method, path, Some(body))?;
        serde_json::from_value(value).map_err(|error| ForgeError::Decode(error.to_string()))
    }

    pub(super) fn repo_path(repo: &RemoteRepo) -> String {
        format!("/repos/{}/{}", repo.owner, repo.name)
    }

    fn graphql_url(&self) -> String {
        match self.api.strip_suffix("/v3") {
            Some(root) => format!("{root}/graphql"),
            None => format!("{}/graphql", self.api),
        }
    }

    /// A GraphQL mutation; its `data`, or the first error's message. Sent
    /// once, like any write.
    pub(super) fn graphql(
        &self,
        mutation: &str,
        variables: serde_json::Value,
    ) -> Result<serde_json::Value, ForgeError> {
        let body = json!({ "query": mutation, "variables": variables });
        self.send_to(Method::Post, &self.graphql_url(), Some(body))
            .and_then(Self::graphql_data)
            .inspect_err(|error| unsent("/graphql", error))
    }

    /// A GraphQL query: a read, though it is asked with a POST.
    pub(super) fn graphql_read(
        &self,
        query: &str,
        variables: &serde_json::Value,
    ) -> Result<serde_json::Value, ForgeError> {
        let (url, body) = (
            self.graphql_url(),
            json!({ "query": query, "variables": variables }),
        );
        self.net.read("/graphql", Size::Answer, |attempt| {
            let mut response = attempt
                .post(&url)
                .header("Authorization", &format!("Bearer {}", self.token))
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .send_json(&body)
                .map_err(Failure::Net)?;
            Ok(Self::graphql_data(json_of(&mut response)?)?)
        })
    }

    fn graphql_data(mut answer: serde_json::Value) -> Result<serde_json::Value, ForgeError> {
        if let Some(message) = answer
            .get("errors")
            .and_then(|errors| errors.get(0))
            .and_then(|error| error.get("message"))
            .and_then(|message| message.as_str())
        {
            return Err(ForgeError::Http {
                status: 200,
                message: message.to_owned(),
            });
        }
        Ok(answer
            .get_mut("data")
            .map(serde_json::Value::take)
            .unwrap_or_default())
    }

    /// The GraphQL id of a pull request.
    pub(super) fn pull_node(&self, repo: &RemoteRepo, number: u64) -> Result<String, ForgeError> {
        let pull: serde_json::Value =
            self.get_fresh(&format!("{}/pulls/{number}", Self::repo_path(repo)), &[])?;
        pull.get("node_id")
            .and_then(|id| id.as_str())
            .map(str::to_owned)
            .ok_or_else(|| ForgeError::Decode("pull request without a node id".to_owned()))
    }

    /// Where a comment lives, by kind.
    pub(super) fn comment_path(repo: &RemoteRepo, kind: CommentKind, id: u64) -> String {
        let place = match kind {
            CommentKind::Issue => "issues",
            CommentKind::Review => "pulls",
        };
        format!("{}/{place}/comments/{id}", Self::repo_path(repo))
    }
}

/// `text` percent-encoded for a URL path, keeping `/`.
pub(super) fn encode_path(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                encoded.push(char::from(byte));
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// A write came to nothing, or may have.
fn unsent(path: &str, error: &ForgeError) {
    host::log::warn("github", format_args!("couldn't write {path}: {error}"));
}

/// What went wrong with a write, which isn't sent again. Once a connection
/// was there, no answer doesn't mean that nothing happened.
fn failed(failure: Failure) -> ForgeError {
    match failure {
        Failure::Net(error) if net::may_have_arrived(&error) => ForgeError::Network(format!(
            "{}. It may have gone through all the same: look before trying again",
            net::words(&error)
        )),
        Failure::Net(error) => ForgeError::Network(net::words(&error)),
        Failure::Answer(error) => error,
    }
}

/// A write's answer: its JSON, `Null` when it has none, or the error it is.
fn json_of(response: &mut Response<Body>) -> Result<serde_json::Value, Failure> {
    if !(200..300).contains(&response.status().as_u16()) {
        return match read::<serde_json::Value>(response) {
            Err(error) => Err(error),
            // It was that way already.
            Ok(_) => Ok(serde_json::Value::Null),
        };
    }
    let text = net::body(response, 16 * 1024 * 1024)?;
    if text.trim_ascii().is_empty() {
        return Ok(serde_json::Value::Null);
    }
    parse(&text)
}

fn parse<T: DeserializeOwned>(text: &[u8]) -> Result<T, Failure> {
    serde_json::from_slice(text).map_err(|error| ForgeError::Decode(error.to_string()).into())
}

/// Sorts an answer: JSON, not modified, or the error it means.
fn read<T: DeserializeOwned>(response: &mut Response<Body>) -> Result<Answer<T>, Failure> {
    let status = response.status().as_u16();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let etag = header("etag");
    let remaining = header("x-ratelimit-remaining");
    let reset = header("x-ratelimit-reset")
        .and_then(|reset| reset.parse::<u64>().ok())
        .map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds));
    let retry_after = header("retry-after")
        .and_then(|seconds| seconds.parse::<u64>().ok())
        .map(|seconds| SystemTime::now() + Duration::from_secs(seconds));
    match status {
        200..=299 => {
            let text = net::body(response, 64 * 1024 * 1024)?;
            Ok(Answer::Fresh(parse(&text)?, etag))
        }
        304 => Ok(Answer::NotModified),
        _ => {
            let message = response
                .body_mut()
                .read_json::<wire::Message>()
                .ok()
                .and_then(|message| message.message)
                .unwrap_or_default();
            Err(match status {
                401 => ForgeError::Unauthorized,
                429 => ForgeError::RateLimited {
                    reset: retry_after.or(reset),
                },
                403 if remaining.as_deref() == Some("0") || retry_after.is_some() => {
                    ForgeError::RateLimited {
                        reset: retry_after.or(reset),
                    }
                }
                403 => ForgeError::Forbidden(message),
                404 => ForgeError::NotFound,
                _ => ForgeError::Http { status, message },
            }
            .into())
        }
    }
}

pub(super) fn fetched<T, U: From<T>>(answer: Answer<Vec<T>>) -> Fetched<Vec<U>> {
    match answer {
        Answer::Fresh(rows, etag) => Fetched::Fresh {
            value: rows.into_iter().map(U::from).collect(),
            etag,
        },
        Answer::NotModified => Fetched::NotModified,
    }
}

/// The write verbs.
#[derive(Debug, Clone, Copy)]
pub(super) enum Method {
    Post,
    Put,
    Patch,
    Delete,
}

/// `query` asking for page `page` of a list.
fn paged<'a>(query: &[(&'a str, String)], page: usize) -> Vec<(&'a str, String)> {
    let mut query = query.to_vec();
    query.push(("per_page", PAGE.to_string()));
    query.push(("page", page.to_string()));
    query
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_segments_keep_safe_characters_and_encode_the_rest() {
        assert_eq!(encode_path("src/main.rs"), "src/main.rs");
        assert_eq!(encode_path("a/b-c_d.e~ /?#%"), "a/b-c_d.e~%20/%3F%23%25");
        assert_eq!(encode_path("café"), "caf%C3%A9");
        assert_eq!(encode_path(""), "");
    }

    #[test]
    fn paged_queries_add_the_page_and_per_page() {
        let query = paged(&[("state", "open".to_owned())], 3);
        assert_eq!(
            query,
            [
                ("state", "open".to_owned()),
                ("per_page", "100".to_owned()),
                ("page", "3".to_owned()),
            ]
        );
        let none = paged(&[], 1);
        assert_eq!(none.len(), 2);
        assert_eq!(none[1], ("page", "1".to_owned()));
    }

    #[test]
    fn graphql_data_returns_the_data_field() {
        let data = GitHub::graphql_data(json!({"data": {"x": 1}})).expect("data");
        assert_eq!(data, json!({"x": 1}));
        let missing = GitHub::graphql_data(json!({})).expect("no data");
        assert_eq!(missing, serde_json::Value::Null);
        let null = GitHub::graphql_data(json!({"data": null})).expect("null data");
        assert_eq!(null, serde_json::Value::Null);
    }

    #[test]
    fn graphql_errors_become_http_errors_before_data_is_read() {
        let error = GitHub::graphql_data(json!({
            "errors": [{"message": "Could not resolve"}, {"message": "another"}],
            "data": {"x": 1}
        }))
        .expect_err("error");
        match error {
            ForgeError::Http { status, message } => {
                assert_eq!(status, 200);
                assert_eq!(message, "Could not resolve");
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn github_paths_name_the_repo_and_comment_kind() {
        let repo = RemoteRepo {
            host: "github.com".to_owned(),
            owner: "octo".to_owned(),
            name: "app".to_owned(),
        };
        assert_eq!(GitHub::repo_path(&repo), "/repos/octo/app");
        assert_eq!(
            GitHub::comment_path(&repo, CommentKind::Issue, 12),
            "/repos/octo/app/issues/comments/12"
        );
        assert_eq!(
            GitHub::comment_path(&repo, CommentKind::Review, 34),
            "/repos/octo/app/pulls/comments/34"
        );
    }
}
