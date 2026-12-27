//! A made-up GitHub repo for the design-system gallery: pull requests, CI
//! runs, issues and an inbox in every state the views draw, read through
//! the same [`Forge`] the real ones come through. Reads take a moment, so
//! the loading states show; writes are refused, so nothing looks done that
//! isn't.

use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime};

use forge::{
    Account, Annotation, AnnotationLevel, Artifact, Capabilities, CheckRun, CheckState,
    CheckSummary, CloseReason, Comment, CommentKind, Fetched, Forge, ForgeCommit, ForgeError,
    Issue, IssueEdit, IssueState, Job, JobStep, Label, ListState, MergeMethod, Milestone,
    NewPullRequest, NewReviewComment, Notification, NotificationSubject, PrCommit, PrFile,
    PrFileStatus, PrState, PullRequest, Reaction, Readme, Release, RemoteRepo, Repository, Review,
    ReviewComment, ReviewState, ReviewThread, ReviewVerdict, RunConclusion, RunStatus, Workflow,
    WorkflowInput, WorkflowRun,
};

/// The signed-in login of the sample.
pub(super) const LOGIN: &str = "mara";
/// The branch the sample has checked out.
pub(crate) const BRANCH: &str = "mara/session-resume";
/// The sample's pull request and CI run worth opening first.
pub(crate) const PULL: u64 = 214;
pub(crate) const FAILED_RUN: u64 = 9002;
pub(crate) const RUNNING_RUN: u64 = 9001;

const HEAD: &str = "8f3c1d90aa4be2716f05c3d2b7e94a1058cc7e21";
const WEB: &str = "https://github.com/openae-samples/harbor";

/// How long a read takes: long enough to see the loading state.
const READ: Duration = Duration::from_millis(450);

pub(super) struct SampleForge;

/// The client and account of the sample.
pub(super) fn forge() -> (Arc<dyn Forge>, Account) {
    (Arc::new(SampleForge), account())
}

pub(super) fn remote() -> RemoteRepo {
    RemoteRepo {
        host: "github.com".into(),
        owner: "openae-samples".into(),
        name: "harbor".into(),
    }
}

fn account() -> Account {
    Account {
        login: LOGIN.into(),
        name: Some("Mara".into()),
        avatar_url: None,
        kind: "User".into(),
        host: "github.com".into(),
    }
}

fn read<T>(value: T) -> Result<T, ForgeError> {
    std::thread::sleep(READ);
    Ok(value)
}

fn fresh<T>(value: T) -> Result<Fetched<T>, ForgeError> {
    read(Fetched::Fresh { value, etag: None })
}

fn refused<T>() -> Result<T, ForgeError> {
    std::thread::sleep(READ);
    Err(ForgeError::Forbidden(
        "this is sample data, nothing is sent".into(),
    ))
}

/// When the sample was first looked at. Every time in it counts from here,
/// so a log read later still lines up with the steps read before it.
static NOW: LazyLock<SystemTime> = LazyLock::new(SystemTime::now);

fn ago(seconds: u64) -> Option<SystemTime> {
    NOW.checked_sub(Duration::from_secs(seconds))
}

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

fn label(name: &str, color: &str) -> Label {
    Label {
        name: name.into(),
        color: color.into(),
    }
}

fn labels() -> Vec<Label> {
    vec![
        label("sessions", "5e8bff"),
        label("needs tests", "f2b705"),
        label("bug", "d73a4a"),
        label("ci", "8b5cf6"),
        label("docs", "2da44e"),
    ]
}

/// One pull request; the caller changes what differs.
fn pull(number: u64, title: &str, author: &str, branch: &str, updated: u64) -> PullRequest {
    PullRequest {
        number,
        title: title.into(),
        state: PrState::Open,
        draft: false,
        author: author.into(),
        base: "main".into(),
        head: branch.into(),
        head_branch: branch.into(),
        head_sha: format!("{number:0>4}c4e1f0b27d9a6835e1c0d4b7a2f96835e1c0"),
        labels: Vec::new(),
        reviewers: Vec::new(),
        assignees: Vec::new(),
        milestone: None,
        body: Some("Sample pull request.".into()),
        merge_state: Some("clean".into()),
        commits: Some(1),
        additions: Some(24),
        deletions: Some(9),
        changed_files: Some(2),
        comments: Some(1),
        created_at: ago(updated + 2 * DAY),
        updated_at: ago(updated),
        url: format!("{WEB}/pull/{number}"),
    }
}

