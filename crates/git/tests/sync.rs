//! Fetch, pull and push against a real (local, bare) origin, with a second
//! clone standing in for someone else.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use assert_fs::TempDir;
use common::{git, info, init_with, run, write};
use git::{
    GitError, Operation, Progress, PullHow, SyncProblem, SyncWrite, read_refs, run_sync,
    sync_problem,
};

/// An origin with `f.txt` on `main`, and two clones of it: `mine` (the one
/// the app has open) and `theirs`.
struct Remote {
    _dir: TempDir,
    origin: PathBuf,
    mine: PathBuf,
    theirs: PathBuf,
}

/// The `git` the app runs reads the user's own config, so each clone pins
/// what would change the outcome.
fn pin(root: &Path) {
    for (key, value) in [
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
    ] {
        git(root, &["config", key, value]);
    }
}

fn remote() -> Remote {
    let dir = TempDir::new().expect("temp dir");
    let seed = dir.path().join("seed");
    init_with(&seed, &[("f.txt", "one\n"), ("g.txt", "g\n")]);
    let origin = dir.path().join("origin.git");
    git(dir.path(), &["clone", "-q", "--bare", "seed", "origin.git"]);
    for name in ["mine", "theirs"] {
        git(dir.path(), &["clone", "-q", "origin.git", name]);
        pin(&dir.path().join(name));
    }
    Remote {
        mine: dir.path().join("mine"),
        theirs: dir.path().join("theirs"),
        origin,
        _dir: dir,
    }
}

fn sync(root: &Path, write: SyncWrite) -> Result<Vec<Progress>, GitError> {
    let mut steps = Vec::new();
    run_sync(root, &write, &AtomicBool::new(false), &mut |step| {
        steps.push(step);
    })?;
    Ok(steps)
}

fn fetch(root: &Path) -> Result<Vec<Progress>, GitError> {
    sync(root, SyncWrite::Fetch { background: true })
}

fn pull(root: &Path, how: PullHow, autostash: bool) -> Result<Vec<Progress>, GitError> {
    sync(root, SyncWrite::Pull { how, autostash })
}

fn push(root: &Path, publish_to: Option<&str>, force: bool) -> Result<Vec<Progress>, GitError> {
    sync(
        root,
        SyncWrite::Push {
            publish_to: publish_to.map(str::to_owned),
            force,
        },
    )
}

/// Commits `path` with `text` in `root`.
fn commit(root: &Path, path: &str, text: &str, message: &str) {
    write(root, path, text);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", message]);
}

/// How far `main` is ahead of and behind its upstream, as the app reads it.
fn ahead_behind(root: &Path) -> (usize, usize) {
    let refs = read_refs(&info(root)).expect("refs read");
    let state = refs
        .head_branch()
        .and_then(|branch| branch.upstream.as_ref())
        .and_then(|upstream| upstream.state)
        .expect("main tracks origin/main");
    (state.ahead, state.behind)
}

fn tip(root: &Path, rev: &str) -> String {
    git(root, &["rev-parse", rev])
}

fn problem(result: Result<Vec<Progress>, GitError>) -> Option<SyncProblem> {
    sync_problem(&result.expect_err("fails"))
}

#[test]
fn fetch_brings_in_new_commits_and_drops_deleted_branches() {
    let remote = remote();
    git(
        &remote.theirs,
        &["push", "-q", "origin", "HEAD:refs/heads/gone"],
    );
    fetch(&remote.mine).expect("fetches");
    assert!(!git(&remote.mine, &["branch", "-r"]).is_empty());
    assert!(git(&remote.mine, &["branch", "-r"]).contains("origin/gone"));

    commit(&remote.theirs, "f.txt", "two\n", "theirs");
    git(&remote.theirs, &["push", "-q", "origin", "main"]);
    git(
        &remote.theirs,
        &["push", "-q", "origin", "--delete", "gone"],
    );
    fetch(&remote.mine).expect("fetches");

    assert_eq!(ahead_behind(&remote.mine), (0, 1));
    assert!(!git(&remote.mine, &["branch", "-r"]).contains("origin/gone"));
    // Fetching changes no file.
    let text = std::fs::read_to_string(remote.mine.join("f.txt")).expect("reads");
    assert_eq!(text, "one\n");
}

