//! The forge's records, as the app shows them. Each keeps what the UI needs
//! and the host's own ids, nothing host-specific beyond that.

use std::time::SystemTime;

/// A repo on a host, by the host's immutable id where known: a rename or a
/// transfer keeps the key. Cached state and invalidations use it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoKey {
    /// The host, such as `github.com`.
    pub host: String,
    /// `owner/name` as the remote names it; the id below is what counts
    /// once known.
    pub full_name: String,
    /// The host's id for the repo, once read.
    pub id: Option<u64>,
}

/// A list read with an ETag: changed (with the tag to send next time), or
/// not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched<T> {
    /// The host says nothing changed since the tag sent.
    NotModified,
    /// The current value.
    Fresh {
        /// What was read.
        value: T,
        /// The tag to send next time.
        etag: Option<String>,
    },
}

/// What a host and sign-in can do. Reads are all a phase-4 build uses;
/// writes come with the features that need them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Capabilities {
    /// Pull requests.
    pub pull_requests: bool,
    /// Issues.
    pub issues: bool,
    /// CI runs (GitHub Actions).
    pub ci: bool,
    /// The account's notification inbox.
    pub notifications: bool,
    /// ETags for cheap rereads.
    pub conditional_requests: bool,
}

/// The signed-in account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// The login, such as `octocat`.
    pub login: String,
    /// The display name, if set.
    pub name: Option<String>,
    /// The avatar's URL.
    pub avatar_url: Option<String>,
    /// `User` or `Organization` (a token can belong to a bot too).
    pub kind: String,
    /// The host signed in to.
    pub host: String,
}

/// A repo's README, as Markdown, and where it lives in the repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readme {
    /// The README's Markdown.
    pub markdown: String,
    /// Its path in the repo, such as `README.md` or `docs/README.md`.
    pub path: String,
}

/// A repo's metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// The host's immutable id.
    pub id: u64,
    /// `owner/name` as the host has it now (after any rename).
    pub full_name: String,
    /// The description, if any.
    pub description: Option<String>,
    /// The default branch, such as `main`.
    pub default_branch: String,
    /// Private (or internal) rather than public.
    pub private: bool,
    /// Stars.
    pub stars: u64,
    /// Forks.
    pub forks: u64,
    /// Open issues and pull requests, as the host counts them.
    pub open_issues: u64,
    /// The repo's page.
    pub url: String,
    /// The account may push.
    pub can_push: bool,
    /// The account administers the repo.
    pub is_admin: bool,
    /// Archived: read only.
    pub archived: bool,
    /// Its topics.
    pub topics: Vec<String>,
    /// Its website, if set.
    pub homepage: Option<String>,
    /// Its license's short name, such as `MIT`.
    pub license: Option<String>,
    /// Its main language, as the host works it out.
    pub language: Option<String>,
}

/// A label on an issue or pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    /// Its name.
    pub name: String,
    /// Its color, as six hex digits.
    pub color: String,
}

/// Whether an issue is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueState {
    /// Open.
    Open,
    /// Closed as done.
    Closed,
    /// Closed as not planned.
    NotPlanned,
}

/// One issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// Its number in the repo.
    pub number: u64,
    /// Its title.
    pub title: String,
    /// Open or closed.
    pub state: IssueState,
    /// Who opened it.
    pub author: String,
    /// Its labels.
    pub labels: Vec<Label>,
    /// Who it is assigned to.
    pub assignees: Vec<String>,
    /// The milestone's title, if any.
    pub milestone: Option<String>,
    /// Comments on it.
    pub comments: u64,
    /// Markdown, when read in full; lists may leave it out.
    pub body: Option<String>,
    /// When it was opened.
    pub created_at: Option<SystemTime>,
    /// When it last changed.
    pub updated_at: Option<SystemTime>,
    /// Its page.
    pub url: String,
}

/// Whether a pull request is open, and how it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrState {
    /// Open.
    Open,
    /// Closed without merging.
    Closed,
    /// Merged.
    Merged,
}

