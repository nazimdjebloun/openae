//! GitHub's wire shapes, tested against JSON shaped like its API answers. No
//! network: every case deserializes a fixture and checks the value openAE
//! reads from it.

use forge::{
    Annotation, AnnotationLevel, Artifact, CheckRun, Comment, ForgeCommit, Issue, IssueState, Job,
    Notification, NotificationSubject, PrCommit, PrFileStatus, PrState, Reaction, Release,
    Repository, Review, ReviewComment, ReviewState, RunConclusion, RunStatus, Workflow,
    WorkflowRun,
};
use serde::de::DeserializeOwned;

use super::ci::{
    Artifacts, CheckRuns, Jobs, Runs, WireAnnotation, WireRun, Workflows, run_conclusion,
    run_status,
};
use super::issues::WireIssue;
use super::pulls::{WireComment, WireCommit, WireCommitDetail, WireFile, WirePull};
use super::repo::{Repo, WireReadme, WireRelease};
use super::review::{WireNotification, WireReview, WireReviewComment};

fn parse<T: DeserializeOwned>(json: &str) -> T {
    serde_json::from_str(json).expect("fixture parses")
}

#[test]
fn run_status_and_conclusion_map_every_github_value() {
    for (text, expected) in [
        (Some("queued"), RunStatus::Queued),
        (Some("requested"), RunStatus::Queued),
        (Some("pending"), RunStatus::Queued),
        (Some("waiting"), RunStatus::Waiting),
        (Some("action_required"), RunStatus::Waiting),
        (Some("in_progress"), RunStatus::InProgress),
        (Some("completed"), RunStatus::Completed),
        (Some("unknown-state"), RunStatus::Unknown),
        (None, RunStatus::Unknown),
    ] {
        assert_eq!(run_status(text), expected, "{text:?}");
    }
    for (text, expected) in [
        (Some("success"), Some(RunConclusion::Success)),
        (Some("failure"), Some(RunConclusion::Failure)),
        (Some("startup_failure"), Some(RunConclusion::Failure)),
        (Some("cancelled"), Some(RunConclusion::Cancelled)),
        (Some("timed_out"), Some(RunConclusion::TimedOut)),
        (Some("action_required"), Some(RunConclusion::ActionRequired)),
        (Some("neutral"), Some(RunConclusion::Neutral)),
        (Some("skipped"), Some(RunConclusion::Skipped)),
        (Some("something-new"), Some(RunConclusion::Other)),
        (None, None),
    ] {
        assert_eq!(run_conclusion(text), expected, "{text:?}");
    }
}

#[test]
fn a_workflow_run_keeps_the_fields_the_app_shows() {
    let wire: WireRun = parse(
        r#"{
            "id": 99,
            "name": "CI",
            "display_title": "Fix the bug",
            "run_number": 12,
            "head_branch": "main",
            "head_sha": "deadbeef",
            "event": "pull_request",
            "actor": {"login": "octocat"},
            "status": "completed",
            "conclusion": "failure",
            "run_started_at": "2026-01-02T03:04:05Z",
            "updated_at": "2026-01-02T03:05:05Z",
            "html_url": "https://github.com/o/r/actions/runs/99",
            "path": ".github/workflows/ci.yml@refs/heads/main",
            "run_attempt": 3,
            "head_commit": {"message": "Fix the bug\n\nmore"},
            "pull_requests": [{"number": 12}, {"number": 13}]
        }"#,
    );
    let run: WorkflowRun = wire.into();
    assert_eq!(run.id, 99);
    assert_eq!(run.name, "CI");
    assert_eq!(run.title, "Fix the bug");
    assert_eq!(run.number, 12);
    assert_eq!(run.branch.as_deref(), Some("main"));
    assert_eq!(run.sha, "deadbeef");
    assert_eq!(run.event, "pull_request");
    assert_eq!(run.actor.as_deref(), Some("octocat"));
    assert_eq!(run.status, RunStatus::Completed);
    assert_eq!(run.conclusion, Some(RunConclusion::Failure));
    assert!(run.started_at.is_some());
    assert!(run.updated_at.is_some());
    assert_eq!(run.url, "https://github.com/o/r/actions/runs/99");
    assert_eq!(
        run.workflow_path.as_deref(),
        Some(".github/workflows/ci.yml")
    );
    assert_eq!(run.attempt, 3);
    assert_eq!(run.commit_message.as_deref(), Some("Fix the bug\n\nmore"));
    assert_eq!(run.pulls, [12, 13]);
}

