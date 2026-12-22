//! How a request reaches GitHub: transport, rate limits, and reading answers.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use forge::{CommentKind, Fetched, ForgeError, RateLimit, RemoteRepo};

use serde::de::DeserializeOwned;
use serde_json::json;
use ureq::Body;
use ureq::http::Response;

use crate::api_root;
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
        let agent = crate::agent();
        Self {
            host: host.to_owned(),
            api: api_root(host),
            token,
            agent,
            limits: Limits::default(),
        }
    }

    pub(super) fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        etag: Option<&str>,
    ) -> Result<Answer<T>, ForgeError> {
        let url = format!("{}{path}", self.api);
        let mut request = self
            .agent
            .get(&url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        for (key, value) in query {
            request = request.query(*key, value);
        }
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let response = request
            .call()
            .map_err(|error| ForgeError::Network(error.to_string()))?;
        self.limits.record(&response);
        read(response)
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
        let url = format!("{}{path}", self.api);
        // Logs redirect to a signed storage URL; ureq drops the token on
        // the way, as that host needs none.
        let mut response = self
            .agent
            .get(&url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", accept)
            .header("X-GitHub-Api-Version", "2022-11-28")
            .call()
            .map_err(|error| ForgeError::Network(error.to_string()))?;
        match response.status().as_u16() {
            200..=299 => response
                .body_mut()
                .with_config()
                .limit(64 * 1024 * 1024)
                .read_to_string()
                .map(Some)
                .map_err(|error| ForgeError::Decode(error.to_string())),
            404 => Ok(None),
            _ => match read::<serde_json::Value>(response) {
                Err(error) => Err(error),
                Ok(_) => Err(ForgeError::Decode("unexpected answer".to_owned())),
            },
        }
    }

    /// Sends a write: `method` on `path` with `body` as JSON (or nothing).
    /// The answer's JSON, `Null` when it has none.
    pub(super) fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, ForgeError> {
        let url = format!("{}{path}", self.api);
        self.send_to(method, &url, body)
    }

    /// [`Self::send`] to a whole URL.
    pub(super) fn send_to(
        &self,
        method: Method,
        url: &str,
        body: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, ForgeError> {
        let request = match method {
            Method::Post => self.agent.post(url),
            Method::Put => self.agent.put(url),
            Method::Patch => self.agent.patch(url),
            Method::Delete => self.agent.delete(url).force_send_body(),
        }
        .header("Authorization", &format!("Bearer {}", self.token))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
        let mut response = match body {
            Some(body) => request.send_json(&body),
            None => request.send_empty(),
        }
        .map_err(|error| ForgeError::Network(error.to_string()))?;
        if !(200..300).contains(&response.status().as_u16()) {
            return match read::<serde_json::Value>(response) {
                Err(error) => Err(error),
                Ok(_) => Err(ForgeError::Decode("unexpected answer".to_owned())),
            };
        }
        let text = response
            .body_mut()
            .with_config()
            .limit(16 * 1024 * 1024)
            .read_to_string()
            .map_err(|error| ForgeError::Decode(error.to_string()))?;
        if text.trim().is_empty() {
            return Ok(serde_json::Value::Null);
        }
        serde_json::from_str(&text).map_err(|error| ForgeError::Decode(error.to_string()))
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

    /// A GraphQL call; its `data`, or the first error's message.
    pub(super) fn graphql(
        &self,
        query: &str,
        variables: serde_json::Value,
    ) -> Result<serde_json::Value, ForgeError> {
        let url = match self.api.strip_suffix("/v3") {
            Some(root) => format!("{root}/graphql"),
            None => format!("{}/graphql", self.api),
        };
        let mut answer = self.send_to(
            Method::Post,
            &url,
            Some(json!({ "query": query, "variables": variables })),
        )?;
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

/// Sorts an answer: JSON, not modified, or the error it means.
pub(super) fn read<T: DeserializeOwned>(
    mut response: Response<Body>,
) -> Result<Answer<T>, ForgeError> {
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
            let value = response
                .body_mut()
                .with_config()
                .limit(64 * 1024 * 1024)
                .read_json::<T>()
                .map_err(|error| ForgeError::Decode(error.to_string()))?;
            Ok(Answer::Fresh(value, etag))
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
            })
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