/// One pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    /// Its number in the repo.
    pub number: u64,
    /// Its title.
    pub title: String,
    /// Open, closed or merged.
    pub state: PrState,
    /// A draft, not ready for review.
    pub draft: bool,
    /// Who opened it.
    pub author: String,
    /// The branch it merges into.
    pub base: String,
    /// The branch it merges from; `owner:branch` when from a fork.
    pub head: String,
    /// The head branch's name alone.
    pub head_branch: String,
    /// The head commit.
    pub head_sha: String,
    /// Its labels.
    pub labels: Vec<Label>,
    /// Who is asked to review.
    pub reviewers: Vec<String>,
    /// Who it is assigned to.
    pub assignees: Vec<String>,
    /// The milestone's title, if any.
    pub milestone: Option<String>,
    /// Markdown, when read in full.
    pub body: Option<String>,
    /// GitHub's `mergeable_state` (`clean`, `blocked`, `dirty`, ...), when
    /// read in full and worked out.
    pub merge_state: Option<String>,
    /// Commits in it, when read in full.
    pub commits: Option<u64>,
    /// Lines added and removed, and files changed, when read in full.
    pub additions: Option<u64>,
    /// Lines removed.
    pub deletions: Option<u64>,
    /// Files changed.
    pub changed_files: Option<u64>,
    /// Comments (conversation, not review comments), when read in full.
    pub comments: Option<u64>,
    /// When it was opened.
    pub created_at: Option<SystemTime>,
    /// When it last changed.
    pub updated_at: Option<SystemTime>,
    /// Its page.
    pub url: String,
}

/// How a pull request changes a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrFileStatus {
    /// New.
    Added,
    /// Changed.
    Modified,
    /// Gone.
    Removed,
    /// Moved, maybe changed too.
    Renamed,
    /// Copied.
    Copied,
    /// Its mode changed only, or the host said something else.
    Changed,
}

/// One file a pull request changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrFile {
    /// Its path at the head.
    pub path: String,
    /// Its path at the base, when renamed.
    pub previous_path: Option<String>,
    /// What the pull request does to it.
    pub status: PrFileStatus,
    /// Lines added.
    pub additions: u64,
    /// Lines removed.
    pub deletions: u64,
    /// The unified diff's hunks, when the host gives them (not for binary
    /// or very large files).
    pub patch: Option<String>,
}

/// Where a check run, or a set of them, stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CheckState {
    /// Nothing to report.
    None,
    /// Passed, or skipped and neutral ones only.
    Success,
    /// Queued or running.
    Pending,
    /// Something failed, timed out, was cancelled or needs action.
    Failure,
}

/// The checks on a commit, counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CheckSummary {
    /// Passed.
    pub passed: u32,
    /// Failed, timed out, cancelled or needing action.
    pub failed: u32,
    /// Queued or running.
    pub pending: u32,
    /// Skipped or neutral.
    pub skipped: u32,
}

impl CheckSummary {
    /// The state a badge shows: any failure wins, then anything pending.
    pub fn state(&self) -> CheckState {
        if self.failed > 0 {
            CheckState::Failure
        } else if self.pending > 0 {
            CheckState::Pending
        } else if self.passed > 0 || self.skipped > 0 {
            CheckState::Success
        } else {
            CheckState::None
        }
    }

    /// Checks counted.
    pub fn total(&self) -> u32 {
        self.passed + self.failed + self.pending + self.skipped
    }
}

/// Where a CI run is: its status. A completed run has a conclusion too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    /// Waiting for a runner.
    Queued,
    /// Waiting on an approval or another run.
    Waiting,
    /// Running.
    InProgress,
    /// Done: see the conclusion.
    Completed,
    /// Anything else the host reports.
    Unknown,
}

/// How a completed CI run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunConclusion {
    /// Passed.
    Success,
    /// Failed.
    Failure,
    /// Cancelled.
    Cancelled,
    /// Ran too long.
    TimedOut,
    /// Needs someone to act.
    ActionRequired,
    /// Neither pass nor fail.
    Neutral,
    /// Skipped.
    Skipped,
    /// Anything else (`stale`, `startup_failure`, ...).
    Other,
}

