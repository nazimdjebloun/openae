//! openAE's forge layer: what a code host offers (pull requests, issues, CI,
//! notifications), as plain types and the [`Forge`] trait. GitHub is the
//! first host (`github`); the types keep a host field so GitHub
//! Enterprise, or another forge, fits without new domain types.
//!
//! Nothing here touches the network. Remote state changes reach the app as
//! [`Invalidation`]s: "this part may be stale, read it again". Polling makes
//! them today; a relay fed by webhooks ([`RemoteEventSource`]) will make the
//! same ones later, and the app reads the authoritative state either way.

mod error;
mod events;
mod link;
mod model;
mod remote;
mod time;

pub use error::ForgeError;
pub use events::{Invalidation, RemoteEventSource, Sink, SourceStatus};
pub use link::{WebItem, WebLink};
pub use model::{
    Account, Annotation, AnnotationLevel, Artifact, Capabilities, CheckRun, CheckState,
    CheckSummary, CommentKind, Fetched, ForgeCommit, Issue, IssueEdit, IssueState, Job, JobStep,
    Label, Milestone, NewReviewComment, Notification, NotificationSubject, PrCommit, PrFile,
    PrFileStatus, PrState, PullRequest, Reaction, Readme, Release, RepoKey, Repository, Review,
    ReviewComment, ReviewState, ReviewThread, RunConclusion, RunStatus, Workflow, WorkflowInput,
    WorkflowRun, check_state,
};
pub use remote::{RemoteRepo, parse_remote};
pub use time::parse_time;

/// What is left of the account's request budget, as the host last said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimit {
    /// Requests left until `reset`.
    pub remaining: u32,
    /// Requests allowed per window.
    pub limit: u32,
    /// When the budget fills up again.
    pub reset: std::time::SystemTime,
}

/// One code host's API, as the app reads it. Calls block: the app runs them
/// on its background executor. Lists come newest-updated first.
///
/// `etag` is the tag the last read of the same list returned: when nothing
/// changed the host answers [`Fetched::NotModified`], which costs no rate
/// limit on GitHub.
pub trait Forge: Send + Sync {
    /// The host, such as `github.com`.
    fn host(&self) -> &str;

    /// The request budget, from the last answer that carried it; `None`
    /// before any did, or for a host that doesn't say.
    fn rate_limit(&self) -> Option<RateLimit> {
        None
    }

    /// Forgets the connections kept open, so that the next calls make new
    /// ones: one that has died keeps whoever uses it waiting for nothing.
    /// Calls under way carry on. Doesn't block.
    fn reconnect(&self) {}

    /// What this host and sign-in can do.
    fn capabilities(&self) -> Capabilities;

    /// The signed-in account.
    fn account(&self) -> Result<Account, ForgeError>;

    /// The repo's metadata and what the account may do there.
    fn repository(&self, repo: &RemoteRepo) -> Result<Repository, ForgeError>;

    /// Pull requests in `state` (open, closed, or all).
    fn pull_requests(
        &self,
        repo: &RemoteRepo,
        state: ListState,
        etag: Option<&str>,
    ) -> Result<Fetched<Vec<PullRequest>>, ForgeError>;

    /// The first rows of [`Forge::pull_requests`], to show while the whole
    /// list is read. Empty from a host that has no quicker way to them.
    fn newest_pull_requests(
        &self,
        _repo: &RemoteRepo,
        _state: ListState,
    ) -> Result<Vec<PullRequest>, ForgeError> {
        Ok(Vec::new())
    }

    /// The latest pull requests from `branch` of the repo itself, in any
    /// state, newest first.
    fn branch_pull_requests(
        &self,
        repo: &RemoteRepo,
        branch: &str,
    ) -> Result<Vec<PullRequest>, ForgeError>;

    /// One pull request, with its body and merge state.
    fn pull_request(&self, repo: &RemoteRepo, number: u64) -> Result<PullRequest, ForgeError>;

    /// The files a pull request changes, with their patches where the host
    /// gives them.
    fn pull_request_files(&self, repo: &RemoteRepo, number: u64)
    -> Result<Vec<PrFile>, ForgeError>;