fn pulls() -> Vec<PullRequest> {
    let mut all = labels();
    all.truncate(2);
    vec![
        PullRequest {
            head_sha: HEAD.into(),
            labels: all,
            reviewers: vec!["tove".into()],
            assignees: vec![LOGIN.into()],
            milestone: Some("0.9".into()),
            body: Some(BODY.into()),
            merge_state: Some("blocked".into()),
            commits: Some(5),
            additions: Some(41),
            deletions: Some(8),
            changed_files: Some(4),
            comments: Some(3),
            ..pull(
                PULL,
                "Resume a session after the connection drops",
                LOGIN,
                BRANCH,
                12 * MINUTE,
            )
        },
        PullRequest {
            labels: vec![label("ci", "8b5cf6")],
            ..pull(
                213,
                "Cache the toolchain between CI jobs",
                "ilya",
                "ilya/ci-cache",
                HOUR,
            )
        },
        PullRequest {
            draft: true,
            ..pull(
                211,
                "Move the scheduler onto its own thread, and give every queue a name it can be told apart by",
                LOGIN,
                "mara/scheduler",
                5 * HOUR,
            )
        },
        PullRequest {
            reviewers: vec![LOGIN.into()],
            labels: vec![label("docs", "2da44e")],
            ..pull(
                208,
                "Explain the retry budget in the handbook",
                "tove",
                "tove/retry-docs",
                DAY,
            )
        },
        pull(
            205,
            "Bump tokio to 1.48",
            "dependabot[bot]",
            "deps/tokio",
            3 * DAY,
        ),
        PullRequest {
            state: PrState::Merged,
            ..pull(
                201,
                "Drop the old wire format",
                "ilya",
                "ilya/wire-v1",
                4 * DAY,
            )
        },
        PullRequest {
            state: PrState::Closed,
            ..pull(
                198,
                "Try a lock-free queue",
                LOGIN,
                "mara/lock-free",
                9 * DAY,
            )
        },
    ]
}

const BODY: &str = "\
A dropped connection used to end the session. Now the client keeps its \
**resume token** and asks for the same session back.

- The server holds a session for 90 seconds after its socket goes away
- A resumed session replays what the client hasn't acknowledged
- Past the window the client starts over, as before

```rust
let session = client.resume(token).await?;
```

Closes #187.";

fn files() -> Vec<PrFile> {
    vec![
        PrFile {
            path: "src/session/resume.rs".into(),
            previous_path: None,
            status: PrFileStatus::Added,
            additions: 28,
            deletions: 0,
            patch: Some(RESUME.into()),
        },
        PrFile {
            path: "src/session/mod.rs".into(),
            previous_path: None,
            status: PrFileStatus::Modified,
            additions: 9,
            deletions: 6,
            patch: Some(SESSION.into()),
        },
        PrFile {
            path: "tests/reconnect.rs".into(),
            previous_path: Some("tests/drop.rs".into()),
            status: PrFileStatus::Renamed,
            additions: 4,
            deletions: 2,
            patch: Some(TESTS.into()),
        },
        PrFile {
            path: "assets/session-flow.png".into(),
            previous_path: None,
            status: PrFileStatus::Added,
            additions: 0,
            deletions: 0,
            patch: None,
        },
    ]
}

const RESUME: &str = "\
@@ -0,0 +1,28 @@
+//! Getting a session back after its socket went away.
+
+use std::time::{Duration, Instant};
+
+/// How long a session waits for its client.
+const WINDOW: Duration = Duration::from_secs(90);
+
+/// What a client shows to get its session back.
+pub struct ResumeToken {
+    session: SessionId,
+    acknowledged: u64,
+}
+
+/// A session whose socket is gone.
+pub struct Parked {
+    session: Session,
+    since: Instant,
+}
+
+impl Parked {
+    pub fn resume(self, token: &ResumeToken) -> Result<Session, Expired> {
+        if self.since.elapsed() > WINDOW {
+            return Err(Expired);
+        }
+        self.session.replay_after(token.acknowledged);
+        Ok(self.session)
+    }
+}";

const SESSION: &str = "\
@@ -12,13 +12,16 @@ pub struct Sessions {
     live: HashMap<SessionId, Session>,