#[test]
fn a_workflow_run_falls_back_to_its_name_and_defaults() {
    let wire: WireRun = parse(
        r#"{"id": 1, "display_title": "   ", "head_sha": "abc", "html_url": "u", "name": "Build"}"#,
    );
    let run: WorkflowRun = wire.into();
    assert_eq!(run.name, "Build");
    assert_eq!(run.title, "Build");
    assert_eq!(run.number, 0);
    assert_eq!(run.status, RunStatus::Unknown);
    assert_eq!(run.conclusion, None);
    assert_eq!(run.workflow_path, None);
    assert_eq!(run.attempt, 1);
    assert_eq!(run.commit_message, None);
    assert!(run.pulls.is_empty());

    let nameless: WorkflowRun =
        parse::<WireRun>(r#"{"id": 2, "head_sha": "abc", "html_url": "u"}"#).into();
    assert_eq!(nameless.name, "Workflow");
    assert_eq!(nameless.title, "Workflow");
}

#[test]
fn workflows_report_whether_they_are_active() {
    let workflows: Workflows = parse(
        r#"{"workflows": [{"id": 1, "name": "CI", "path": ".github/workflows/ci.yml", "state": "active"}, {"id": 2, "state": "disabled_inactivity"}]}"#,
    );
    let converted: Vec<Workflow> = workflows
        .workflows
        .into_iter()
        .map(Workflow::from)
        .collect();
    assert_eq!(converted.len(), 2);
    assert_eq!(converted[0].id, 1);
    assert_eq!(converted[0].name, "CI");
    assert_eq!(converted[0].path, ".github/workflows/ci.yml");
    assert!(converted[0].active);
    assert_eq!(converted[1].id, 2);
    assert_eq!(converted[1].name, "");
    assert!(!converted[1].active);

    let empty: Workflows = parse("{}");
    assert!(empty.workflows.is_empty());
}

#[test]
fn runs_lists_are_read_as_a_list() {
    let runs: Runs = parse(r#"{"workflow_runs": [{"id": 1, "head_sha": "a", "html_url": "u"}]}"#);
    assert_eq!(runs.workflow_runs.len(), 1);
}

#[test]
fn check_runs_convert_their_status_app_and_links() {
    let checks: CheckRuns = parse(
        r#"{"check_runs": [{
            "id": 5, "name": "build", "status": "completed", "conclusion": "success",
            "started_at": "2026-01-02T03:04:05Z", "completed_at": "2026-01-02T03:05:05Z",
            "html_url": "https://github.com/o/r/runs/5", "details_url": "https://ci/run/5",
            "app": {"name": "GitHub Actions"}
        }]}"#,
    );
    let run: CheckRun = checks
        .check_runs
        .into_iter()
        .next()
        .expect("a check")
        .into();
    assert_eq!(run.id, 5);
    assert_eq!(run.name, "build");
    assert_eq!(run.status, RunStatus::Completed);
    assert_eq!(run.conclusion, Some(RunConclusion::Success));
    assert!(run.started_at.is_some());
    assert!(run.completed_at.is_some());
    assert_eq!(run.url.as_deref(), Some("https://github.com/o/r/runs/5"));
    assert_eq!(run.details_url.as_deref(), Some("https://ci/run/5"));
    assert_eq!(run.app.as_deref(), Some("GitHub Actions"));

    let sparse: CheckRun = parse::<CheckRuns>(r#"{"check_runs": [{}]}"#)
        .check_runs
        .into_iter()
        .next()
        .expect("a check")
        .into();
    assert_eq!(sparse.id, 0);
    assert_eq!(sparse.name, "");
    assert_eq!(sparse.status, RunStatus::Unknown);
    assert_eq!(sparse.conclusion, None);
    assert_eq!(sparse.app, None);
}

