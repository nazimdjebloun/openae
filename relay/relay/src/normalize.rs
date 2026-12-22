//! A webhook payload, read for the little the relay needs: which repo, and
//! which parts of it to read again. Each event type is read with its own
//! fields; a payload missing them is rejected. Nothing else in the payload
//! (text, code, names) is kept.

use relay_protocol::{MAX_RESOURCES, Resource, is_commit_id};
use serde::Deserialize;
use serde::de::IgnoredAny;

/// What a webhook means for watchers.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Normalized {
    /// The repo it is about, by id.
    pub repo: Option<u64>,
    /// The event's action.
    pub action: Option<String>,
    /// What to read again.
    pub resources: Vec<Resource>,
    /// Access that may have changed.
    pub access: Vec<AccessChange>,
}

/// Access that may have changed: drop kept answers and check again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessChange {
    /// For a repo (a member or the visibility changed).
    Repo(u64),
    /// For an installation (the app was removed or suspended).
    Installation(u64),
    /// For an account (it revoked its authorization of the app).
    User(u64),
}

/// A payload the relay won't take.
#[derive(Debug, thiserror::Error)]
pub enum NormalizeError {
    /// Not JSON, or missing a field the event needs.
    #[error("malformed {event} payload: {reason}")]
    Malformed {
        /// The event.
        event: String,
        /// What's wrong.
        reason: String,
    },
    /// An event type the relay doesn't handle.
    #[error("unhandled event {0}")]
    Unhandled(String),
}

#[derive(Deserialize)]
struct Id {
    id: u64,
}

#[derive(Deserialize)]
struct Number {
    number: u64,
}

#[derive(Deserialize)]
struct Head {
    sha: String,
}

#[derive(Deserialize)]
struct Pull {
    number: u64,
    head: Option<Head>,
}

