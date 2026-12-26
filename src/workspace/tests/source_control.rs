//! The Source Control panel: its groups, opening diffs, and staging,
//! unstaging and discarding from rows and headers.

use assert_fs::prelude::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use super::super::{Panel, Workspace};
use super::{
    diff_text, disk_batch, dispatch, git, layout, open_repo_workspace, read, reopen, run, saved,
    scm_click, scm_rows, scm_workspace, write_error,
};
use crate::commands;
use crate::git::diff_panel::DiffPanel;

#[gpui_kit::test]
fn the_git_rail_button_and_ctrl_shift_g_show_source_control(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = open_repo_workspace(cx, &[("a.txt", "a\n")]);
    let showing = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext| {
        read(workspace, cx, |ws, _| ws.sidebar_open.then_some(ws.panel))
    };
    cx.update(|window, cx| window.click("rail-git", cx));
    assert!(showing(&workspace, cx) == Some(Panel::SourceControl));
    run(&workspace, cx, "ctrl-shift-e");
    assert!(showing(&workspace, cx) == Some(Panel::Files));
    run(&workspace, cx, "ctrl-shift-g");
    assert!(showing(&workspace, cx) == Some(Panel::SourceControl));
    // A clean repo lists nothing.
    assert_eq!(scm_rows(&workspace, cx), Vec::<String>::new());
}

#[gpui_kit::test]
fn the_panel_groups_the_store_status_and_collapses(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = scm_workspace(cx);
    let all = [
        "# Staged 2",
        "M a.txt",
        "M c.txt",
        "# Changes 2",
        "M b.txt",
        "M c.txt",
        "# Untracked 1",
        "U new.txt",
    ];
    assert_eq!(scm_rows(&workspace, cx), all);

    scm_click(&workspace, cx, "Staged", "# Staged 2");
    assert_eq!(
        scm_rows(&workspace, cx),
        all[..1]
            .iter()
            .chain(&all[3..])
            .copied()
            .collect::<Vec<_>>()
    );
    scm_click(&workspace, cx, "Staged", "# Staged 2");
    assert_eq!(scm_rows(&workspace, cx), all);
}

#[gpui_kit::test]
fn each_group_opens_its_own_diff(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = scm_workspace(cx);
    scm_click(&workspace, cx, "Staged", "M c.txt");
    assert_eq!(layout(&workspace, cx), [["c.txt · Staged"]]);
    assert_eq!(
        diff_text(&workspace, cx),
        "--- a/c.txt\n+++ b/c.txt\n@@ -1 +1 @@\n-c\n+c1\n"
    );

    // The same file's unstaged layer is another tab.
    scm_click(&workspace, cx, "Changes", "M c.txt");
    assert_eq!(
        layout(&workspace, cx),
        [["c.txt · Staged", "c.txt · Unstaged"]]
    );
    assert_eq!(
        diff_text(&workspace, cx),
        "--- a/c.txt\n+++ b/c.txt\n@@ -1 +1 @@\n-c1\n+c2\n"
    );

    // Untracked files diff against nothing.
    scm_click(&workspace, cx, "Untracked", "U new.txt");
    assert_eq!(
        diff_text(&workspace, cx),
        "--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+n\n"
    );

    // Staging the rest empties the unstaged diff and moves the staged one.
    git(dir.path(), &["add", "c.txt"]);
    dispatch(cx, Box::new(commands::RefreshSourceControl));
    scm_click(&workspace, cx, "Staged", "M c.txt");
    assert_eq!(
        diff_text(&workspace, cx),
        "--- a/c.txt\n+++ b/c.txt\n@@ -1 +1 @@\n-c\n+c2\n"
    );
    let unstaged = read(&workspace, cx, |ws, cx| {
        let pane = ws.active_pane(cx).expect("a pane");
        let panel = ws.panel(pane.panels[1], cx).expect("the unstaged tab");
        let diff = panel.as_any().downcast_ref::<Entity<DiffPanel>>().cloned();
        diff.expect("a diff tab").read(cx).showing()
    });
    assert_eq!(unstaged, "[No changes]");
}

#[gpui_kit::test]
fn a_file_deleted_on_disk_shows_its_lines_removed(cx: &mut TestAppContext) {
    let (workspace, cx, dir) =
        open_repo_workspace(cx, &[("a.txt", "one\ntwo\n"), ("b.txt", "b\n")]);
    std::fs::remove_file(dir.child("a.txt").path()).expect("delete file");
    dispatch(cx, Box::new(commands::ShowSourceControl));
    disk_batch(&workspace, cx, vec![dir.child("a.txt").to_path_buf()]);
    assert_eq!(scm_rows(&workspace, cx), ["# Changes 1", "D a.txt"]);
    scm_click(&workspace, cx, "Changes", "D a.txt");
    assert_eq!(
        diff_text(&workspace, cx),
        "--- a/a.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-one\n-two\n"
    );
}