#[test]
fn jobs_convert_steps_and_drop_empty_runners() {
    let jobs: Jobs = parse(
        r#"{"jobs": [{
            "id": 7, "name": "test", "status": "in_progress", "conclusion": null,
            "started_at": "2026-01-02T03:04:05Z", "html_url": "https://github.com/job/7",
            "runner_name": "",
            "steps": [{"number": 1, "name": "checkout", "status": "completed", "conclusion": "success", "started_at": "2026-01-02T03:04:05Z", "completed_at": "2026-01-02T03:04:06Z"}]
        }, {"id": 8, "name": "lint", "runner_name": "ubuntu-latest"}]}"#,
    );
    let converted: Vec<Job> = jobs.jobs.into_iter().map(Job::from).collect();
    let first = &converted[0];
    assert_eq!(first.id, 7);
    assert_eq!(first.name, "test");
    assert_eq!(first.status, RunStatus::InProgress);
    assert_eq!(first.conclusion, None);
    assert!(first.started_at.is_some());
    assert_eq!(first.url.as_deref(), Some("https://github.com/job/7"));
    assert_eq!(first.runner, None);
    assert_eq!(first.steps.len(), 1);
    let step = &first.steps[0];
    assert_eq!(step.number, 1);
    assert_eq!(step.name, "checkout");
    assert_eq!(step.status, RunStatus::Completed);
    assert_eq!(step.conclusion, Some(RunConclusion::Success));
    assert!(step.started_at.is_some());
    assert!(step.completed_at.is_some());

    assert_eq!(converted[1].runner.as_deref(), Some("ubuntu-latest"));
    assert!(converted[1].steps.is_empty());
}