#[derive(Deserialize)]
struct IssuePayload {
    number: u64,
    pull_request: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct Run {
    id: u64,
    head_sha: String,
    #[serde(default)]
    pull_requests: Vec<Number>,
}

#[derive(Deserialize)]
struct Job {
    run_id: u64,
    head_sha: String,
}

#[derive(Deserialize)]
struct Check {
    head_sha: String,
    #[serde(default)]
    pull_requests: Vec<Number>,
}

#[derive(Deserialize)]
struct Payload {
    action: Option<String>,
    repository: Option<Id>,
    installation: Option<Id>,
    sender: Option<Id>,
    pull_request: Option<Pull>,
    issue: Option<IssuePayload>,
    workflow_run: Option<Run>,
    workflow_job: Option<Job>,
    check_run: Option<Check>,
    check_suite: Option<Check>,
    sha: Option<String>,
    #[serde(default)]
    repositories_removed: Vec<Id>,
    #[serde(default)]
    repositories: Vec<Id>,
}

/// Reads webhook `event`'s `body`.
///
/// # Errors
///
/// [`NormalizeError::Unhandled`] for an event the relay doesn't route;
/// [`NormalizeError::Malformed`] when the payload lacks what the event needs.
pub fn normalize(event: &str, body: &[u8]) -> Result<Normalized, NormalizeError> {
    let malformed = |reason: &str| NormalizeError::Malformed {
        event: event.to_owned(),
        reason: reason.to_owned(),
    };
    let payload: Payload =
        serde_json::from_slice(body).map_err(|error| malformed(&error.to_string()))?;
    let repo = payload.repository.as_ref().map(|repo| repo.id);
    let needs_repo = || repo.ok_or_else(|| malformed("no repository"));
    let mut resources = Vec::new();
    let mut access = Vec::new();
    let checks = |sha: &str| -> Result<Resource, NormalizeError> {
        if is_commit_id(sha) {
            Ok(Resource::Checks {
                sha: sha.to_owned(),
            })
        } else {
            Err(malformed("bad commit id"))
        }
    };
    match event {
        "push" => {
            needs_repo()?;
            resources.extend([Resource::PullRequests, Resource::Runs]);
        }
        "create" | "delete" => {
            needs_repo()?;
            resources.push(Resource::PullRequests);
        }
        "pull_request" => {
            needs_repo()?;
            let pull = payload
                .pull_request
                .as_ref()
                .ok_or_else(|| malformed("no pull_request"))?;
            resources.extend([
                Resource::PullRequests,
                Resource::PullRequest {
                    number: pull.number,
                },
            ]);
            if let Some(head) = &pull.head
                && payload.action.as_deref() == Some("synchronize")
            {
                resources.push(checks(&head.sha)?);
            }
        }
        "pull_request_review" | "pull_request_review_comment" | "pull_request_review_thread" => {
            needs_repo()?;
            let pull = payload
                .pull_request
                .as_ref()
                .ok_or_else(|| malformed("no pull_request"))?;
            resources.push(Resource::PullRequest {
                number: pull.number,
            });
        }
        "issues" => {
            needs_repo()?;
            let issue = payload
                .issue
                .as_ref()
                .ok_or_else(|| malformed("no issue"))?;
            resources.extend([
                Resource::Issues,
                Resource::Issue {
                    number: issue.number,
                },
            ]);
        }
        "issue_comment" => {
            needs_repo()?;
            let issue = payload
                .issue
                .as_ref()
                .ok_or_else(|| malformed("no issue"))?;
            // GitHub sends a pull request's conversation as issue comments.
            if issue.pull_request.is_some() {
                resources.extend([
                    Resource::PullRequests,
                    Resource::PullRequest {
                        number: issue.number,
                    },
                ]);
            } else {
                resources.extend([
                    Resource::Issues,
                    Resource::Issue {
                        number: issue.number,
                    },
                ]);
            }
        }
        "workflow_run" => {
            needs_repo()?;
            let run = payload
                .workflow_run
                .as_ref()
                .ok_or_else(|| malformed("no workflow_run"))?;
            resources.extend([Resource::Runs, Resource::Run { id: run.id }]);
            resources.push(checks(&run.head_sha)?);
            resources.extend(run.pull_requests.iter().map(|pull| Resource::PullRequest {
                number: pull.number,
            }));
        }
        "workflow_job" => {
            needs_repo()?;
            let job = payload
                .workflow_job
                .as_ref()
                .ok_or_else(|| malformed("no workflow_job"))?;
            resources.extend([Resource::Runs, Resource::Run { id: job.run_id }]);
            resources.push(checks(&job.head_sha)?);
        }
        "check_run" | "check_suite" => {
            needs_repo()?;
            let check = if event == "check_run" {
                payload.check_run.as_ref()
            } else {
                payload.check_suite.as_ref()
            }
            .ok_or_else(|| malformed("no check"))?;
            resources.push(checks(&check.head_sha)?);
            resources.extend(
                check
                    .pull_requests
                    .iter()
                    .map(|pull| Resource::PullRequest {
                        number: pull.number,
                    }),
            );
        }
        "status" => {
            needs_repo()?;
            let sha = payload.sha.as_deref().ok_or_else(|| malformed("no sha"))?;
            resources.push(checks(sha)?);
        }
        "repository" => {
            let repo = needs_repo()?;
            resources.push(Resource::Repository);
            if matches!(
                payload.action.as_deref(),
                Some("privatized" | "publicized" | "deleted" | "transferred" | "archived")
            ) {
                access.push(AccessChange::Repo(repo));
            }
        }
        "member" | "team_add" => {
            let repo = needs_repo()?;
            access.push(AccessChange::Repo(repo));
        }
        "installation" => {
            let installation = payload
                .installation
                .as_ref()
                .ok_or_else(|| malformed("no installation"))?;
            if matches!(payload.action.as_deref(), Some("deleted" | "suspend")) {
                access.push(AccessChange::Installation(installation.id));
                access.extend(
                    payload
                        .repositories
                        .iter()
                        .map(|repo| AccessChange::Repo(repo.id)),
                );
            }
        }
        "installation_repositories" => {
            let installation = payload
                .installation
                .as_ref()
                .ok_or_else(|| malformed("no installation"))?;
            access.push(AccessChange::Installation(installation.id));
            access.extend(
                payload
                    .repositories_removed
                    .iter()
                    .map(|repo| AccessChange::Repo(repo.id)),
            );
        }
        "github_app_authorization" => {
            let sender = payload
                .sender
                .as_ref()
                .ok_or_else(|| malformed("no sender"))?;
            if payload.action.as_deref() == Some("revoked") {
                access.push(AccessChange::User(sender.id));
            }
        }
        other => return Err(NormalizeError::Unhandled(other.to_owned())),
    }
    resources.dedup();
    if resources.len() > MAX_RESOURCES {
        resources = vec![Resource::Everything];
    }
    Ok(Normalized {
        repo,
        action: payload.action,
        resources,
        access,
    })
}