    /// Issues in `state`, pull requests left out.
    fn issues(
        &self,
        repo: &RemoteRepo,
        state: ListState,
        etag: Option<&str>,
    ) -> Result<Fetched<Vec<Issue>>, ForgeError>;

    /// The first rows of [`Forge::issues`], to show while the whole list is
    /// read. Empty from a host that has no quicker way to them.
    fn newest_issues(
        &self,
        _repo: &RemoteRepo,
        _state: ListState,
    ) -> Result<Vec<Issue>, ForgeError> {
        Ok(Vec::new())
    }

    /// One issue, with its body.
    fn issue(&self, repo: &RemoteRepo, number: u64) -> Result<Issue, ForgeError>;

    /// An issue's or pull request's comments, oldest first.
    fn comments(&self, repo: &RemoteRepo, number: u64) -> Result<Vec<Comment>, ForgeError>;

    /// A pull request's reviews, oldest first.
    fn reviews(&self, repo: &RemoteRepo, number: u64) -> Result<Vec<Review>, ForgeError>;

    /// The comments on lines of a pull request's diff, oldest first.
    fn review_comments(
        &self,
        repo: &RemoteRepo,
        number: u64,
    ) -> Result<Vec<ReviewComment>, ForgeError>;

    /// A pull request's commits, oldest first.
    fn pull_request_commits(
        &self,
        repo: &RemoteRepo,
        number: u64,
    ) -> Result<Vec<PrCommit>, ForgeError>;

    /// One commit in full: its message, author and changed files.
    fn commit(&self, repo: &RemoteRepo, sha: &str) -> Result<ForgeCommit, ForgeError>;

    /// One CI run.
    fn workflow_run(&self, repo: &RemoteRepo, id: u64) -> Result<WorkflowRun, ForgeError>;

    /// A CI run's jobs, with their steps.
    fn run_jobs(&self, repo: &RemoteRepo, run: u64) -> Result<Vec<Job>, ForgeError>;

    /// A job's whole log, as plain text, each line stamped with its time.
    fn job_log(&self, repo: &RemoteRepo, job: u64) -> Result<String, ForgeError>;

    /// The files a CI run kept.
    fn run_artifacts(&self, repo: &RemoteRepo, run: u64) -> Result<Vec<Artifact>, ForgeError>;

    /// Each check on a commit.
    fn check_runs(&self, repo: &RemoteRepo, sha: &str) -> Result<Vec<CheckRun>, ForgeError>;

    /// The notes a check left on files' lines.
    fn annotations(&self, repo: &RemoteRepo, check: u64) -> Result<Vec<Annotation>, ForgeError>;

    /// The repo's languages, by bytes, most first.
    fn languages(&self, repo: &RemoteRepo) -> Result<Vec<(String, u64)>, ForgeError>;

    /// The newest release that isn't a draft, if any.
    fn latest_release(&self, repo: &RemoteRepo) -> Result<Option<Release>, ForgeError>;

    /// The README, as Markdown and its path, if the repo has one.
    fn readme(&self, repo: &RemoteRepo) -> Result<Option<Readme>, ForgeError>;

    // Writes ------------------------------------------------------------------

    /// Comments on an issue or pull request's conversation.
    fn add_comment(
        &self,
        repo: &RemoteRepo,
        number: u64,
        body: &str,
    ) -> Result<Comment, ForgeError>;

    /// Reviews a pull request: approves, asks for changes, or comments.
    fn submit_review(
        &self,
        repo: &RemoteRepo,
        number: u64,
        verdict: ReviewVerdict,
        body: &str,
    ) -> Result<Review, ForgeError>;

    /// Merges a pull request, if its head is still `head_sha`.
    fn merge_pull_request(
        &self,
        repo: &RemoteRepo,
        number: u64,
        method: MergeMethod,
        head_sha: &str,
    ) -> Result<(), ForgeError>;

    /// Closes or reopens a pull request.
    fn set_pull_open(&self, repo: &RemoteRepo, number: u64, open: bool) -> Result<(), ForgeError>;

    /// Closes (as `reason`) or reopens an issue.
    fn set_issue_open(
        &self,
        repo: &RemoteRepo,
        number: u64,
        open: bool,
        reason: CloseReason,
    ) -> Result<(), ForgeError>;