#[test]
fn annotation_levels_and_ranges_are_normalized() {
    let wire: WireAnnotation = parse(
        r#"{"path": "src/main.rs", "start_line": 10, "end_line": 5, "annotation_level": "failure", "title": "bug", "message": "oops"}"#,
    );
    let annotation: Annotation = wire.into();
    assert_eq!(annotation.path, "src/main.rs");
    assert_eq!(annotation.start_line, 10);
    assert_eq!(annotation.end_line, 10);
    assert_eq!(annotation.level, AnnotationLevel::Failure);
    assert_eq!(annotation.title.as_deref(), Some("bug"));
    assert_eq!(annotation.message, "oops");

    for (level, expected) in [
        (Some("warning"), AnnotationLevel::Warning),
        (Some("notice"), AnnotationLevel::Notice),
        (Some("other"), AnnotationLevel::Notice),
        (None, AnnotationLevel::Notice),
    ] {
        let json = match level {
            Some(level) => format!(r#"{{"annotation_level": "{level}", "title": "  "}}"#),
            None => r#"{"title": null}"#.to_owned(),
        };
        let converted: Annotation = parse::<WireAnnotation>(&json).into();
        assert_eq!(converted.level, expected, "{level:?}");
        assert_eq!(converted.title, None, "{level:?}");
        assert_eq!(converted.end_line, 0);
    }
}

#[test]
fn artifacts_convert_their_size_expiry_and_times() {
    let artifacts: Artifacts = parse(
        r#"{"artifacts": [{"id": 3, "name": "dist", "size_in_bytes": 1024, "expired": true, "created_at": "2026-01-02T03:04:05Z", "expires_at": "2026-01-03T03:04:05Z"}]}"#,
    );
    let artifact: Artifact = artifacts
        .artifacts
        .into_iter()
        .next()
        .expect("artifact")
        .into();
    assert_eq!(artifact.id, 3);
    assert_eq!(artifact.name, "dist");
    assert_eq!(artifact.size, 1024);
    assert!(artifact.expired);
    assert!(artifact.created_at.is_some());
    assert!(artifact.expires_at.is_some());

    let sparse: Artifact = parse::<Artifacts>(r#"{"artifacts": [{"id": 0}]}"#)
        .artifacts
        .into_iter()
        .next()
        .expect("artifact")
        .into();
    assert_eq!(sparse.size, 0);
    assert!(!sparse.expired);
    assert_eq!(sparse.created_at, None);
    assert_eq!(sparse.expires_at, None);
}

#[test]
fn issues_read_state_labels_assignees_and_milestones() {
    let issue: Issue = parse::<WireIssue>(
        r#"{
            "number": 7, "title": "Bug", "state": "open",
            "user": {"login": "octocat"}, "labels": [{"name": "bug", "color": "ff0000"}, {"name": "docs"}],
            "assignees": [{"login": "ann"}], "milestone": {"title": "v1"},
            "comments": 2, "body": "Details", "created_at": "2026-01-02T03:04:05Z", "updated_at": "2026-01-02T03:05:05Z",
            "html_url": "https://github.com/o/r/issues/7", "pull_request": {}
        }"#,
    )
    .into();
    assert_eq!(issue.number, 7);
    assert_eq!(issue.title, "Bug");
    assert_eq!(issue.state, IssueState::Open);
    assert_eq!(issue.author, "octocat");
    assert_eq!(issue.labels.len(), 2);
    assert_eq!(issue.labels[0].name, "bug");
    assert_eq!(issue.labels[0].color, "ff0000");
    assert_eq!(issue.labels[1].color, "888888");
    assert_eq!(issue.assignees, ["ann"]);
    assert_eq!(issue.milestone.as_deref(), Some("v1"));
    assert_eq!(issue.comments, 2);
    assert_eq!(issue.body.as_deref(), Some("Details"));
    assert!(issue.created_at.is_some());
    assert!(issue.updated_at.is_some());
    assert_eq!(issue.url, "https://github.com/o/r/issues/7");

    let minimal =
        parse::<WireIssue>(r#"{"number": 1, "title": "T", "state": "closed", "html_url": "u"}"#);
    assert!(!minimal.is_pull_request());
    let closed: Issue = minimal.into();
    assert_eq!(closed.state, IssueState::Closed);
    assert_eq!(closed.author, "ghost");
    assert_eq!(closed.body, None);

    let not_planned: Issue = parse::<WireIssue>(
        r#"{"number": 2, "title": "T", "state": "closed", "state_reason": "not_planned", "html_url": "u"}"#,
    )
    .into();
    assert_eq!(not_planned.state, IssueState::NotPlanned);

    let pull_marker = parse::<WireIssue>(
        r#"{"number": 3, "title": "T", "state": "open", "html_url": "u", "pull_request": {"url": "x"}}"#,
    );
    assert!(pull_marker.is_pull_request());
}

#[test]
fn pull_requests_read_state_head_forks_and_counts() {
    let pull: forge::PullRequest = parse::<WirePull>(
        r#"{
            "number": 12, "title": "Add feature", "state": "open", "draft": true,
            "user": {"login": "author"},
            "base": {"ref": "main", "sha": "base-sha", "label": "octo:main"},
            "head": {"ref": "feature", "sha": "head-sha", "label": "fork:feature"},
            "labels": [{"name": "enhancement"}],
            "requested_reviewers": [{"login": "rev"}],
            "assignees": [{"login": "ann"}],
            "milestone": {"title": "v2"},
            "body": "Body", "mergeable_state": "clean",
            "commits": 3, "additions": 10, "deletions": 2, "changed_files": 1, "comments": 4,
            "created_at": "2026-01-02T03:04:05Z", "updated_at": "2026-01-02T03:05:05Z",
            "html_url": "https://github.com/o/r/pull/12"
        }"#,
    )
    .into();
    assert_eq!(pull.number, 12);
    assert_eq!(pull.title, "Add feature");
    assert_eq!(pull.state, PrState::Open);
    assert!(pull.draft);
    assert_eq!(pull.author, "author");
    assert_eq!(pull.base, "main");
    assert_eq!(pull.head, "fork:feature");
    assert_eq!(pull.head_branch, "feature");
    assert_eq!(pull.head_sha, "head-sha");
    assert_eq!(pull.labels[0].name, "enhancement");
    assert_eq!(pull.reviewers, ["rev"]);
    assert_eq!(pull.assignees, ["ann"]);
    assert_eq!(pull.milestone.as_deref(), Some("v2"));
    assert_eq!(pull.body.as_deref(), Some("Body"));
    assert_eq!(pull.merge_state.as_deref(), Some("clean"));
    assert_eq!(pull.commits, Some(3));
    assert_eq!(pull.additions, Some(10));
    assert_eq!(pull.deletions, Some(2));
    assert_eq!(pull.changed_files, Some(1));
    assert_eq!(pull.comments, Some(4));
    assert!(pull.created_at.is_some());
    assert!(pull.updated_at.is_some());
    assert_eq!(pull.url, "https://github.com/o/r/pull/12");

    // Same owner: the branch name alone; unknown merge state is hidden.
    let same_owner: forge::PullRequest = parse::<WirePull>(
        r#"{"number": 1, "title": "T", "state": "closed", "merged": true,
            "base": {"ref": "main", "sha": "b", "label": "octo:main"},
            "head": {"ref": "feature", "sha": "h", "label": "octo:feature"},
            "mergeable_state": "unknown", "html_url": "u"}"#,
    )
    .into();
    assert_eq!(same_owner.state, PrState::Merged);
    assert_eq!(same_owner.head, "feature");
    assert_eq!(same_owner.merge_state, None);
    assert_eq!(same_owner.title, "T");
    assert!(!same_owner.draft);

    // merged_at also means merged, even when the flag is absent.
    let via_time: forge::PullRequest = parse::<WirePull>(
        r#"{"number": 2, "title": "T", "state": "closed", "merged_at": "2026-01-02T03:04:05Z",
            "base": {"ref": "main", "sha": "b"}, "head": {"ref": "feature", "sha": "h"}, "html_url": "u"}"#,
    )
    .into();
    assert_eq!(via_time.state, PrState::Merged);

    let closed: forge::PullRequest = parse::<WirePull>(
        r#"{"number": 3, "title": "T", "state": "closed",
            "base": {"ref": "main", "sha": "b"}, "head": {"ref": "feature", "sha": "h"}, "html_url": "u"}"#,
    )
    .into();
    assert_eq!(closed.state, PrState::Closed);
}