#[test]
fn pull_fast_forwards_and_reports_progress() {
    let remote = remote();
    commit(&remote.theirs, "f.txt", "two\n", "theirs");
    git(&remote.theirs, &["push", "-q", "origin", "main"]);

    let steps = pull(&remote.mine, PullHow::Config, false).expect("pulls");

    assert_eq!(tip(&remote.mine, "HEAD"), tip(&remote.theirs, "HEAD"));
    assert_eq!(ahead_behind(&remote.mine), (0, 0));
    assert!(
        steps.iter().any(|step| step.percent == Some(100)),
        "git's progress came through: {steps:?}"
    );
}

/// Neither `pull.rebase` nor `pull.ff` is set anywhere this test's git
/// reads, so git asks how to join diverged branches.
fn pull_unconfigured(root: &Path) -> bool {
    ["pull.rebase", "pull.ff"]
        .iter()
        .all(|key| run(root, &["config", "--get", key], true).is_empty())
}

#[test]
fn diverged_branches_merge_or_rebase_as_asked() {
    let remote = remote();
    commit(&remote.theirs, "f.txt", "two\n", "theirs");
    git(&remote.theirs, &["push", "-q", "origin", "main"]);
    commit(&remote.mine, "g.txt", "mine\n", "mine");
    let before = tip(&remote.mine, "HEAD");

    if pull_unconfigured(&remote.mine) {
        let asked = problem(pull(&remote.mine, PullHow::Config, false));
        assert_eq!(asked, Some(SyncProblem::Diverged));
        assert_eq!(tip(&remote.mine, "HEAD"), before, "nothing moved");
    }

    pull(&remote.mine, PullHow::Rebase, false).expect("rebases");
    assert_eq!(
        tip(&remote.mine, "HEAD~1"),
        tip(&remote.theirs, "HEAD"),
        "mine sits on theirs"
    );
    assert_eq!(ahead_behind(&remote.mine), (1, 0));

    // A merge, from a fresh divergence.
    commit(&remote.theirs, "f.txt", "three\n", "theirs again");
    git(&remote.theirs, &["push", "-q", "origin", "main"]);
    pull(&remote.mine, PullHow::Merge, false).expect("merges");
    let parents = git(&remote.mine, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split(' ').count(), 3, "a merge commit: {parents}");
}

#[test]
fn pull_over_local_changes_asks_then_stashes_them() {
    let remote = remote();
    commit(&remote.theirs, "f.txt", "two\n", "theirs");
    git(&remote.theirs, &["push", "-q", "origin", "main"]);
    write(&remote.mine, "f.txt", "local\n");

    let asked = problem(pull(&remote.mine, PullHow::Config, false));
    assert_eq!(asked, Some(SyncProblem::LocalChanges));

    // A change to another file rides along on the stash.
    write(&remote.mine, "f.txt", "one\n");
    write(&remote.mine, "g.txt", "local\n");
    pull(&remote.mine, PullHow::Config, true).expect("pulls around the stash");
    assert_eq!(tip(&remote.mine, "HEAD"), tip(&remote.theirs, "HEAD"));
    let g = std::fs::read_to_string(remote.mine.join("g.txt")).expect("reads");
    assert_eq!(g, "local\n", "the local change is back");
    assert!(git(&remote.mine, &["stash", "list"]).is_empty());
}

#[test]
fn a_pull_that_conflicts_leaves_the_merge_to_finish() {
    let remote = remote();
    commit(&remote.theirs, "f.txt", "theirs\n", "theirs");
    git(&remote.theirs, &["push", "-q", "origin", "main"]);
    commit(&remote.mine, "f.txt", "mine\n", "mine");

    let stopped = problem(pull(&remote.mine, PullHow::Merge, false));

    assert_eq!(stopped, Some(SyncProblem::Conflict));
    assert_eq!(info(&remote.mine).operation, Some(Operation::Merge));
}

