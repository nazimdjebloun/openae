use std::path::{Path, PathBuf};

use assert_fs::TempDir;
use git::{AheadBehind, PullHow};
use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use super::SyncButtons;
use crate::git::repo_store::{GitWrite, RepoStore};

/// `git <args>` in `dir`, with what it printed.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=openAE",
            "-c",
            "user.email=openae@example.com",
        ])
        .args(["-c", "init.defaultBranch=main", "-c", "core.autocrlf=false"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned()
}

/// The app's own git calls read the repo config, not the `-c` above.
fn pin(root: &Path) {
    for (key, value) in [
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
        ("user.name", "openAE"),
        ("user.email", "openae@example.com"),
    ] {
        git(root, &["config", key, value]);
    }
}

/// An origin with `f.txt` (five lines) on `main`, cloned as `mine` (open
/// in the app) and `theirs` (someone else).
struct Remote {
    _dir: TempDir,
    origin: PathBuf,
    mine: PathBuf,
    theirs: PathBuf,
}

const FIVE: &str = "a\nb\nc\nd\ne\n";

fn remote() -> Remote {
    let dir = TempDir::new().expect("temp dir");
    let seed = dir.path().join("seed");
    std::fs::create_dir(&seed).expect("seed folder");
    git(&seed, &["init", "-q"]);
    std::fs::write(seed.join("f.txt"), FIVE).expect("write");
    git(&seed, &["add", "-A"]);
    git(&seed, &["commit", "-qm", "first"]);
    git(dir.path(), &["clone", "-q", "--bare", "seed", "origin.git"]);
    for name in ["mine", "theirs"] {
        git(dir.path(), &["clone", "-q", "origin.git", name]);
        pin(&dir.path().join(name));
    }
    Remote {
        origin: dir.path().join("origin.git"),
        mine: dir.path().join("mine"),
        theirs: dir.path().join("theirs"),
        _dir: dir,
    }
}

fn commit(root: &Path, path: &str, text: &str) {
    std::fs::write(root.join(path), text).expect("write");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", path]);
}

/// Theirs changes `path` and pushes it.
fn they_push(remote: &Remote, path: &str, text: &str) {
    commit(&remote.theirs, path, text);
    git(&remote.theirs, &["push", "-q", "origin", "HEAD"]);
}

fn tip(root: &Path, rev: &str) -> String {
    git(root, &["rev-parse", rev])
}

fn buttons<'a>(
    root: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<SyncButtons>, &'a mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let root = root.to_path_buf();
    let (buttons, cx) = cx.add_window_view(|window, cx| {
        let repo = cx.new(|cx| RepoStore::new(root, cx));
        SyncButtons::new(repo, window, cx)
    });
    cx.run_until_parked();
    (buttons, cx)
}

fn repo(buttons: &Entity<SyncButtons>, cx: &mut VisualTestContext) -> Entity<RepoStore> {
    cx.update(|_, cx| buttons.read(cx).repo.clone())
}

fn counts(buttons: &Entity<SyncButtons>, cx: &mut VisualTestContext) -> Option<(usize, usize)> {
    cx.update(|_, cx| {
        let store = buttons.read(cx).repo.read(cx);
        let state: Option<AheadBehind> = store
            .refs()
            .and_then(|refs| refs.head_branch())
            .and_then(|branch| branch.upstream.as_ref())
            .and_then(|upstream| upstream.state);
        state.map(|state| (state.ahead, state.behind))
    })
}

fn act(
    buttons: &Entity<SyncButtons>,
    cx: &mut VisualTestContext,
    f: impl FnOnce(&mut SyncButtons, &mut gpui_kit::Window, &mut gpui_kit::Context<SyncButtons>),
) {
    cx.update(|window, cx| buttons.update(cx, |this, cx| f(this, window, cx)));
    cx.run_until_parked();
}

fn asked(buttons: &Entity<SyncButtons>, cx: &mut VisualTestContext) -> Option<super::Prompt> {
    cx.update(|_, cx| buttons.read(cx).asked().cloned())
}

fn write_error(buttons: &Entity<SyncButtons>, cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_, cx| {
        buttons
            .read(cx)
            .repo
            .read(cx)
            .write_error()
            .map(|error| error.to_string())
    })
}