#[test]
fn files_map_github_statuses_and_keep_patches() {
    let cases = [
        ("added", PrFileStatus::Added),
        ("modified", PrFileStatus::Modified),
        ("removed", PrFileStatus::Removed),
        ("renamed", PrFileStatus::Renamed),
        ("copied", PrFileStatus::Copied),
        ("changed", PrFileStatus::Changed),
        ("something-else", PrFileStatus::Changed),
    ];
    for (status, expected) in cases {
        let json = format!(
            r#"{{"filename": "src/new.rs", "previous_filename": "src/old.rs", "status": "{status}", "additions": 5, "deletions": 2, "patch": "@@ patch"}}"#
        );
        let file: forge::PrFile = parse::<WireFile>(&json).into();
        assert_eq!(file.path, "src/new.rs", "{status}");
        assert_eq!(
            file.previous_path.as_deref(),
            Some("src/old.rs"),
            "{status}"
        );
        assert_eq!(file.status, expected, "{status}");
        assert_eq!(file.additions, 5);
        assert_eq!(file.deletions, 2);
        assert_eq!(file.patch.as_deref(), Some("@@ patch"));
    }
    let minimal: forge::PrFile =
        parse::<WireFile>(r#"{"filename": "a", "status": "modified"}"#).into();
    assert_eq!(minimal.additions, 0);
    assert_eq!(minimal.deletions, 0);
    assert_eq!(minimal.patch, None);
    assert_eq!(minimal.previous_path, None);
}

#[test]
fn comments_and_reactions_keep_only_nonzero_counts() {
    let comment: Comment = parse::<WireComment>(
        r#"{
            "id": 1, "user": {"login": "u"}, "body": "hi",
            "created_at": "2026-01-02T03:04:05Z", "html_url": "https://github.com/c/1",
            "reactions": {"+1": 2, "-1": 1, "laugh": 0, "heart": 3, "rocket": 0}
        }"#,
    )
    .into();
    assert_eq!(comment.id, 1);
    assert_eq!(comment.author, "u");
    assert_eq!(comment.body, "hi");
    assert!(comment.created_at.is_some());
    assert_eq!(comment.url, "https://github.com/c/1");
    assert_eq!(
        comment.reactions,
        [
            (Reaction::PlusOne, 2),
            (Reaction::MinusOne, 1),
            (Reaction::Heart, 3)
        ]
    );

    let sparse: Comment = parse::<WireComment>(r#"{"id": 2, "html_url": "u"}"#).into();
    assert_eq!(sparse.author, "ghost");
    assert_eq!(sparse.body, "");
    assert_eq!(sparse.created_at, None);
    assert!(sparse.reactions.is_empty());
}

#[test]
fn commits_prefer_the_github_author_then_the_git_author() {
    let commit: PrCommit = parse::<WireCommit>(
        r#"{
            "sha": "abc", "html_url": "https://github.com/c/abc",
            "commit": {"message": "Title line\n\nBody line", "author": {"name": "Ann", "date": "2026-01-02T03:04:05Z"}},
            "author": {"login": "ann"}
        }"#,
    )
    .into();
    assert_eq!(commit.sha, "abc");
    assert_eq!(commit.title, "Title line");
    assert_eq!(commit.author, "ann");
    assert!(commit.authored_at.is_some());
    assert_eq!(commit.url, "https://github.com/c/abc");

    let git_author: PrCommit = parse::<WireCommit>(
        r#"{"sha": "def", "commit": {"message": "Only line", "author": {"name": "Bob"}}}"#,
    )
    .into();
    assert_eq!(git_author.author, "Bob");
    assert_eq!(git_author.authored_at, None);

    let unknown: PrCommit = parse::<WireCommit>(r#"{"sha": "ghi", "commit": {}}"#).into();
    assert_eq!(unknown.author, "unknown");
    assert_eq!(unknown.title, "");
    assert_eq!(unknown.url, "");
}

#[test]
fn commit_details_take_stats_from_the_api_or_sum_their_files() {
    let detail: ForgeCommit = parse::<WireCommitDetail>(
        r#"{
            "sha": "abc", "html_url": "u",
            "commit": {"message": "Title\nbody", "author": {"name": "Ann", "date": "2026-01-02T03:04:05Z"}},
            "author": {"login": "ann"},
            "stats": {"additions": 20, "deletions": 5},
            "files": [{"filename": "a", "status": "modified", "additions": 1, "deletions": 1}]
        }"#,
    )
    .into();
    assert_eq!(detail.sha, "abc");
    assert_eq!(detail.title, "Title");
    assert_eq!(detail.message, "Title\nbody");
    assert_eq!(detail.author, "ann");
    assert_eq!(detail.additions, 20);
    assert_eq!(detail.deletions, 5);
    assert_eq!(detail.files.len(), 1);
    assert!(detail.authored_at.is_some());

    let summed: ForgeCommit = parse::<WireCommitDetail>(
        r#"{
            "sha": "def", "commit": {"message": "Sum"},
            "files": [
                {"filename": "a", "status": "added", "additions": 4, "deletions": 1},
                {"filename": "b", "status": "removed", "additions": 0, "deletions": 3}
            ]
        }"#,
    )
    .into();
    assert_eq!(summed.additions, 4);
    assert_eq!(summed.deletions, 4);
    assert_eq!(summed.author, "unknown");
}