+    parked: HashMap<SessionId, Parked>,
 }

 impl Sessions {
     /// The socket of `id` went away.
     pub fn dropped(&mut self, id: SessionId) {
-        self.live.remove(&id);
+        if let Some(session) = self.live.remove(&id) {
+            self.parked.insert(id, Parked::now(session));
+        }
     }

-    pub fn open(&mut self, client: Client) -> SessionId {
-        let id = SessionId::next();
-        self.live.insert(id, Session::new(client));
-        id
+    pub fn open(&mut self, client: Client, token: Option<ResumeToken>) -> SessionId {
+        match token.and_then(|token| self.take_back(&token)) {
+            Some(id) => id,
+            None => self.start(client),
+        }
     }
-";

const TESTS: &str = "\
@@ -3,7 +3,9 @@ use harbor::testing::Server;
 #[test]
-fn a_dropped_socket_ends_the_session() {
+fn a_dropped_socket_parks_the_session() {
     let server = Server::start();
     let client = server.connect();
     client.cut();
-    assert_eq!(server.sessions(), 0);
+    assert_eq!(server.sessions(), 1);
+    let back = client.reconnect();
+    assert_eq!(back.session(), client.session());
 }";

fn commit(sha: &str, title: &str, author: &str, seconds: u64) -> PrCommit {
    PrCommit {
        sha: sha.into(),
        title: title.into(),
        author: author.into(),
        authored_at: ago(seconds),
        url: format!("{WEB}/commit/{sha}"),
    }
}

fn commits() -> Vec<PrCommit> {
    vec![
        commit(
            "1a7be02c9940d1f3a55be2716f05c3d2b7e94a10",
            "Park a session when its socket goes away",
            LOGIN,
            2 * DAY + 3 * HOUR,
        ),
        commit(
            "5c09d3ee17b4be2716f05c3d2b7e94a1058cc7e2",
            "Hand out resume tokens",
            LOGIN,
            2 * DAY + HOUR,
        ),
        commit(
            "b1d4470f20c6be2716f05c3d2b7e94a1058cc7e2",
            "Replay what the client hasn't acknowledged",
            LOGIN,
            DAY + 4 * HOUR,
        ),
        commit(
            "e60a92b8d311be2716f05c3d2b7e94a1058cc7e2",
            "Rename the drop test to what it checks now",
            "ilya",
            3 * HOUR,
        ),
        commit(
            HEAD,
            "Give up on a session after 90 seconds",
            LOGIN,
            12 * MINUTE,
        ),
    ]
}

fn step(number: u64, name: &str, start: u64, end: u64, conclusion: RunConclusion) -> JobStep {
    JobStep {
        number,
        name: name.into(),
        status: RunStatus::Completed,
        conclusion: Some(conclusion),
        started_at: ago(start),
        completed_at: ago(end),
    }
}

fn job(id: u64, name: &str, start: u64, end: u64, conclusion: RunConclusion) -> Job {
    Job {
        id,
        name: name.into(),
        status: RunStatus::Completed,
        conclusion: Some(conclusion),
        started_at: ago(start),
        completed_at: ago(end),
        url: Some(format!("{WEB}/actions/runs/{FAILED_RUN}/job/{id}")),
        steps: vec![
            step(1, "Set up job", start, start - 3, RunConclusion::Success),
            step(
                2,
                "Check out the code",
                start - 3,
                start - 8,
                RunConclusion::Success,
            ),
            step(
                3,
                "Restore the cache",
                start - 8,
                start - 21,
                RunConclusion::Success,
            ),
            step(4, "Run tests", start - 21, end + 2, conclusion),
            step(5, "Upload the report", end + 2, end, RunConclusion::Success),
        ],
        runner: Some("ubuntu-24.04".into()),
    }
}

fn failed_jobs() -> Vec<Job> {
    let base = 12 * MINUTE;
    let skipped = Job {
        steps: Vec::new(),
        runner: None,
        ..job(
            74,
            "Publish the preview",
            base,
            base,
            RunConclusion::Skipped,
        )
    };
    vec![
        job(71, "Lint", base, base - 48, RunConclusion::Success),
        job(
            72,
            "Test (ubuntu, stable)",
            base,
            base - 214,
            RunConclusion::Failure,
        ),
        job(
            73,
            "Test (windows, stable)",
            base,
            base - 312,
            RunConclusion::Success,
        ),
        skipped,
    ]
}

fn running_jobs() -> Vec<Job> {
    let base = 2 * MINUTE;
    let mut going = job(82, "Test (ubuntu, stable)", base, 0, RunConclusion::Success);
    going.status = RunStatus::InProgress;
    going.conclusion = None;
    going.completed_at = None;
    for step in &mut going.steps[3..] {
        step.status = RunStatus::Queued;
        step.conclusion = None;
        step.completed_at = None;
    }
    going.steps[3].status = RunStatus::InProgress;
    going.steps[4].started_at = None;
    let mut waiting = job(
        83,
        "Test (windows, stable)",
        base,
        0,
        RunConclusion::Success,
    );
    waiting.status = RunStatus::Queued;
    waiting.conclusion = None;
    waiting.started_at = None;
    waiting.completed_at = None;
    waiting.runner = None;
    waiting.steps.clear();
    vec![
        job(81, "Lint", base, base - 44, RunConclusion::Success),
        going,
        waiting,
    ]
}

fn run(id: u64, title: &str, branch: &str, number: u64, seconds: u64, took: u64) -> WorkflowRun {
    WorkflowRun {
        id,
        name: "CI".into(),
        title: title.into(),
        number,
        branch: Some(branch.into()),
        sha: HEAD.into(),
        event: "pull_request".into(),
        actor: Some(LOGIN.into()),
        status: RunStatus::Completed,
        conclusion: Some(RunConclusion::Success),
        started_at: ago(seconds),
        updated_at: ago(seconds.saturating_sub(took)),
        url: format!("{WEB}/actions/runs/{id}"),
        workflow_path: Some(".github/workflows/ci.yml".into()),
        attempt: 1,
        commit_message: Some("Give up on a session after 90 seconds".into()),
        pulls: Vec::new(),
    }
}

fn runs() -> Vec<WorkflowRun> {
    vec![
        WorkflowRun {
            conclusion: Some(RunConclusion::Failure),
            attempt: 2,
            pulls: vec![PULL],
            ..run(
                FAILED_RUN,
                "Resume a session after the connection drops",
                BRANCH,
                1482,
                12 * MINUTE,
                326,
            )
        },
        WorkflowRun {
            status: RunStatus::InProgress,
            conclusion: None,
            actor: Some("ilya".into()),
            pulls: vec![213],
            sha: format!("{:0>4}c4e1f0b27d9a6835e1c0d4b7a2f96835e1c0", 213),
            ..run(
                RUNNING_RUN,
                "Cache the toolchain between CI jobs",
                "ilya/ci-cache",
                1483,
                2 * MINUTE,
                0,
            )
        },
        WorkflowRun {
            status: RunStatus::Queued,
            conclusion: None,
            name: "Nightly".into(),
            event: "schedule".into(),
            actor: None,
            ..run(9003, "Nightly", "main", 311, 30, 0)
        },
        WorkflowRun {
            event: "push".into(),
            actor: Some("ilya".into()),
            ..run(8990, "Drop the old wire format", "main", 1479, 4 * DAY, 341)
        },
        WorkflowRun {
            conclusion: Some(RunConclusion::Cancelled),
            ..run(
                8987,
                "Move the scheduler onto its own thread",
                "mara/scheduler",
                1477,
                5 * DAY,
                61,
            )
        },
        WorkflowRun {
            name: "Release".into(),
            event: "workflow_dispatch".into(),
            ..run(8981, "Release 0.8.4", "main", 42, 6 * DAY, 912)
        },
    ]
}

fn run_url(run: u64, job: u64) -> Option<String> {
    Some(format!("{WEB}/actions/runs/{run}/job/{job}"))
}

fn check_runs() -> Vec<CheckRun> {
    let mut checks: Vec<CheckRun> = failed_jobs()
        .into_iter()
        .map(|job| CheckRun {
            id: job.id,
            name: format!("CI / {}", job.name),
            status: job.status,
            conclusion: job.conclusion,
            started_at: job.started_at,
            completed_at: job.completed_at,
            url: job.url,
            details_url: run_url(FAILED_RUN, job.id),
            app: Some("GitHub Actions".into()),
        })
        .collect();
    checks.push(CheckRun {
        id: 90,
        name: "Coverage".into(),
        status: RunStatus::InProgress,
        conclusion: None,
        started_at: ago(MINUTE),
        completed_at: None,
        url: Some(format!("{WEB}/runs/90")),
        details_url: Some("https://example.com/coverage".into()),
        app: Some("Coverage Bot".into()),
    });
    checks
}

fn annotations(check: u64) -> Vec<Annotation> {
    let note = |path: &str, line, level, title: Option<&str>, message: &str| Annotation {
        path: path.into(),
        start_line: line,
        end_line: line,
        level,
        title: title.map(Into::into),
        message: message.into(),
    };
    match check {
        72 => vec![
            note(
                "tests/reconnect.rs",
                10,
                AnnotationLevel::Failure,
                Some("a_dropped_socket_parks_the_session"),
                "assertion `left == right` failed\n  left: 0\n right: 1",
            ),
            note(
                "src/session/resume.rs",
                16,
                AnnotationLevel::Warning,
                Some("field `since` is never read"),
                "`#[warn(dead_code)]` on by default",
            ),
            note(
                ".github",
                1,
                AnnotationLevel::Failure,
                None,
                "Process completed with exit code 101.",
            ),
        ],
        71 | 81 => vec![note(
            ".github",
            1,
            AnnotationLevel::Notice,
            None,
            "The runner image moves to a new release next month.",
        )],
        _ => Vec::new(),
    }
}

/// A job's log: enough lines that it scrolls, with the failure in it.
fn log(job: u64) -> String {
    let failed = job == 72;
    let start = 12 * MINUTE;
    let stamp = |seconds: u64| {
        // Lines are matched to steps by time, so both count from one start.
        let at = ago(start.saturating_sub(seconds)).unwrap_or(SystemTime::UNIX_EPOCH);
        runner_stamp(at)
    };
    let mut lines: Vec<String> = Vec::new();
    let mut say = |seconds: u64, words: &str| lines.push(format!("{} {words}", stamp(seconds)));
    say(0, "Current runner version: '2.319.1'");
    say(1, "##[group]Operating System");
    say(1, "Ubuntu 24.04.1 LTS");
    say(1, "##[endgroup]");
    say(3, "##[group]Run actions/checkout@v4");
    say(3, "with:");
    say(3, "  fetch-depth: 1");
    say(4, "##[endgroup]");
    say(5, "Syncing repository: openae-samples/harbor");
    say(8, "##[group]Run actions/cache@v4");
    say(9, "##[endgroup]");
    say(12, "Cache restored from key: cargo-ubuntu-3f1c");
    say(21, "##[command]cargo test --workspace --locked");
    for ix in 0..160u64 {
        say(
            22 + ix / 4,
            &format!("   Compiling harbor-part-{ix:03} v0.9.0 (/work/harbor/crates/part-{ix:03})"),
        );
    }
    say(
        64,
        "##[warning]field `since` is never read, in src/session/resume.rs:16",
    );
    say(70, "running 48 tests");
    for ix in 0..46u64 {
        say(71 + ix / 8, &format!("test session::case_{ix:02} ... ok"));
    }
    if failed {
        say(
            80,
            "test reconnect::a_dropped_socket_parks_the_session ... FAILED",
        );
        say(
            81,
            "##[error]assertion `left == right` failed: a session is parked, not ended, when the socket it was opened over goes away without a goodbye",
        );
        say(81, "  left: 0");
        say(81, " right: 1");
        say(82, "test result: FAILED. 47 passed; 1 failed; 0 ignored");
        say(83, "##[error]Process completed with exit code 101.");
    } else {
        say(82, "test result: ok. 48 passed; 0 failed; 0 ignored");
    }
    lines.join("\n")
}

/// `at` as the runner stamps a line: `2026-01-02T03:04:05.0000000Z`.
fn runner_stamp(at: SystemTime) -> String {
    let seconds = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (days, rest) = (seconds / DAY, seconds % DAY);
    // Days to a date (Howard Hinnant's civil_from_days).
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * part + 2) / 5 + 1;
    let month = if part < 10 { part + 3 } else { part - 9 };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.0000000Z",
        rest / HOUR,
        rest % HOUR / MINUTE,
        rest % MINUTE
    )
}

fn issue(number: u64, title: &str, author: &str, comments: u64, updated: u64) -> Issue {
    Issue {
        number,
        title: title.into(),
        state: IssueState::Open,
        author: author.into(),
        labels: Vec::new(),
        assignees: Vec::new(),
        milestone: None,
        comments,
        body: Some("Sample issue.".into()),
        created_at: ago(updated + 6 * DAY),
        updated_at: ago(updated),
        url: format!("{WEB}/issues/{number}"),
    }
}

fn issues() -> Vec<Issue> {
    vec![
        Issue {
            labels: vec![label("bug", "d73a4a"), label("sessions", "5e8bff")],
            assignees: vec![LOGIN.into()],
            milestone: Some("0.9".into()),
            ..issue(
                187,
                "A session ends when the laptop sleeps",
                "tove",
                6,
                2 * HOUR,
            )
        },
        issue(192, "Say which queue is full in the error", "ilya", 2, DAY),
        Issue {
            labels: vec![label("docs", "2da44e")],
            ..issue(
                180,
                "The handbook still shows the old flags",
                LOGIN,
                0,
                3 * DAY,
            )
        },
        Issue {
            state: IssueState::Closed,
            ..issue(171, "Crash on an empty config", "tove", 4, 8 * DAY)
        },
        Issue {
            state: IssueState::NotPlanned,
            ..issue(166, "Support the v0 protocol", "ilya", 9, 20 * DAY)
        },
    ]
}

fn comment(
    id: u64,
    author: &str,
    body: &str,
    seconds: u64,
    reactions: Vec<(Reaction, u64)>,
) -> Comment {
    Comment {
        id,
        author: author.into(),
        body: body.into(),
        created_at: ago(seconds),
        url: format!("{WEB}/pull/{PULL}#issuecomment-{id}"),
        reactions,
    }
}

fn comments() -> Vec<Comment> {
    vec![
        comment(
            501,
            "tove",
            "This is what I hit in #187. Does the 90 seconds start when the socket closes, or at the last message?",
            DAY + 2 * HOUR,
            vec![(Reaction::PlusOne, 2), (Reaction::Eyes, 1)],
        ),
        comment(
            502,
            LOGIN,
            "When the socket closes. A quiet client keeps its session as long as it stays connected.",
            DAY + HOUR,
            vec![(Reaction::Heart, 1)],
        ),
        comment(
            503,
            "tove",
            "The Linux job fails on the renamed test: it still sees `0` sessions.",
            8 * MINUTE,
            Vec::new(),
        ),
    ]
}

fn reviews() -> Vec<Review> {
    let review = |id, author: &str, state, body: &str, seconds| Review {
        id,
        author: author.into(),
        state,
        body: body.into(),
        submitted_at: ago(seconds),
        url: format!("{WEB}/pull/{PULL}#pullrequestreview-{id}"),
    };
    vec![
        review(
            601,
            "tove",
            ReviewState::ChangesRequested,
            "The window needs a test before this goes in.",
            5 * HOUR,
        ),
        review(
            602,
            "ilya",
            ReviewState::Approved,
            "Reads well. One question on the replay, not a blocker.",
            2 * HOUR,
        ),
    ]
}

fn review_comments() -> Vec<ReviewComment> {
    let base = ReviewComment {
        id: 701,
        author: "tove".into(),
        path: "src/session/resume.rs".into(),
        line: Some(22),
        start_line: Some(21),
        side: Some("RIGHT".into()),
        outdated: false,
        body: "Can this take the clock as an argument? Then a test can step past the window without waiting."
            .into(),
        diff_hunk: "@@ -0,0 +1,28 @@\n+impl Parked {\n+    pub fn resume(self, token: &ResumeToken) -> Result<Session, Expired> {\n+        if self.since.elapsed() > WINDOW {".into(),
        reply_to: None,
        review: Some(601),
        created_at: ago(5 * HOUR),
        url: format!("{WEB}/pull/{PULL}#discussion_r701"),
        reactions: vec![(Reaction::PlusOne, 1)],
    };
    vec![
        base.clone(),
        ReviewComment {
            id: 702,
            author: LOGIN.into(),
            body: "Good idea, doing it.".into(),
            reply_to: Some(701),
            review: None,
            created_at: ago(4 * HOUR),
            reactions: Vec::new(),
            ..base.clone()
        },
        ReviewComment {
            id: 703,
            author: "ilya".into(),
            path: "src/session/mod.rs".into(),
            line: Some(19),
            start_line: None,
            body: "Should a parked session count against the limit?".into(),
            diff_hunk: "@@ -12,14 +12,17 @@ pub struct Sessions {\n     pub fn dropped(&mut self, id: SessionId) {\n-        self.live.remove(&id);\n+        if let Some(session) = self.live.remove(&id) {".into(),
            review: Some(602),
            created_at: ago(2 * HOUR),
            reactions: Vec::new(),
            ..base
        },
    ]
}

fn summary(sha: &str) -> CheckSummary {
    if sha == HEAD {
        return CheckSummary {
            passed: 2,
            failed: 1,
            pending: 1,
            skipped: 1,
        };
    }
    let pending = u32::from(sha.starts_with("0213")) * 2;
    CheckSummary {
        passed: 3,
        pending,
        ..CheckSummary::default()
    }
}

fn wanted(state: ListState, open: bool) -> bool {
    match state {
        ListState::Open => open,
        ListState::Closed => !open,
        ListState::All => true,
    }
}

impl Forge for SampleForge {
    fn host(&self) -> &str {
        "github.com"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            pull_requests: true,
            issues: true,
            ci: true,
            notifications: true,
            conditional_requests: false,
        }
    }

    fn account(&self) -> Result<Account, ForgeError> {
        read(account())
    }

    fn repository(&self, repo: &RemoteRepo) -> Result<Repository, ForgeError> {
        read(Repository {
            id: 1,
            full_name: repo.full_name(),
            description: Some("Long-lived sessions over short-lived sockets".into()),
            default_branch: "main".into(),
            private: false,
            stars: 1284,
            forks: 96,
            open_issues: 8,
            url: WEB.into(),
            can_push: true,
            is_admin: false,
            archived: false,
            topics: vec!["sessions".into(), "networking".into()],
            homepage: None,
            license: Some("MIT".into()),
            language: Some("Rust".into()),
        })
    }

    fn pull_requests(
        &self,
        _: &RemoteRepo,
        state: ListState,
        _: Option<&str>,
    ) -> Result<Fetched<Vec<PullRequest>>, ForgeError> {
        let mut pulls = pulls();
        pulls.retain(|pull| wanted(state, pull.state == PrState::Open));
        fresh(pulls)
    }

    fn branch_pull_requests(
        &self,
        _: &RemoteRepo,
        branch: &str,
    ) -> Result<Vec<PullRequest>, ForgeError> {
        let mut pulls = pulls();
        pulls.retain(|pull| pull.head_branch == branch);
        read(pulls)
    }

    fn pull_request(&self, _: &RemoteRepo, number: u64) -> Result<PullRequest, ForgeError> {
        let pull = pulls().into_iter().find(|pull| pull.number == number);
        read(pull)?.ok_or(ForgeError::NotFound)
    }

    fn pull_request_files(&self, _: &RemoteRepo, number: u64) -> Result<Vec<PrFile>, ForgeError> {
        let mut files = files();
        if number != PULL {
            files.drain(..2);
            files.truncate(1);
        }
        read(files)
    }

    fn issues(
        &self,
        _: &RemoteRepo,
        state: ListState,
        _: Option<&str>,
    ) -> Result<Fetched<Vec<Issue>>, ForgeError> {
        let mut issues = issues();
        issues.retain(|issue| wanted(state, issue.state == IssueState::Open));
        fresh(issues)
    }

    fn issue(&self, _: &RemoteRepo, number: u64) -> Result<Issue, ForgeError> {
        let issue = issues().into_iter().find(|issue| issue.number == number);
        read(issue)?.ok_or(ForgeError::NotFound)
    }

    fn comments(&self, _: &RemoteRepo, number: u64) -> Result<Vec<Comment>, ForgeError> {
        read(if number == PULL {
            comments()
        } else {
            Vec::new()
        })
    }

    fn reviews(&self, _: &RemoteRepo, number: u64) -> Result<Vec<Review>, ForgeError> {
        read(if number == PULL {
            reviews()
        } else {
            Vec::new()
        })
    }

    fn review_comments(
        &self,
        _: &RemoteRepo,
        number: u64,
    ) -> Result<Vec<ReviewComment>, ForgeError> {
        read(if number == PULL {
            review_comments()
        } else {
            Vec::new()
        })
    }

    fn pull_request_commits(
        &self,
        _: &RemoteRepo,
        number: u64,
    ) -> Result<Vec<PrCommit>, ForgeError> {
        let mut commits = commits();
        if number != PULL {
            commits.truncate(1);
        }
        read(commits)
    }

    fn commit(&self, _: &RemoteRepo, sha: &str) -> Result<ForgeCommit, ForgeError> {
        let Some(commit) = commits().into_iter().find(|commit| commit.sha == sha) else {
            return Err(ForgeError::NotFound);
        };
        let mut files = files();
        files.truncate(2);
        read(ForgeCommit {
            message: format!(
                "{}\n\nThe client asks for its session back with the token it was given.",
                commit.title
            ),
            sha: commit.sha,
            title: commit.title,
            author: commit.author,
            authored_at: commit.authored_at,
            additions: files.iter().map(|file| file.additions).sum(),
            deletions: files.iter().map(|file| file.deletions).sum(),
            files,
            url: commit.url,
        })
    }

    fn workflow_run(&self, _: &RemoteRepo, id: u64) -> Result<WorkflowRun, ForgeError> {
        let run = runs().into_iter().find(|run| run.id == id);
        read(run)?.ok_or(ForgeError::NotFound)
    }

    fn run_jobs(&self, _: &RemoteRepo, run: u64) -> Result<Vec<Job>, ForgeError> {
        read(match run {
            FAILED_RUN => failed_jobs(),
            RUNNING_RUN => running_jobs(),
            _ => failed_jobs()
                .into_iter()
                .filter(|job| job.check_state() == CheckState::Success)
                .collect(),
        })
    }

    fn job_log(&self, _: &RemoteRepo, job: u64) -> Result<String, ForgeError> {
        read(log(job))
    }

    fn run_artifacts(&self, _: &RemoteRepo, run: u64) -> Result<Vec<Artifact>, ForgeError> {
        let artifact = |id, name: &str, size, expired| Artifact {
            id,
            name: name.into(),
            size,
            expired,
            created_at: ago(8 * MINUTE),
            expires_at: None,
        };
        read(if run == RUNNING_RUN {
            Vec::new()
        } else {
            vec![
                artifact(1, "test-report-ubuntu", 184_320, false),
                artifact(2, "harbor-windows-x64", 14_680_064, false),
                artifact(3, "coverage", 52_224, true),
            ]
        })
    }

    fn check_runs(&self, _: &RemoteRepo, sha: &str) -> Result<Vec<CheckRun>, ForgeError> {
        let mut checks = check_runs();
        if sha != HEAD {
            checks.retain(|check| check.check_state() == CheckState::Success);
        }
        read(checks)
    }

    fn annotations(&self, _: &RemoteRepo, check: u64) -> Result<Vec<Annotation>, ForgeError> {
        read(annotations(check))
    }

    fn languages(&self, _: &RemoteRepo) -> Result<Vec<(String, u64)>, ForgeError> {
        read(vec![("Rust".into(), 92_000), ("Shell".into(), 3_000)])
    }

    fn latest_release(&self, _: &RemoteRepo) -> Result<Option<Release>, ForgeError> {
        read(None)
    }

    fn readme(&self, _: &RemoteRepo) -> Result<Option<Readme>, ForgeError> {
        read(None)
    }

    fn add_comment(&self, _: &RemoteRepo, _: u64, _: &str) -> Result<Comment, ForgeError> {
        refused()
    }

    fn submit_review(
        &self,
        _: &RemoteRepo,
        _: u64,
        _: ReviewVerdict,
        _: &str,
    ) -> Result<Review, ForgeError> {
        refused()
    }

    fn merge_pull_request(
        &self,
        _: &RemoteRepo,
        _: u64,
        _: MergeMethod,
        _: &str,
    ) -> Result<(), ForgeError> {
        refused()
    }

    fn set_pull_open(&self, _: &RemoteRepo, _: u64, _: bool) -> Result<(), ForgeError> {
        refused()
    }

    fn set_issue_open(
        &self,
        _: &RemoteRepo,
        _: u64,
        _: bool,
        _: CloseReason,
    ) -> Result<(), ForgeError> {
        refused()
    }

    fn create_issue(&self, _: &RemoteRepo, _: &str, _: &str) -> Result<Issue, ForgeError> {
        refused()
    }

    fn create_pull_request(
        &self,
        _: &RemoteRepo,
        _: &NewPullRequest,
    ) -> Result<PullRequest, ForgeError> {
        refused()
    }

    fn rerun(&self, _: &RemoteRepo, _: u64, _: bool) -> Result<(), ForgeError> {
        refused()
    }

    fn rerun_job(&self, _: &RemoteRepo, _: u64) -> Result<(), ForgeError> {
        refused()
    }

    fn cancel_run(&self, _: &RemoteRepo, _: u64) -> Result<(), ForgeError> {
        refused()
    }

    fn download_artifact(&self, _: &RemoteRepo, _: u64) -> Result<Vec<u8>, ForgeError> {
        refused()
    }

    fn workflow_runs(
        &self,
        _: &RemoteRepo,
        branch: Option<&str>,
        _: Option<&str>,
    ) -> Result<Fetched<Vec<WorkflowRun>>, ForgeError> {
        let mut runs = runs();
        runs.retain(|run| branch.is_none_or(|branch| run.branch.as_deref() == Some(branch)));
        fresh(runs)
    }

    fn checks(&self, _: &RemoteRepo, sha: &str) -> Result<CheckSummary, ForgeError> {
        read(summary(sha))
    }

    fn notifications(
        &self,
        _: bool,
        _: Option<&str>,
    ) -> Result<Fetched<Vec<Notification>>, ForgeError> {
        let note = |id: &str, subject, title: &str, reason: &str, unread, seconds| Notification {
            id: id.into(),
            repo: remote().full_name(),
            subject,
            title: title.into(),
            reason: reason.into(),
            unread,
            updated_at: ago(seconds),
        };
        fresh(vec![
            note(
                "1",
                NotificationSubject::PullRequest(208),
                "Explain the retry budget in the handbook",
                "review_requested",
                true,
                DAY,
            ),
            note(
                "2",
                NotificationSubject::PullRequest(PULL),
                "Resume a session after the connection drops",
                "author",
                true,
                8 * MINUTE,
            ),
            note(
                "3",
                NotificationSubject::Issue(187),
                "A session ends when the laptop sleeps",
                "mention",
                false,
                2 * DAY,
            ),
            note(
                "4",
                NotificationSubject::Other("Release".into()),
                "Harbor 0.8.4",
                "subscribed",
                false,
                6 * DAY,
            ),
        ])
    }

    fn mark_read(&self, _: &str) -> Result<(), ForgeError> {
        Ok(())
    }

    fn add_review_comment(
        &self,
        _: &RemoteRepo,
        _: u64,
        _: &NewReviewComment,
    ) -> Result<ReviewComment, ForgeError> {
        refused()
    }

    fn reply_review_comment(
        &self,
        _: &RemoteRepo,
        _: u64,
        _: u64,
        _: &str,
    ) -> Result<ReviewComment, ForgeError> {
        refused()
    }

    fn review_threads(&self, _: &RemoteRepo, number: u64) -> Result<Vec<ReviewThread>, ForgeError> {
        read(if number == PULL {
            vec![
                ReviewThread {
                    id: "t1".into(),
                    resolved: false,
                    comments: vec![701, 702],
                },
                ReviewThread {
                    id: "t2".into(),
                    resolved: true,
                    comments: vec![703],
                },
            ]
        } else {
            Vec::new()
        })
    }

    fn set_thread_resolved(&self, _: &str, _: bool) -> Result<(), ForgeError> {
        refused()
    }

    fn edit_comment(
        &self,
        _: &RemoteRepo,
        _: CommentKind,
        _: u64,
        _: &str,
    ) -> Result<(), ForgeError> {
        refused()
    }

    fn delete_comment(&self, _: &RemoteRepo, _: CommentKind, _: u64) -> Result<(), ForgeError> {
        refused()
    }

    fn react(&self, _: &RemoteRepo, _: CommentKind, _: u64, _: Reaction) -> Result<(), ForgeError> {
        refused()
    }

    fn file_bytes(&self, _: &RemoteRepo, _: &str, _: Option<&str>) -> Result<Vec<u8>, ForgeError> {
        read(Vec::new())
    }

    fn image_bytes(&self, _: &str) -> Result<Vec<u8>, ForgeError> {
        read(Vec::new())
    }

    fn file_text(&self, _: &RemoteRepo, _: &str, _: &str) -> Result<(String, String), ForgeError> {
        Err(ForgeError::NotFound)
    }

    fn commit_file(
        &self,
        _: &RemoteRepo,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<(), ForgeError> {
        refused()
    }

    fn edit_issue(&self, _: &RemoteRepo, _: u64, _: &IssueEdit) -> Result<(), ForgeError> {
        refused()
    }

    fn labels(&self, _: &RemoteRepo) -> Result<Vec<Label>, ForgeError> {
        read(labels())
    }

    fn assignable(&self, _: &RemoteRepo) -> Result<Vec<String>, ForgeError> {
        read(vec![LOGIN.into(), "ilya".into(), "tove".into()])
    }

    fn milestones(&self, _: &RemoteRepo) -> Result<Vec<Milestone>, ForgeError> {
        read(vec![Milestone {
            number: 1,
            title: "0.9".into(),
        }])
    }

    fn set_reviewers(
        &self,
        _: &RemoteRepo,
        _: u64,
        _: &[String],
        _: &[String],
    ) -> Result<(), ForgeError> {
        refused()
    }

    fn set_draft(&self, _: &RemoteRepo, _: u64, _: bool) -> Result<(), ForgeError> {
        refused()
    }

    fn update_branch(&self, _: &RemoteRepo, _: u64, _: &str) -> Result<(), ForgeError> {
        refused()
    }

    fn delete_branch(&self, _: &RemoteRepo, _: &str) -> Result<(), ForgeError> {
        refused()
    }

    fn branch_exists(&self, _: &RemoteRepo, _: &str) -> Result<bool, ForgeError> {
        read(true)
    }

    fn workflows(&self, _: &RemoteRepo) -> Result<Vec<Workflow>, ForgeError> {
        let workflow = |id, name: &str, file: &str| Workflow {
            id,
            name: name.into(),
            path: format!(".github/workflows/{file}"),
            active: true,
        };
        read(vec![
            workflow(1, "CI", "ci.yml"),
            workflow(2, "Release", "release.yml"),
        ])
    }

    fn workflow_inputs(
        &self,
        _: &RemoteRepo,
        workflow: &Workflow,
        _: &str,
    ) -> Result<Option<Vec<WorkflowInput>>, ForgeError> {
        read((workflow.id == 2).then(|| {
            vec![
                WorkflowInput {
                    name: "version".into(),
                    description: Some("The version to release".into()),
                    required: true,
                    default: None,
                    kind: "string".into(),
                    options: Vec::new(),
                },
                WorkflowInput {
                    name: "channel".into(),
                    description: Some("Who gets it first".into()),
                    required: true,
                    default: Some("beta".into()),
                    kind: "choice".into(),
                    options: vec!["beta".into(), "stable".into()],
                },
                WorkflowInput {
                    name: "notes".into(),
                    description: Some("Write release notes from the commits".into()),
                    required: false,
                    default: Some("true".into()),
                    kind: "boolean".into(),
                    options: Vec::new(),
                },
            ]
        }))
    }

    fn dispatch_workflow(
        &self,
        _: &RemoteRepo,
        _: u64,
        _: &str,
        _: &[(String, String)],
    ) -> Result<(), ForgeError> {
        refused()
    }
}