#[gpui_kit::test]
fn reveal_in_explorer_opens_the_folders_and_selects_the_file(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("src/deep/x.rs", "x\n")]);
    let x = dir.child("src/deep/x.rs");
    dispatch(cx, Box::new(commands::ShowSourceControl));
    cx.update(|window, cx| {
        workspace.update(cx, |ws, cx| ws.reveal(x.path(), window, cx));
    });
    cx.run_until_parked();
    assert!(read(&workspace, cx, |ws, _| ws.panel == Panel::Files));
    let selected = read(&workspace, cx, |ws, cx| ws.tree.read(cx).selected(cx));
    assert_eq!(selected.as_deref(), Some(x.path()));
}

#[gpui_kit::test]
fn the_panel_and_diff_sources_come_back(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = scm_workspace(cx);
    scm_click(&workspace, cx, "Staged", "M c.txt");
    scm_click(&workspace, cx, "Changes", "M c.txt");
    let state = saved(&workspace, cx);
    assert_eq!(
        state.view.panel,
        projects::state::SidebarPanel::SourceControl
    );

    let (restored, cx) = reopen(cx, dir.path(), state);
    assert!(read(&restored, cx, |ws, _| ws.panel == Panel::SourceControl));
    assert_eq!(
        layout(&restored, cx),
        [["c.txt · Staged", "c.txt · Unstaged"]]
    );
    assert!(diff_text(&restored, cx).ends_with("-c1\n+c2\n"));
}

#[gpui_kit::test]
fn a_conflict_opens_the_merge_editor(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("f.txt", "base\n")]);
    git(dir.path(), &["checkout", "-q", "-b", "other"]);
    dir.child("f.txt")
        .write_str("theirs\n")
        .expect("write file");
    git(dir.path(), &["commit", "-q", "-am", "theirs"]);
    git(dir.path(), &["checkout", "-q", "main"]);
    dir.child("f.txt").write_str("ours\n").expect("write file");
    git(dir.path(), &["commit", "-q", "-am", "ours"]);
    // The merge stops on the conflict, so its exit code is not checked.
    std::process::Command::new("git")
        .args([
            "-c",
            "user.name=openAE",
            "-c",
            "user.email=openae@example.com",
            "merge",
            "other",
        ])
        .current_dir(dir.path())
        .output()
        .expect("git runs");
    dispatch(cx, Box::new(commands::ShowSourceControl));
    dispatch(cx, Box::new(commands::RefreshSourceControl));
    assert_eq!(scm_rows(&workspace, cx), ["# Conflicts 1", "! f.txt"]);
    scm_click(&workspace, cx, "Conflicts", "! f.txt");
    assert_eq!(layout(&workspace, cx), [["f.txt · Merge"]]);
}