#[test]
fn repositories_fall_back_to_sane_defaults() {
    let repo: Repository =
        parse::<Repo>(r#"{"id": 1, "full_name": "o/r", "html_url": "https://github.com/o/r"}"#)
            .into();
    assert_eq!(repo.id, 1);
    assert_eq!(repo.full_name, "o/r");
    assert_eq!(repo.default_branch, "main");
    assert!(!repo.private);
    assert_eq!(repo.stars, 0);
    assert_eq!(repo.forks, 0);
    assert_eq!(repo.open_issues, 0);
    assert_eq!(repo.url, "https://github.com/o/r");
    assert!(!repo.can_push);
    assert!(!repo.is_admin);
    assert!(!repo.archived);
    assert!(repo.topics.is_empty());
    assert_eq!(repo.homepage, None);
    assert_eq!(repo.license, None);
    assert_eq!(repo.language, None);
    assert_eq!(repo.description, None);

    let full: Repository = parse::<Repo>(
        r#"{
            "id": 2, "full_name": "o/r2", "description": "A repo", "default_branch": "trunk",
            "private": true, "stargazers_count": 10, "forks_count": 2, "open_issues_count": 3,
            "html_url": "u", "permissions": {"push": true, "admin": true}, "archived": true,
            "topics": ["cli", "rust"], "homepage": "https://example.com", "language": "Rust",
            "license": {"spdx_id": "MIT", "name": "MIT License"}
        }"#,
    )
    .into();
    assert_eq!(full.default_branch, "trunk");
    assert!(full.private);
    assert_eq!(full.stars, 10);
    assert_eq!(full.forks, 2);
    assert_eq!(full.open_issues, 3);
    assert!(full.can_push);
    assert!(full.is_admin);
    assert!(full.archived);
    assert_eq!(full.topics, ["cli", "rust"]);
    assert_eq!(full.homepage.as_deref(), Some("https://example.com"));
    assert_eq!(full.language.as_deref(), Some("Rust"));
    assert_eq!(full.license.as_deref(), Some("MIT"));

    let no_assertion: Repository = parse::<Repo>(
        r#"{"id": 3, "full_name": "o/r3", "html_url": "u", "homepage": "   ", "license": {"spdx_id": "NOASSERTION", "name": "Custom"}}"#,
    )
    .into();
    assert_eq!(no_assertion.homepage, None);
    assert_eq!(no_assertion.license.as_deref(), Some("Custom"));
    assert_eq!(no_assertion.description, None);
}