    /// Opens an issue.
    fn create_issue(&self, repo: &RemoteRepo, title: &str, body: &str)
    -> Result<Issue, ForgeError>;

    /// Opens a pull request from `head` into `base`.
    fn create_pull_request(
        &self,
        repo: &RemoteRepo,
        new: &NewPullRequest,
    ) -> Result<PullRequest, ForgeError>;

    /// Runs a finished CI run again: every job, or the failed ones.
    fn rerun(&self, repo: &RemoteRepo, run: u64, failed_only: bool) -> Result<(), ForgeError>;

    /// Runs one finished job again.
    fn rerun_job(&self, repo: &RemoteRepo, job: u64) -> Result<(), ForgeError>;

    /// Stops a CI run in progress.
    fn cancel_run(&self, repo: &RemoteRepo, run: u64) -> Result<(), ForgeError>;

    /// An artifact's files, as a zip.
    fn download_artifact(&self, repo: &RemoteRepo, artifact: u64) -> Result<Vec<u8>, ForgeError>;

    /// Recent CI runs, on `branch` if given.
    fn workflow_runs(
        &self,
        repo: &RemoteRepo,
        branch: Option<&str>,
        etag: Option<&str>,
    ) -> Result<Fetched<Vec<WorkflowRun>>, ForgeError>;

    /// The checks on a commit, summed up.
    fn checks(&self, repo: &RemoteRepo, sha: &str) -> Result<CheckSummary, ForgeError>;

    /// The account's notifications, unread first; `all` includes read ones.
    fn notifications(
        &self,
        all: bool,
        etag: Option<&str>,
    ) -> Result<Fetched<Vec<Notification>>, ForgeError>;

    /// Marks a notification thread read.
    fn mark_read(&self, thread: &str) -> Result<(), ForgeError>;

    // Review comments and threads ---------------------------------------------

    /// Comments on a line (or lines) of a pull request's diff.
    fn add_review_comment(
        &self,
        repo: &RemoteRepo,
        number: u64,
        new: &NewReviewComment,
    ) -> Result<ReviewComment, ForgeError>;

    /// Answers a comment on the diff, in its thread.
    fn reply_review_comment(
        &self,
        repo: &RemoteRepo,
        number: u64,
        comment: u64,
        body: &str,
    ) -> Result<ReviewComment, ForgeError>;

    /// The pull request's review threads, with whether each is resolved.
    fn review_threads(
        &self,
        repo: &RemoteRepo,
        number: u64,
    ) -> Result<Vec<ReviewThread>, ForgeError>;

    /// Marks a review thread resolved, or not.
    fn set_thread_resolved(&self, thread: &str, resolved: bool) -> Result<(), ForgeError>;

    /// Changes the text of a comment.
    fn edit_comment(
        &self,
        repo: &RemoteRepo,
        kind: CommentKind,
        id: u64,
        body: &str,
    ) -> Result<(), ForgeError>;

    /// Deletes a comment.
    fn delete_comment(
        &self,
        repo: &RemoteRepo,
        kind: CommentKind,
        id: u64,
    ) -> Result<(), ForgeError>;

    /// Reacts to a comment.
    fn react(
        &self,
        repo: &RemoteRepo,
        kind: CommentKind,
        id: u64,
        reaction: Reaction,
    ) -> Result<(), ForgeError>;

    // Files on a branch --------------------------------------------------------

    /// A file's text on `branch`, with the host's id for that version.
    fn file_text(
        &self,
        repo: &RemoteRepo,
        path: &str,
        branch: &str,
    ) -> Result<(String, String), ForgeError>;

    /// A file's raw bytes on `branch`, such as a picture a README links to.
    /// `None` reads the repo's default branch.
    fn file_bytes(
        &self,
        repo: &RemoteRepo,
        path: &str,
        branch: Option<&str>,
    ) -> Result<Vec<u8>, ForgeError>;

    /// A picture from GitHub's own image hosts, such as a user's attachment.
    fn image_bytes(&self, url: &str) -> Result<Vec<u8>, ForgeError>;

    /// Commits `text` as `path` on `branch`, over the version `sha`.
    fn commit_file(
        &self,
        repo: &RemoteRepo,
        path: &str,
        branch: &str,
        sha: &str,
        text: &str,
        message: &str,
    ) -> Result<(), ForgeError>;

