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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn normalize_value(event: &str, body: serde_json::Value) -> Result<Normalized, NormalizeError> {
        normalize(event, &serde_json::to_vec(&body).expect("json"))
    }

    fn sha() -> String {
        "a".repeat(40)
    }

    #[test]
    fn unhandled_events_are_refused() {
        let error = normalize("ping", b"{}").expect_err("unhandled");
        assert!(
            matches!(error, NormalizeError::Unhandled(ref event) if event == "ping"),
            "{error}"
        );
    }

    #[test]
    fn malformed_or_incomplete_payloads_are_refused() {
        let error = normalize("push", b"not json").expect_err("malformed");
        assert!(matches!(error, NormalizeError::Malformed { ref event, .. } if event == "push"));

        let error = normalize_value("push", json!({})).expect_err("no repo");
        assert!(
            matches!(error, NormalizeError::Malformed { ref event, ref reason } if event == "push" && reason == "no repository"),
            "{error}"
        );

        let error = normalize_value("pull_request", json!({"repository": {"id": 1}}))
            .expect_err("no pull request");
        assert!(
            matches!(error, NormalizeError::Malformed { ref reason, .. } if reason == "no pull_request")
        );
    }

    #[test]
    fn a_push_reads_pull_requests_and_runs() {
        let out = normalize_value("push", json!({"repository": {"id": 10}})).expect("normalized");
        assert_eq!(out.repo, Some(10));
        assert_eq!(out.resources, [Resource::PullRequests, Resource::Runs]);
        assert!(out.access.is_empty());
    }

    #[test]
    fn create_and_delete_only_read_pull_requests() {
        for event in ["create", "delete"] {
            let out =
                normalize_value(event, json!({"repository": {"id": 10}})).expect("normalized");
            assert_eq!(out.resources, [Resource::PullRequests], "{event}");
        }
    }

    #[test]
    fn a_synchronized_pull_request_reads_both_the_list_and_its_checks() {
        let out = normalize_value(
            "pull_request",
            json!({
                "action": "synchronize",
                "repository": {"id": 10},
                "pull_request": {"number": 3, "head": {"sha": sha()}},
            }),
        )
        .expect("normalized");
        assert_eq!(out.action.as_deref(), Some("synchronize"));
        assert_eq!(
            out.resources,
            [
                Resource::PullRequests,
                Resource::PullRequest { number: 3 },
                Resource::Checks { sha: sha() },
            ]
        );
    }

    #[test]
    fn an_unsynchronized_pull_request_needs_no_checks() {
        let out = normalize_value(
            "pull_request",
            json!({
                "action": "opened",
                "repository": {"id": 10},
                "pull_request": {"number": 3, "head": {"sha": sha()}},
            }),
        )
        .expect("normalized");
        assert_eq!(
            out.resources,
            [Resource::PullRequests, Resource::PullRequest { number: 3 }]
        );
    }

    #[test]
    fn a_bad_commit_id_in_a_webhook_is_refused() {
        let error = normalize_value(
            "pull_request",
            json!({
                "action": "synchronize",
                "repository": {"id": 10},
                "pull_request": {"number": 3, "head": {"sha": "not-a-sha"}},
            }),
        )
        .expect_err("bad sha");
        assert!(
            matches!(error, NormalizeError::Malformed { ref reason, .. } if reason == "bad commit id")
        );
    }

    #[test]
    fn review_events_read_the_pull_request() {
        for event in [
            "pull_request_review",
            "pull_request_review_comment",
            "pull_request_review_thread",
        ] {
            let out = normalize_value(
                event,
                json!({"repository": {"id": 10}, "pull_request": {"number": 7}}),
            )
            .expect("normalized");
            assert_eq!(
                out.resources,
                [Resource::PullRequest { number: 7 }],
                "{event}"
            );
        }
    }

    #[test]
    fn issues_read_the_list_and_the_issue() {
        let out = normalize_value(
            "issues",
            json!({"repository": {"id": 10}, "issue": {"number": 5}}),
        )
        .expect("normalized");
        assert_eq!(
            out.resources,
            [Resource::Issues, Resource::Issue { number: 5 }]
        );

        let error =
            normalize_value("issues", json!({"repository": {"id": 10}})).expect_err("no issue");
        assert!(
            matches!(error, NormalizeError::Malformed { ref reason, .. } if reason == "no issue")
        );
    }

    #[test]
    fn issue_comments_tell_pull_requests_from_issues() {
        let pull = normalize_value(
            "issue_comment",
            json!({
                "repository": {"id": 10},
                "issue": {"number": 8, "pull_request": {}},
            }),
        )
        .expect("normalized");
        assert_eq!(
            pull.resources,
            [Resource::PullRequests, Resource::PullRequest { number: 8 }]
        );

        let issue = normalize_value(
            "issue_comment",
            json!({
                "repository": {"id": 10},
                "issue": {"number": 8, "pull_request": null},
            }),
        )
        .expect("normalized");
        assert_eq!(
            issue.resources,
            [Resource::Issues, Resource::Issue { number: 8 }]
        );
    }

    #[test]
    fn workflow_runs_read_the_run_its_checks_and_its_pull_requests() {
        let out = normalize_value(
            "workflow_run",
            json!({
                "repository": {"id": 10},
                "workflow_run": {
                    "id": 55,
                    "head_sha": sha(),
                    "pull_requests": [{"number": 3}, {"number": 3}, {"number": 4}],
                },
            }),
        )
        .expect("normalized");
        assert_eq!(
            out.resources,
            [
                Resource::Runs,
                Resource::Run { id: 55 },
                Resource::Checks { sha: sha() },
                Resource::PullRequest { number: 3 },
                Resource::PullRequest { number: 4 },
            ]
        );
    }

    #[test]
    fn workflow_jobs_read_the_run_and_its_checks() {
        let out = normalize_value(
            "workflow_job",
            json!({
                "repository": {"id": 10},
                "workflow_job": {"run_id": 55, "head_sha": sha()},
            }),
        )
        .expect("normalized");
        assert_eq!(
            out.resources,
            [
                Resource::Runs,
                Resource::Run { id: 55 },
                Resource::Checks { sha: sha() },
            ]
        );
    }

    #[test]
    fn check_events_read_the_checks_and_their_pull_requests() {
        for (event, field) in [("check_run", "check_run"), ("check_suite", "check_suite")] {
            let out = normalize_value(
                event,
                json!({
                    "repository": {"id": 10},
                    field: {"head_sha": sha(), "pull_requests": [{"number": 12}]},
                }),
            )
            .expect("normalized");
            assert_eq!(
                out.resources,
                [
                    Resource::Checks { sha: sha() },
                    Resource::PullRequest { number: 12 }
                ],
                "{event}"
            );
        }
        let error = normalize_value(
            "check_run",
            json!({"repository": {"id": 10}, "check_suite": {"head_sha": sha()}}),
        )
        .expect_err("no check");
        assert!(
            matches!(error, NormalizeError::Malformed { ref reason, .. } if reason == "no check")
        );
    }

    #[test]
    fn status_events_read_their_commit() {
        let out = normalize_value("status", json!({"repository": {"id": 10}, "sha": sha()}))
            .expect("normalized");
        assert_eq!(out.resources, [Resource::Checks { sha: sha() }]);

        let error =
            normalize_value("status", json!({"repository": {"id": 10}})).expect_err("no sha");
        assert!(
            matches!(error, NormalizeError::Malformed { ref reason, .. } if reason == "no sha")
        );
    }

    #[test]
    fn too_many_resources_collapse_to_everything() {
        let pull_requests: Vec<_> = (1..=17).map(|number| json!({"number": number})).collect();
        let out = normalize_value(
            "workflow_run",
            json!({
                "repository": {"id": 10},
                "workflow_run": {
                    "id": 55,
                    "head_sha": sha(),
                    "pull_requests": pull_requests,
                },
            }),
        )
        .expect("normalized");
        assert_eq!(out.resources, [Resource::Everything]);
    }

    #[test]
    fn repository_events_read_the_repo_and_note_access_changes() {
        for action in [
            "privatized",
            "publicized",
            "deleted",
            "transferred",
            "archived",
        ] {
            let out = normalize_value(
                "repository",
                json!({"action": action, "repository": {"id": 10}}),
            )
            .expect("normalized");
            assert_eq!(out.resources, [Resource::Repository], "{action}");
            assert_eq!(out.access, [AccessChange::Repo(10)], "{action}");
        }
        let out = normalize_value(
            "repository",
            json!({"action": "created", "repository": {"id": 10}}),
        )
        .expect("normalized");
        assert_eq!(out.resources, [Resource::Repository]);
        assert!(out.access.is_empty());
    }

    #[test]
    fn membership_changes_only_note_access() {
        for event in ["member", "team_add"] {
            let out =
                normalize_value(event, json!({"repository": {"id": 10}})).expect("normalized");
            assert!(out.resources.is_empty(), "{event}");
            assert_eq!(out.access, [AccessChange::Repo(10)], "{event}");
        }
    }

    #[test]
    fn installation_changes_note_the_installation_and_its_repositories() {
        let out = normalize_value(
            "installation",
            json!({
                "action": "deleted",
                "installation": {"id": 7},
                "repositories": [{"id": 10}, {"id": 11}],
            }),
        )
        .expect("normalized");
        assert_eq!(
            out.access,
            [
                AccessChange::Installation(7),
                AccessChange::Repo(10),
                AccessChange::Repo(11),
            ]
        );
        assert!(out.resources.is_empty());

        let created = normalize_value(
            "installation",
            json!({
                "action": "created",
                "installation": {"id": 7},
                "repositories": [{"id": 10}],
            }),
        )
        .expect("normalized");
        assert!(created.access.is_empty());

        let error = normalize_value("installation", json!({"action": "deleted"}))
            .expect_err("no installation");
        assert!(
            matches!(error, NormalizeError::Malformed { ref reason, .. } if reason == "no installation")
        );
    }

    #[test]
    fn repository_removals_note_the_installation_and_repos() {
        let out = normalize_value(
            "installation_repositories",
            json!({
                "installation": {"id": 7},
                "repositories_removed": [{"id": 10}],
            }),
        )
        .expect("normalized");
        assert_eq!(
            out.access,
            [AccessChange::Installation(7), AccessChange::Repo(10)]
        );
    }

    #[test]
    fn app_authorization_revocation_notes_the_user() {
        let out = normalize_value(
            "github_app_authorization",
            json!({"action": "revoked", "sender": {"id": 99}}),
        )
        .expect("normalized");
        assert_eq!(out.access, [AccessChange::User(99)]);
        assert!(out.resources.is_empty());

        let kept = normalize_value(
            "github_app_authorization",
            json!({"action": "created", "sender": {"id": 99}}),
        )
        .expect("normalized");
        assert!(kept.access.is_empty());

        let error = normalize_value("github_app_authorization", json!({"action": "revoked"}))
            .expect_err("no sender");
        assert!(
            matches!(error, NormalizeError::Malformed { ref reason, .. } if reason == "no sender")
        );
    }
}