#[test]
fn readmes_keep_their_content_encoding_and_path() {
    let readme: WireReadme =
        parse(r#"{"content": "aGVsbG8=", "encoding": "base64", "path": "docs/README.md"}"#);
    assert_eq!(readme.content, "aGVsbG8=");
    assert_eq!(readme.encoding, "base64");
    assert_eq!(readme.path, "docs/README.md");

    let sparse: WireReadme = parse("{}");
    assert_eq!(sparse.content, "");
    assert_eq!(sparse.encoding, "");
    assert_eq!(sparse.path, "");
}

#[test]
fn releases_fall_back_to_their_tag() {
    let release: Release = parse::<WireRelease>(
        r#"{"name": "", "tag_name": "v1.2.3", "prerelease": true, "published_at": "2026-01-02T03:04:05Z", "html_url": "u"}"#,
    )
    .into();
    assert_eq!(release.name, "v1.2.3");
    assert_eq!(release.tag, "v1.2.3");
    assert!(release.prerelease);
    assert!(release.published_at.is_some());
    assert_eq!(release.url, "u");

    let named: Release = parse::<WireRelease>(r#"{"name": "First", "tag_name": "v1"}"#).into();
    assert_eq!(named.name, "First");
    assert_eq!(named.tag, "v1");
    assert!(!named.prerelease);
    assert_eq!(named.published_at, None);
}

#[test]
fn notifications_read_their_subject_from_the_subject_url() {
    let pull: Notification = parse::<WireNotification>(
        r#"{
            "id": "n1", "repository": {"full_name": "o/r"},
            "subject": {"title": "T", "url": "https://api.github.com/repos/o/r/pulls/12", "type": "PullRequest"},
            "reason": "review_requested", "unread": true, "updated_at": "2026-01-02T03:04:05Z"
        }"#,
    )
    .into();
    assert_eq!(pull.id, "n1");
    assert_eq!(pull.repo, "o/r");
    assert_eq!(pull.subject, NotificationSubject::PullRequest(12));
    assert_eq!(pull.title, "T");
    assert_eq!(pull.reason, "review_requested");
    assert!(pull.unread);
    assert!(pull.updated_at.is_some());

    let issue: Notification = parse::<WireNotification>(
        r#"{"id": "n2", "repository": {"full_name": "o/r"}, "subject": {"title": "I", "url": "https://api.github.com/repos/o/r/issues/3", "type": "Issue"}}"#,
    )
    .into();
    assert_eq!(issue.subject, NotificationSubject::Issue(3));
    assert_eq!(issue.reason, "");
    assert!(!issue.unread);
    assert_eq!(issue.updated_at, None);

    let other: Notification = parse::<WireNotification>(
        r#"{"id": "n3", "repository": {"full_name": "o/r"}, "subject": {"title": "D", "url": "https://api.github.com/repos/o/r/discussions/5", "type": "Discussion"}}"#,
    )
    .into();
    assert_eq!(
        other.subject,
        NotificationSubject::Other("Discussion".to_owned())
    );

    let numberless: Notification = parse::<WireNotification>(
        r#"{"id": "n4", "repository": {"full_name": "o/r"}, "subject": {"title": "T", "url": "https://api.github.com/repos/o/r/pulls/not-a-number", "type": "PullRequest"}}"#,
    )
    .into();
    assert_eq!(
        numberless.subject,
        NotificationSubject::Other("PullRequest".to_owned())
    );
}

#[test]
fn reviews_map_github_states() {
    for (state, expected) in [
        ("APPROVED", ReviewState::Approved),
        ("CHANGES_REQUESTED", ReviewState::ChangesRequested),
        ("DISMISSED", ReviewState::Dismissed),
        ("PENDING", ReviewState::Pending),
        ("COMMENTED", ReviewState::Commented),
        ("something-new", ReviewState::Commented),
    ] {
        let json = format!(
            r#"{{"id": 1, "user": {{"login": "u"}}, "body": "nice", "state": "{state}", "submitted_at": "2026-01-02T03:04:05Z", "html_url": "u"}}"#
        );
        let review: Review = parse::<WireReview>(&json).into();
        assert_eq!(review.id, 1);
        assert_eq!(review.author, "u");
        assert_eq!(review.body, "nice");
        assert_eq!(review.state, expected, "{state}");
        assert!(review.submitted_at.is_some());
    }
    let sparse: Review = parse::<WireReview>(r#"{"id": 2}"#).into();
    assert_eq!(sparse.author, "ghost");
    assert_eq!(sparse.body, "");
    assert_eq!(sparse.state, ReviewState::Commented);
    assert_eq!(sparse.submitted_at, None);
}

#[test]
fn review_comments_know_when_they_are_outdated() {
    let active: ReviewComment = parse::<WireReviewComment>(
        r#"{
            "id": 1, "user": {"login": "u"}, "path": "src/a.rs", "line": 12, "start_line": 10,
            "side": "RIGHT", "body": "note", "diff_hunk": "@@ -1 +1 @@",
            "in_reply_to_id": 5, "pull_request_review_id": 9,
            "reactions": {"+1": 1}, "created_at": "2026-01-02T03:04:05Z", "html_url": "u"
        }"#,
    )
    .into();
    assert_eq!(active.id, 1);
    assert_eq!(active.author, "u");
    assert_eq!(active.path, "src/a.rs");
    assert!(!active.outdated);
    assert_eq!(active.line, Some(12));
    assert_eq!(active.start_line, Some(10));
    assert_eq!(active.side.as_deref(), Some("RIGHT"));
    assert_eq!(active.reactions, [(Reaction::PlusOne, 1)]);
    assert_eq!(active.body, "note");
    assert_eq!(active.diff_hunk, "@@ -1 +1 @@");
    assert_eq!(active.reply_to, Some(5));
    assert_eq!(active.review, Some(9));
    assert!(active.created_at.is_some());
    assert_eq!(active.url, "u");

    let outdated: ReviewComment = parse::<WireReviewComment>(
        r#"{"id": 2, "path": "src/a.rs", "original_line": 8, "original_start_line": 6, "line": null}"#,
    )
    .into();
    assert!(outdated.outdated);
    assert_eq!(outdated.line, Some(8));
    assert_eq!(outdated.start_line, Some(6));
    assert!(outdated.reactions.is_empty());
    assert_eq!(outdated.created_at, None);
}

#[test]
fn a_minimal_review_comment_defaults_cleanly() {
    let comment: ReviewComment = parse::<WireReviewComment>(r#"{"id": 3}"#).into();
    assert_eq!(comment.id, 3);
    assert_eq!(comment.author, "ghost");
    assert_eq!(comment.path, "");
    assert!(comment.outdated);
    assert_eq!(comment.line, None);
    assert_eq!(comment.start_line, None);
    assert_eq!(comment.side, None);
    assert_eq!(comment.body, "");
    assert_eq!(comment.diff_hunk, "");
    assert_eq!(comment.reply_to, None);
    assert_eq!(comment.review, None);
    assert_eq!(comment.url, "");
}