/// Clicks the `button` (`scm-stage`, `scm-unstage`, `scm-discard`) on the
/// row reading `row` under `group`, or on the group's header when `row` is
/// `None`.
fn scm_button(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    group: &str,
    row: Option<&str>,
    button: &'static str,
) {
    let rows = scm_rows(workspace, cx);
    let header = rows
        .iter()
        .position(|text| text.starts_with(&format!("# {group} ")))
        .unwrap_or_else(|| panic!("no {group} group in {rows:?}"));
    let ix = match row {
        None => header,
        Some(row) => {
            header
                + rows[header..]
                    .iter()
                    .position(|text| text == row)
                    .unwrap_or_else(|| panic!("no {row} under {group} in {rows:?}"))
        }
    };
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    // The buttons show while the pointer is over the row.
    cx.update(|window, cx| window.hover(("scm-row", ix), cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.click((button, ix), cx));
    cx.run_until_parked();
}

fn scm_asked(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<String> {
    read(workspace, cx, |ws, cx| {
        ws.source_control
            .read(cx)
            .asked()
            .map(|prompt| prompt.title.to_string())
    })
}

#[gpui_kit::test]
fn files_stage_unstage_and_discard_from_their_rows(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = scm_workspace(cx);
    // The app's git reads the user's config; pin line endings for the test.
    git(dir.path(), &["config", "core.autocrlf", "false"]);

    scm_button(&workspace, cx, "Changes", Some("M b.txt"), "scm-stage");
    scm_button(&workspace, cx, "Staged", Some("M a.txt"), "scm-unstage");
    assert_eq!(
        scm_rows(&workspace, cx)[..7],
        [
            "# Staged 2",
            "M b.txt",
            "M c.txt",
            "# Changes 2",
            "M a.txt",
            "M c.txt",
            "# Untracked 1",
        ]
    );

    // Discarding keeps what is staged, after asking.
    scm_button(&workspace, cx, "Changes", Some("M c.txt"), "scm-discard");
    assert_eq!(
        scm_asked(&workspace, cx).as_deref(),
        Some("Discard changes to c.txt?")
    );
    let read_file = |name: &str| std::fs::read_to_string(dir.path().join(name)).expect("read file");
    assert_eq!(read_file("c.txt"), "c1\n");

    // An untracked file is thrown away, not restored.
    scm_button(
        &workspace,
        cx,
        "Untracked",
        Some("U new.txt"),
        "scm-discard",
    );
    let bin = if cfg!(windows) {
        "Recycle Bin"
    } else {
        "Trash"
    };
    assert_eq!(
        scm_asked(&workspace, cx),
        Some(format!("Move new.txt to the {bin}?"))
    );
    assert!(!dir.path().join("new.txt").exists());
    assert_eq!(
        scm_rows(&workspace, cx),
        ["# Staged 2", "M b.txt", "M c.txt", "# Changes 1", "M a.txt",]
    );
    assert_eq!(write_error(&workspace, cx), None);
}

#[gpui_kit::test]
fn group_buttons_and_commands_act_on_every_file(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = scm_workspace(cx);
    git(dir.path(), &["config", "core.autocrlf", "false"]);

    scm_button(&workspace, cx, "Changes", None, "scm-stage");
    assert_eq!(
        scm_rows(&workspace, cx)[..4],
        ["# Staged 3", "M a.txt", "M b.txt", "M c.txt"]
    );
    scm_button(&workspace, cx, "Staged", None, "scm-unstage");
    assert_eq!(
        scm_rows(&workspace, cx)[..4],
        ["# Changes 3", "M a.txt", "M b.txt", "M c.txt"]
    );

    // Discard all, after one question for all of them.
    scm_button(&workspace, cx, "Changes", None, "scm-discard");
    assert_eq!(
        scm_asked(&workspace, cx).as_deref(),
        Some("Discard changes to 3 files?")
    );
    assert_eq!(
        scm_rows(&workspace, cx)[..2],
        ["# Untracked 1", "U new.txt"]
    );

    dispatch(cx, Box::new(commands::StageAll));
    assert_eq!(scm_rows(&workspace, cx)[..2], ["# Staged 1", "A new.txt"]);
    dispatch(cx, Box::new(commands::UnstageAll));
    assert_eq!(
        scm_rows(&workspace, cx)[..2],
        ["# Untracked 1", "U new.txt"]
    );
}

#[gpui_kit::test]
fn a_failed_write_shows_until_one_works(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = scm_workspace(cx);
    let repo = read(&workspace, cx, |ws, _| ws.repo.clone());
    cx.update(|_, cx| {
        repo.update(cx, |repo, cx| {
            repo.write(
                crate::git::repo_store::GitWrite::Discard(vec!["missing.txt".into()]),
                cx,
            )
        })
    });
    cx.run_until_parked();
    let error = write_error(&workspace, cx).expect("an error");
    assert!(
        error.starts_with("Pathspec 'missing.txt' did not match"),
        "{error}"
    );

    scm_button(&workspace, cx, "Changes", Some("M b.txt"), "scm-stage");
    assert_eq!(write_error(&workspace, cx), None);
}

#[gpui_kit::test]
fn a_staged_rename_unstages_whole(cx: &mut TestAppContext) {
    let text = "a file that moves\nwith a few lines\n";
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("old.txt", text)]);
    git(dir.path(), &["mv", "old.txt", "new.txt"]);
    dispatch(cx, Box::new(commands::ShowSourceControl));
    dispatch(cx, Box::new(commands::RefreshSourceControl));
    assert_eq!(scm_rows(&workspace, cx), ["# Staged 1", "R new.txt"]);
    scm_button(&workspace, cx, "Staged", Some("R new.txt"), "scm-unstage");
    assert_eq!(
        scm_rows(&workspace, cx),
        ["# Changes 1", "D old.txt", "# Untracked 1", "U new.txt"]
    );
}