#[gpui_kit::test]
fn fetch_counts_the_commits_to_pull(cx: &mut TestAppContext) {
    let remote = remote();
    let (buttons, cx) = buttons(&remote.mine, cx);
    assert_eq!(counts(&buttons, cx), Some((0, 0)));
    they_push(&remote, "g.txt", "theirs\n");

    act(&buttons, cx, |this, _, cx| this.click_fetch(cx));

    assert_eq!(counts(&buttons, cx), Some((0, 1)));
    let last = cx.update(|_, cx| buttons.read(cx).repo.read(cx).last_fetch().cloned());
    assert_eq!(last.map(|last| last.error), Some(None));
    assert!(cx.update(|_, cx| buttons.read(cx).repo.read(cx).syncing().is_none()));

    act(&buttons, cx, |this, _, cx| {
        this.click_pull(PullHow::Config, cx)
    });
    assert_eq!(counts(&buttons, cx), Some((0, 0)));
    assert_eq!(tip(&remote.mine, "HEAD"), tip(&remote.theirs, "HEAD"));
}

#[gpui_kit::test]
fn a_rejected_push_offers_to_pull_first(cx: &mut TestAppContext) {
    let remote = remote();
    git(&remote.mine, &["config", "pull.rebase", "false"]);
    they_push(&remote, "g.txt", "theirs\n");
    commit(&remote.mine, "h.txt", "mine\n");
    let (buttons, cx) = buttons(&remote.mine, cx);

    act(&buttons, cx, |this, _, cx| this.click_push(cx));

    let prompt = asked(&buttons, cx).expect("asks");
    assert_eq!(
        prompt.title.as_ref(),
        "origin/main has commits main doesn't"
    );
    assert_eq!(prompt.ok.as_ref(), "Pull");
    assert!(!prompt.danger);
    assert_eq!(
        write_error(&buttons, cx),
        None,
        "the question replaces the error"
    );

    act(&buttons, cx, |this, _, cx| this.accept(cx));
    assert_eq!(counts(&buttons, cx), Some((2, 0)), "mine and the merge");
    act(&buttons, cx, |this, _, cx| this.click_push(cx));
    assert_eq!(tip(&remote.origin, "main"), tip(&remote.mine, "HEAD"));
    assert_eq!(counts(&buttons, cx), Some((0, 0)));
}

/// Neither `pull.rebase` nor `pull.ff` is set where `root`'s git looks.
fn pull_unconfigured(root: &Path) -> bool {
    ["pull.rebase", "pull.ff"].iter().all(|key| {
        let output = std::process::Command::new("git")
            .args(["config", "--get", key])
            .current_dir(root)
            .output()
            .expect("git runs");
        output.stdout.is_empty()
    })
}

#[gpui_kit::test]
fn diverged_branches_offer_a_merge(cx: &mut TestAppContext) {
    let remote = remote();
    if !pull_unconfigured(&remote.mine) {
        // The user's config already says how to pull: git never asks.
        return;
    }
    they_push(&remote, "g.txt", "theirs\n");
    commit(&remote.mine, "h.txt", "mine\n");
    let (buttons, cx) = buttons(&remote.mine, cx);

    act(&buttons, cx, |this, _, cx| {
        this.click_pull(PullHow::Config, cx)
    });

    let prompt = asked(&buttons, cx).expect("asks");
    assert_eq!(
        prompt.title.as_ref(),
        "main and origin/main have both moved"
    );
    assert_eq!(prompt.ok.as_ref(), "Merge");
    act(&buttons, cx, |this, _, cx| this.accept(cx));
    let parents = git(&remote.mine, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split(' ').count(), 3, "a merge commit: {parents}");
}

#[gpui_kit::test]
fn a_pull_over_local_changes_offers_to_stash_them(cx: &mut TestAppContext) {
    let remote = remote();
    they_push(&remote, "f.txt", "A\nb\nc\nd\ne\n");
    std::fs::write(remote.mine.join("f.txt"), "a\nb\nc\nd\nE\n").expect("write");
    let (buttons, cx) = buttons(&remote.mine, cx);

    act(&buttons, cx, |this, _, cx| {
        this.click_pull(PullHow::Config, cx)
    });

    let prompt = asked(&buttons, cx).expect("asks");
    assert_eq!(prompt.title.as_ref(), "Stash your changes and pull?");
    act(&buttons, cx, |this, _, cx| this.accept(cx));
    assert_eq!(tip(&remote.mine, "HEAD"), tip(&remote.theirs, "HEAD"));
    let text = std::fs::read_to_string(remote.mine.join("f.txt")).expect("reads");
    assert_eq!(text, "A\nb\nc\nd\nE\n", "theirs pulled, mine kept");
    assert_eq!(write_error(&buttons, cx), None);
}