#[test]
fn push_publishes_then_follows_the_upstream() {
    let remote = remote();
    git(&remote.mine, &["switch", "-q", "-c", "topic"]);
    commit(&remote.mine, "f.txt", "topic\n", "topic");

    let none = problem(push(&remote.mine, None, false));
    assert_eq!(none, Some(SyncProblem::NoUpstream));

    push(&remote.mine, Some("origin"), false).expect("publishes");
    assert_eq!(
        git(&remote.mine, &["rev-parse", "--abbrev-ref", "@{upstream}"]),
        "origin/topic"
    );
    assert_eq!(tip(&remote.origin, "topic"), tip(&remote.mine, "HEAD"));

    commit(&remote.mine, "f.txt", "more\n", "more");
    push(&remote.mine, None, false).expect("pushes");
    assert_eq!(tip(&remote.origin, "topic"), tip(&remote.mine, "HEAD"));
    assert_eq!(ahead_behind(&remote.mine), (0, 0));
}

#[test]
fn a_rejected_push_says_pull_first() {
    let remote = remote();
    commit(&remote.theirs, "f.txt", "theirs\n", "theirs");
    git(&remote.theirs, &["push", "-q", "origin", "main"]);
    commit(&remote.mine, "g.txt", "mine\n", "mine");

    let rejected = problem(push(&remote.mine, None, false));

    assert_eq!(rejected, Some(SyncProblem::Rejected));
    assert_eq!(tip(&remote.origin, "main"), tip(&remote.theirs, "HEAD"));
}

#[test]
fn force_push_replaces_only_what_this_repo_has_seen() {
    let remote = remote();
    // Mine pushes, then amends: a force push replaces its own commit.
    commit(&remote.mine, "g.txt", "mine\n", "mine");
    push(&remote.mine, None, false).expect("pushes");
    git(
        &remote.mine,
        &["commit", "-q", "--amend", "-m", "mine, amended"],
    );
    assert_eq!(
        problem(push(&remote.mine, None, false)),
        Some(SyncProblem::Rejected)
    );
    push(&remote.mine, None, true).expect("force pushes over its own commit");
    assert_eq!(tip(&remote.origin, "main"), tip(&remote.mine, "HEAD"));

    // Theirs pushes on top, and a (background) fetch brings it in without
    // anyone looking: the force push must not throw it away.
    git(&remote.theirs, &["pull", "-q", "--rebase"]);
    commit(&remote.theirs, "f.txt", "theirs\n", "theirs");
    git(&remote.theirs, &["push", "-q", "origin", "main"]);
    git(
        &remote.mine,
        &["commit", "-q", "--amend", "-m", "mine, again"],
    );
    fetch(&remote.mine).expect("fetches");

    let stale = problem(push(&remote.mine, None, true));

    assert_eq!(stale, Some(SyncProblem::Stale));
    assert_eq!(tip(&remote.origin, "main"), tip(&remote.theirs, "HEAD"));
}

#[test]
fn an_unreachable_remote_and_a_cancel_fail_plainly() {
    let remote = remote();
    let missing = remote.mine.with_file_name("missing.git");
    let url = missing.to_string_lossy().replace('\\', "/");
    git(&remote.mine, &["remote", "set-url", "origin", &url]);

    let unreachable = problem(fetch(&remote.mine));
    assert_eq!(unreachable, Some(SyncProblem::Unreachable));

    let cancel = AtomicBool::new(true);
    let write = SyncWrite::Fetch { background: false };
    let err = run_sync(&remote.mine, &write, &cancel, &mut |_| {}).expect_err("stops");
    assert!(matches!(err, GitError::Cancelled { .. }), "got {err:?}");
}