/// One CI run (a GitHub Actions workflow run).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRun {
    /// The host's id for it.
    pub id: u64,
    /// The workflow's name.
    pub name: String,
    /// What the run is about: the commit message or pull request title,
    /// else the workflow's name.
    pub title: String,
    /// The run's number in its workflow.
    pub number: u64,
    /// The branch it ran on.
    pub branch: Option<String>,
    /// The commit it ran on.
    pub sha: String,
    /// What started it: `push`, `pull_request`, ...
    pub event: String,
    /// Who started it.
    pub actor: Option<String>,
    /// Where it is.
    pub status: RunStatus,
    /// How it ended, once completed.
    pub conclusion: Option<RunConclusion>,
    /// When it started.
    pub started_at: Option<SystemTime>,
    /// When it last changed.
    pub updated_at: Option<SystemTime>,
    /// Its page.
    pub url: String,
    /// The workflow's file, from the repo's root.
    pub workflow_path: Option<String>,
    /// Which try this is, from 1.
    pub attempt: u64,
    /// The head commit's message.
    pub commit_message: Option<String>,
    /// Pull requests it ran for, by number.
    pub pulls: Vec<u64>,
}

impl WorkflowRun {
    /// The run as a badge state.
    pub fn check_state(&self) -> CheckState {
        check_state(self.status, self.conclusion)
    }
}

/// A run, job or step's status and conclusion as a badge state.
pub fn check_state(status: RunStatus, conclusion: Option<RunConclusion>) -> CheckState {
    match (status, conclusion) {
        (RunStatus::Completed, Some(RunConclusion::Success))
        | (RunStatus::Completed, Some(RunConclusion::Neutral | RunConclusion::Skipped)) => {
            CheckState::Success
        }
        (RunStatus::Completed, _) => CheckState::Failure,
        _ => CheckState::Pending,
    }
}

/// One job of a CI run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// The host's id for it.
    pub id: u64,
    /// Its name, matrix values included.
    pub name: String,
    /// Where it is.
    pub status: RunStatus,
    /// How it ended, once completed.
    pub conclusion: Option<RunConclusion>,
    /// When it started.
    pub started_at: Option<SystemTime>,
    /// When it ended.
    pub completed_at: Option<SystemTime>,
    /// Its page, with the log.
    pub url: Option<String>,
    /// Its steps, in order.
    pub steps: Vec<JobStep>,
    /// The machine it ran on.
    pub runner: Option<String>,
}

impl Job {
    /// The job as a badge state.
    pub fn check_state(&self) -> CheckState {
        check_state(self.status, self.conclusion)
    }
}

/// One step of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobStep {
    /// Its place in the job, from 1.
    pub number: u64,
    /// Its name.
    pub name: String,
    /// Where it is.
    pub status: RunStatus,
    /// How it ended, once completed.
    pub conclusion: Option<RunConclusion>,
    /// When it started.
    pub started_at: Option<SystemTime>,
    /// When it ended.
    pub completed_at: Option<SystemTime>,
}

impl JobStep {
    /// The step as a badge state.
    pub fn check_state(&self) -> CheckState {
        check_state(self.status, self.conclusion)
    }
}

/// A review's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewState {
    /// Approved.
    Approved,
    /// Changes requested.
    ChangesRequested,
    /// Comments only.
    Commented,
    /// Dismissed after the fact.
    Dismissed,
    /// Started, not yet submitted (only its author sees it).
    Pending,
}

/// One review of a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    /// The host's id for it.
    pub id: u64,
    /// Who reviewed.
    pub author: String,
    /// The verdict.
    pub state: ReviewState,
    /// Markdown, possibly empty.
    pub body: String,
    /// When it was submitted.
    pub submitted_at: Option<SystemTime>,
    /// Its page.
    pub url: String,
}

/// A comment on a line of a pull request's diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewComment {
    /// The host's id for it.
    pub id: u64,
    /// Who wrote it.
    pub author: String,
    /// The file, from the repo's root.
    pub path: String,
    /// The line in the file it is on, when still on the diff.
    pub line: Option<u64>,
    /// The first line, for a comment on several lines.
    pub start_line: Option<u64>,
    /// Which side of the diff `line` is on: `LEFT` (old) or `RIGHT` (new).
    pub side: Option<String>,
    /// The lines it was on have changed since: `line` is where it was.
    pub outdated: bool,
    /// Markdown, as written.
    pub body: String,
    /// The diff around the line, ending at it.
    pub diff_hunk: String,
    /// The comment this answers, in a thread.
    pub reply_to: Option<u64>,
    /// The review it belongs to.
    pub review: Option<u64>,
    /// When it was written.
    pub created_at: Option<SystemTime>,
    /// Its page.
    pub url: String,
    /// Reactions, as (reaction, count), zeros left out.
    pub reactions: Vec<(Reaction, u64)>,
}