#[gpui_kit::test]
fn publish_pushes_a_new_branch_and_tracks_it(cx: &mut TestAppContext) {
    let remote = remote();
    git(&remote.mine, &["switch", "-qc", "topic"]);
    commit(&remote.mine, "t.txt", "topic\n");
    let (buttons, cx) = buttons(&remote.mine, cx);
    assert_eq!(counts(&buttons, cx), None, "no upstream yet");

    act(&buttons, cx, |this, _, cx| this.click_push(cx));

    assert_eq!(tip(&remote.origin, "topic"), tip(&remote.mine, "HEAD"));
    assert_eq!(counts(&buttons, cx), Some((0, 0)));
    assert_eq!(write_error(&buttons, cx), None);
}

#[gpui_kit::test]
fn force_push_asks_first(cx: &mut TestAppContext) {
    let remote = remote();
    commit(&remote.mine, "h.txt", "mine\n");
    git(&remote.mine, &["push", "-q"]);
    git(&remote.mine, &["commit", "-q", "--amend", "-m", "amended"]);
    let (buttons, cx) = buttons(&remote.mine, cx);
    assert_eq!(counts(&buttons, cx), Some((1, 1)));

    act(&buttons, cx, |this, window, cx| {
        this.click_force_push(window, cx)
    });

    let prompt = asked(&buttons, cx).expect("asks");
    assert_eq!(prompt.title.as_ref(), "Force push main to origin/main?");
    assert!(prompt.danger);
    assert_ne!(tip(&remote.origin, "main"), tip(&remote.mine, "HEAD"));
    act(&buttons, cx, |this, _, cx| this.accept(cx));
    assert_eq!(tip(&remote.origin, "main"), tip(&remote.mine, "HEAD"));
}

#[gpui_kit::test]
fn writes_wait_for_a_pull(cx: &mut TestAppContext) {
    let remote = remote();
    they_push(&remote, "g.txt", "theirs\n");
    std::fs::write(remote.mine.join("new.txt"), "new\n").expect("write");
    let (buttons, cx) = buttons(&remote.mine, cx);
    let repo = repo(&buttons, cx);

    cx.update(|_, cx| {
        repo.update(cx, |repo, cx| {
            assert!(repo.sync(
                git::SyncWrite::Pull {
                    how: PullHow::Config,
                    autostash: false,
                },
                cx,
            ));
            repo.write(GitWrite::StageAll, cx);
            assert!(
                !repo.sync(git::SyncWrite::Fetch { background: false }, cx),
                "one at a time"
            );
        });
    });
    cx.run_until_parked();

    assert_eq!(tip(&remote.mine, "HEAD"), tip(&remote.theirs, "HEAD"));
    assert_eq!(
        git(&remote.mine, &["diff", "--cached", "--name-only"]),
        "new.txt"
    );
    assert_eq!(write_error(&buttons, cx), None);
}

#[gpui_kit::test]
fn auto_fetch_follows_the_remote_quietly(cx: &mut TestAppContext) {
    let remote = remote();
    they_push(&remote, "g.txt", "theirs\n");
    let (buttons, cx) = buttons(&remote.mine, cx);
    let auto_fetch = cx.update(|_, cx| buttons.read(cx).auto_fetch().clone());

    cx.update(|_, cx| auto_fetch.update(cx, |this, cx| this.remote_moved(cx)));
    cx.run_until_parked();
    assert_eq!(counts(&buttons, cx), Some((0, 1)));

    // Unreachable: no error line in the panel, only in the fetch tooltip.
    let missing = remote.mine.with_file_name("missing.git");
    let url = missing.to_string_lossy().replace('\\', "/");
    git(&remote.mine, &["remote", "set-url", "origin", &url]);
    cx.update(|_, cx| auto_fetch.update(cx, |this, cx| this.remote_moved(cx)));
    cx.run_until_parked();
    assert_eq!(write_error(&buttons, cx), None);
    let tooltip = cx.update(|_, cx| buttons.read(cx).fetch_tooltip(cx));
    assert!(
        tooltip.contains("Failed just now: Couldn't reach the remote."),
        "{tooltip}"
    );
}
