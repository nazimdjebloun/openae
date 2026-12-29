//! The commit box: committing, hooks that refuse, amending.

use std::path::Path;

use assert_fs::prelude::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use super::super::Workspace;
use super::{git_out, pin_git_config, read, scm_rows, scm_workspace, write_error};

fn commit_box(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Entity<crate::git::commit_box::CommitBox> {
    read(workspace, cx, |ws, cx| {
        ws.source_control.read(cx).commit_box().clone()
    })
}

fn type_message(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, text: &str) {
    let commit_box = commit_box(workspace, cx);
    cx.update(|window, cx| commit_box.update(cx, |b, cx| b.set_message(text, window, cx)));
    cx.run_until_parked();
}

fn click_commit(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, cx| window.click("scm-commit", cx));
    cx.run_until_parked();
}

fn last_message(dir: &Path) -> String {
    git_out(dir, &["log", "-1", "--format=%B"])
        .trim_end()
        .to_owned()
}

#[gpui_kit::test]
fn the_commit_box_commits_what_is_staged_and_empties(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = scm_workspace(cx);
    pin_git_config(dir.path());
    let commit_box = commit_box(&workspace, cx);
    let blocker = |cx: &mut VisualTestContext| cx.update(|_, cx| commit_box.read(cx).blocker(cx));
    assert_eq!(blocker(cx), Some("Write a summary first"));

    type_message(&workspace, cx, "Change a and c\n\nThe body.");
    assert_eq!(blocker(cx), None);
    click_commit(cx);
    assert_eq!(last_message(dir.path()), "Change a and c\n\nThe body.");
    assert_eq!(cx.update(|_, cx| commit_box.read(cx).message(cx)), "");
    assert_eq!(
        scm_rows(&workspace, cx)[..3],
        ["# Changes 2", "M b.txt", "M c.txt"],
        "nothing is staged now; unstaged changes stay"
    );

    // With nothing staged, the button says so and does nothing.
    type_message(&workspace, cx, "Nothing staged");
    assert_eq!(blocker(cx), Some("Stage some changes to commit"));
    let before = git_out(dir.path(), &["rev-parse", "HEAD"]);
    cx.update(|window, cx| commit_box.update(cx, |b, cx| b.commit(window, cx)));
    cx.run_until_parked();
    assert_eq!(git_out(dir.path(), &["rev-parse", "HEAD"]), before);
}

#[gpui_kit::test]
fn a_refusing_hook_keeps_the_message(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = scm_workspace(cx);
    pin_git_config(dir.path());
    dir.child(".git/hooks/pre-commit")
        .write_str("#!/bin/sh\necho 'tests failed' >&2\nexit 1\n")
        .expect("write hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let hook = dir.path().join(".git/hooks/pre-commit");
        let mut permissions = std::fs::metadata(&hook)
            .expect("hook metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&hook, permissions).expect("make hook executable");
    }
    type_message(&workspace, cx, "Blocked");
    click_commit(cx);
    assert_eq!(write_error(&workspace, cx).as_deref(), Some("Tests failed"));
    let commit_box = commit_box(&workspace, cx);
    assert_eq!(
        cx.update(|_, cx| commit_box.read(cx).message(cx)),
        "Blocked"
    );
    assert_eq!(
        cx.update(|_, cx| commit_box.read(cx).blocker(cx)),
        None,
        "ready to retry"
    );
}

#[gpui_kit::test]
fn amend_fills_in_the_last_message_and_replaces_the_commit(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = scm_workspace(cx);
    pin_git_config(dir.path());
    let commit_box = commit_box(&workspace, cx);
    let count = |dir: &Path| git_out(dir, &["rev-list", "--count", "HEAD"]);
    let before = count(dir.path());

    cx.update(|window, cx| commit_box.update(cx, |b, cx| b.toggle_amend(window, cx)));
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| commit_box.read(cx).message(cx)), "first");
    // Turned off untouched, the old message goes again.
    cx.update(|window, cx| commit_box.update(cx, |b, cx| b.toggle_amend(window, cx)));
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| commit_box.read(cx).message(cx)), "");

    cx.update(|window, cx| commit_box.update(cx, |b, cx| b.toggle_amend(window, cx)));
    cx.run_until_parked();
    type_message(&workspace, cx, "first, amended");
    click_commit(cx);
    assert_eq!(count(dir.path()), before);
    assert_eq!(last_message(dir.path()), "first, amended");
    assert!(
        !cx.update(|_, cx| commit_box.read(cx).amending()),
        "amend turns itself off"
    );
}