/// One commit of a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrCommit {
    /// Its id.
    pub sha: String,
    /// The message's first line.
    pub title: String,
    /// Who wrote it: the account's login, else the commit's author name.
    pub author: String,
    /// When it was written.
    pub authored_at: Option<SystemTime>,
    /// Its page.
    pub url: String,
}

/// One commit in full: its message, who wrote it, and what it changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeCommit {
    /// Its id.
    pub sha: String,
    /// The message's first line.
    pub title: String,
    /// The whole message.
    pub message: String,
    /// Who wrote it: the account's login, else the commit's author name.
    pub author: String,
    /// When it was written.
    pub authored_at: Option<SystemTime>,
    /// Lines added.
    pub additions: u64,
    /// Lines removed.
    pub deletions: u64,
    /// The files it changes, with their patches where the host gives them.
    pub files: Vec<PrFile>,
    /// Its page.
    pub url: String,
}

/// What a notification is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationSubject {
    /// A pull request, by number.
    PullRequest(u64),
    /// An issue, by number.
    Issue(u64),
    /// A release, a discussion, a CI run, a security alert, ...: the kind
    /// the host gave.
    Other(String),
}

/// One notification thread in the account's inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    /// The thread's id, for marking it read.
    pub id: String,
    /// The repo, as `owner/name`.
    pub repo: String,
    /// What it is about.
    pub subject: NotificationSubject,
    /// The subject's title.
    pub title: String,
    /// Why the account gets it: `review_requested`, `mention`, ...
    pub reason: String,
    /// Not read yet.
    pub unread: bool,
    /// When it last changed.
    pub updated_at: Option<SystemTime>,
}

/// One check on a commit: a CI job, or another app's check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRun {
    /// The host's id for it (for GitHub Actions, the job's id too).
    pub id: u64,
    /// Its name.
    pub name: String,
    /// Where it is.
    pub status: RunStatus,
    /// How it ended, once completed.
    pub conclusion: Option<RunConclusion>,
    /// When it started.
    pub started_at: Option<SystemTime>,
    /// When it ended.
    pub completed_at: Option<SystemTime>,
    /// Its page on the host.
    pub url: Option<String>,
    /// Where the app that ran it shows the details.
    pub details_url: Option<String>,
    /// The app that ran it, such as `GitHub Actions`.
    pub app: Option<String>,
}

impl CheckRun {
    /// The check as a badge state.
    pub fn check_state(&self) -> CheckState {
        check_state(self.status, self.conclusion)
    }

    /// The CI run it belongs to, when GitHub Actions ran it: the id in
    /// `.../actions/runs/<id>/job/<job>`.
    pub fn actions_run(&self) -> Option<u64> {
        let url = self.details_url.as_deref()?;
        let (_, rest) = url.split_once("/actions/runs/")?;
        rest.split('/').next()?.parse().ok()
    }
}

/// How serious an annotation is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotationLevel {
    /// A note.
    Notice,
    /// A warning.
    Warning,
    /// A failure.
    Failure,
}

/// A note a check left on a file's lines, such as a compiler error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    /// The file, from the repo's root; `.github` when about the run itself.
    pub path: String,
    /// The first line, from 1.
    pub start_line: u32,
    /// The last line.
    pub end_line: u32,
    /// How serious it is.
    pub level: AnnotationLevel,
    /// A short title, if any.
    pub title: Option<String>,
    /// What it says.
    pub message: String,
}

/// A file a CI run kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    /// The host's id for it.
    pub id: u64,
    /// Its name.
    pub name: String,
    /// Its size, in bytes.
    pub size: u64,
    /// Gone: past its retention.
    pub expired: bool,
    /// When it was made.
    pub created_at: Option<SystemTime>,
    /// When it goes.
    pub expires_at: Option<SystemTime>,
}