    // Editing issues and pull requests -----------------------------------------

    /// Changes an issue's (or pull request's) title, body, labels,
    /// assignees or milestone.
    fn edit_issue(
        &self,
        repo: &RemoteRepo,
        number: u64,
        edit: &IssueEdit,
    ) -> Result<(), ForgeError>;

    /// The labels the repo has.
    fn labels(&self, repo: &RemoteRepo) -> Result<Vec<Label>, ForgeError>;

    /// Who issues in the repo may be assigned to.
    fn assignable(&self, repo: &RemoteRepo) -> Result<Vec<String>, ForgeError>;

    /// The repo's open milestones.
    fn milestones(&self, repo: &RemoteRepo) -> Result<Vec<Milestone>, ForgeError>;

    /// Asks `add` for review and stops asking `remove`.
    fn set_reviewers(
        &self,
        repo: &RemoteRepo,
        number: u64,
        add: &[String],
        remove: &[String],
    ) -> Result<(), ForgeError>;

    /// Turns a pull request into a draft, or marks it ready for review.
    fn set_draft(&self, repo: &RemoteRepo, number: u64, draft: bool) -> Result<(), ForgeError>;

    /// Merges the base into the pull request's head, if the head is still
    /// `head_sha`.
    fn update_branch(
        &self,
        repo: &RemoteRepo,
        number: u64,
        head_sha: &str,
    ) -> Result<(), ForgeError>;

    /// Deletes a branch of the repo.
    fn delete_branch(&self, repo: &RemoteRepo, branch: &str) -> Result<(), ForgeError>;

    /// Whether a branch is still on the repo.
    fn branch_exists(&self, repo: &RemoteRepo, branch: &str) -> Result<bool, ForgeError>;

    // Workflows ----------------------------------------------------------------

    /// The repo's Actions workflows.
    fn workflows(&self, repo: &RemoteRepo) -> Result<Vec<Workflow>, ForgeError>;

    /// The inputs a workflow takes when started by hand, read from its file
    /// on `branch`; `None` when it can't be started by hand.
    fn workflow_inputs(
        &self,
        repo: &RemoteRepo,
        workflow: &Workflow,
        branch: &str,
    ) -> Result<Option<Vec<WorkflowInput>>, ForgeError>;

    /// Starts a workflow by hand on `branch`.
    fn dispatch_workflow(
        &self,
        repo: &RemoteRepo,
        workflow: u64,
        branch: &str,
        inputs: &[(String, String)],
    ) -> Result<(), ForgeError>;
}

/// Which issues or pull requests a list holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ListState {
    /// Open only.
    #[default]
    Open,
    /// Closed (and, for pull requests, merged) only.
    Closed,
    /// Both.
    All,
}

impl ListState {
    /// The REST API's `state` parameter.
    pub fn as_param(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::All => "all",
        }
    }
}

/// One comment on an issue or pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    /// The host's id for it.
    pub id: u64,
    /// Who wrote it.
    pub author: String,
    /// Markdown, as written.
    pub body: String,
    /// When it was written.
    pub created_at: Option<std::time::SystemTime>,
    /// Where it is on the web.
    pub url: String,
    /// Reactions, as (reaction, count), zeros left out.
    pub reactions: Vec<(Reaction, u64)>,
}

/// How a pull request merges into its base.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MergeMethod {
    /// A merge commit.
    #[default]
    Merge,
    /// One commit with all the changes.
    Squash,
    /// Each commit replayed onto the base.
    Rebase,
}

impl MergeMethod {
    /// The REST API's `merge_method`.
    pub fn as_param(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        }
    }
}

/// A review's verdict, as sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewVerdict {
    /// Approve.
    Approve,
    /// Ask for changes.
    RequestChanges,
    /// Comment without a verdict.
    Comment,
}

/// Why an issue closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CloseReason {
    /// Done.
    #[default]
    Completed,
    /// Won't be done.
    NotPlanned,
}

/// A pull request to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPullRequest {
    /// Its title.
    pub title: String,
    /// Markdown.
    pub body: String,
    /// The branch it merges from, on the same repo.
    pub head: String,
    /// The branch it merges into.
    pub base: String,
    /// Opened as a draft.
    pub draft: bool,
}