/// A published release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Its name, else its tag.
    pub name: String,
    /// Its tag.
    pub tag: String,
    /// A pre-release.
    pub prerelease: bool,
    /// When it was published.
    pub published_at: Option<SystemTime>,
    /// Its page.
    pub url: String,
}

/// A reaction GitHub offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reaction {
    /// Thumbs up.
    PlusOne,
    /// Thumbs down.
    MinusOne,
    /// Laugh.
    Laugh,
    /// Hooray.
    Hooray,
    /// Confused.
    Confused,
    /// Heart.
    Heart,
    /// Rocket.
    Rocket,
    /// Eyes.
    Eyes,
}

impl Reaction {
    /// Every reaction, in GitHub's order.
    pub const ALL: [Reaction; 8] = [
        Self::PlusOne,
        Self::MinusOne,
        Self::Laugh,
        Self::Hooray,
        Self::Confused,
        Self::Heart,
        Self::Rocket,
        Self::Eyes,
    ];

    /// The API's name for it.
    pub fn as_param(self) -> &'static str {
        match self {
            Self::PlusOne => "+1",
            Self::MinusOne => "-1",
            Self::Laugh => "laugh",
            Self::Hooray => "hooray",
            Self::Confused => "confused",
            Self::Heart => "heart",
            Self::Rocket => "rocket",
            Self::Eyes => "eyes",
        }
    }

    /// How it shows.
    pub fn emoji(self) -> &'static str {
        match self {
            Self::PlusOne => "\u{1F44D}",
            Self::MinusOne => "\u{1F44E}",
            Self::Laugh => "\u{1F604}",
            Self::Hooray => "\u{1F389}",
            Self::Confused => "\u{1F615}",
            Self::Heart => "\u{2764}\u{FE0F}",
            Self::Rocket => "\u{1F680}",
            Self::Eyes => "\u{1F440}",
        }
    }
}

/// A review conversation on diff lines, as the host groups it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewThread {
    /// The host's id for the thread (a GraphQL node id on GitHub).
    pub id: String,
    /// Marked resolved.
    pub resolved: bool,
    /// The comments in it, by their REST ids, oldest first.
    pub comments: Vec<u64>,
}

/// A comment to put on a pull request's diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewReviewComment {
    /// The commit it is on: the head the diff was read at.
    pub commit: String,
    /// The file, as the pull request names it.
    pub path: String,
    /// The (last) line it is on.
    pub line: u64,
    /// The first line, for a comment on several lines.
    pub start_line: Option<u64>,
    /// `RIGHT` for the new side (added or context lines), `LEFT` for the old.
    pub side: &'static str,
    /// Markdown.
    pub body: String,
}

/// Changes to an issue or a pull request's issue side; `None` leaves a
/// field as it is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IssueEdit {
    /// A new title.
    pub title: Option<String>,
    /// A new description.
    pub body: Option<String>,
    /// The labels, all of them.
    pub labels: Option<Vec<String>>,
    /// The assignees, all of them.
    pub assignees: Option<Vec<String>>,
    /// The milestone by number; `Some(None)` clears it.
    pub milestone: Option<Option<u64>>,
}

/// A milestone of a repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Milestone {
    /// Its number.
    pub number: u64,
    /// Its title.
    pub title: String,
}

/// What a comment is on: the conversation, or a diff line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommentKind {
    /// A conversation comment (an issue comment).
    Issue,
    /// A comment on a diff line.
    Review,
}

/// A GitHub Actions workflow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workflow {
    /// Its id.
    pub id: u64,
    /// Its name.
    pub name: String,
    /// Its file, such as `.github/workflows/ci.yml`.
    pub path: String,
    /// It is turned on.
    pub active: bool,
}

/// An input a workflow takes when started by hand.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkflowInput {
    /// Its name.
    pub name: String,
    /// What it is for.
    pub description: Option<String>,
    /// It must be given.
    pub required: bool,
    /// Its default.
    pub default: Option<String>,
    /// `string`, `boolean`, `choice`, `number` or `environment`.
    pub kind: String,
    /// The choices, for a `choice` input.
    pub options: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_summary_put_failures_first_then_pending_then_success() {
        assert_eq!(CheckSummary::default().state(), CheckState::None);
        assert_eq!(
            CheckSummary {
                passed: 2,
                skipped: 1,
                ..Default::default()
            }
            .state(),
            CheckState::Success
        );
        assert_eq!(
            CheckSummary {
                passed: 2,
                pending: 1,
                ..Default::default()
            }
            .state(),
            CheckState::Pending
        );
        assert_eq!(
            CheckSummary {
                passed: 2,
                pending: 1,
                failed: 1,
                ..Default::default()
            }
            .state(),
            CheckState::Failure
        );
        assert_eq!(
            CheckSummary {
                passed: 2,
                failed: 1,
                pending: 1,
                skipped: 3
            }
            .total(),
            7
        );
    }

    #[test]
    fn check_state_maps_statuses_and_conclusions() {
        for (status, conclusion, expected) in [
            (
                RunStatus::Completed,
                Some(RunConclusion::Success),
                CheckState::Success,
            ),
            (
                RunStatus::Completed,
                Some(RunConclusion::Neutral),
                CheckState::Success,
            ),
            (
                RunStatus::Completed,
                Some(RunConclusion::Skipped),
                CheckState::Success,
            ),
            (
                RunStatus::Completed,
                Some(RunConclusion::Failure),
                CheckState::Failure,
            ),
            (
                RunStatus::Completed,
                Some(RunConclusion::TimedOut),
                CheckState::Failure,
            ),
            (
                RunStatus::Completed,
                Some(RunConclusion::Cancelled),
                CheckState::Failure,
            ),
            (
                RunStatus::Completed,
                Some(RunConclusion::ActionRequired),
                CheckState::Failure,
            ),
            (
                RunStatus::Completed,
                Some(RunConclusion::Other),
                CheckState::Failure,
            ),
            (RunStatus::Completed, None, CheckState::Failure),
            (RunStatus::Queued, None, CheckState::Pending),
            (RunStatus::Waiting, None, CheckState::Pending),
            (RunStatus::InProgress, None, CheckState::Pending),
            (RunStatus::Unknown, None, CheckState::Pending),
        ] {
            assert_eq!(
                check_state(status, conclusion),
                expected,
                "{status:?} {conclusion:?}"
            );
        }
    }

    fn check_run(details_url: Option<&str>) -> CheckRun {
        CheckRun {
            id: 1,
            name: "build".to_owned(),
            status: RunStatus::Completed,
            conclusion: Some(RunConclusion::Success),
            started_at: None,
            completed_at: None,
            url: None,
            details_url: details_url.map(str::to_owned),
            app: None,
        }
    }

    #[test]
    fn a_check_run_finds_its_actions_run_id_in_its_details_url() {
        assert_eq!(
            check_run(Some("https://github.com/o/r/actions/runs/123/job/456")).actions_run(),
            Some(123)
        );
        assert_eq!(
            check_run(Some("https://github.com/o/r/actions/runs/123")).actions_run(),
            Some(123)
        );
        assert_eq!(
            check_run(Some("https://ci.example.com/build/7")).actions_run(),
            None
        );
        assert_eq!(
            check_run(Some(
                "https://github.com/o/r/actions/runs/not-a-number/job/1"
            ))
            .actions_run(),
            None
        );
        assert_eq!(check_run(None).actions_run(), None);
    }

    #[test]
    fn every_reaction_has_a_distinct_param_and_emoji() {
        assert_eq!(Reaction::ALL.len(), 8);
        let params: std::collections::HashSet<&str> = Reaction::ALL
            .iter()
            .map(|reaction| reaction.as_param())
            .collect();
        let emojis: std::collections::HashSet<&str> = Reaction::ALL
            .iter()
            .map(|reaction| reaction.emoji())
            .collect();
        assert_eq!(params.len(), 8);
        assert_eq!(emojis.len(), 8);
        assert_eq!(Reaction::PlusOne.as_param(), "+1");
        assert_eq!(Reaction::MinusOne.as_param(), "-1");
    }
}
