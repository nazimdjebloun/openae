//! What comes back after a restart, and switching projects in one window.

use std::path::Path;
use std::time::Duration;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use super::super::Workspace;
use super::{
    diff_text, dispatch, layout, open_diff, open_file, open_repo_workspace, open_workspace, read,
    reopen, run, saved, shown_diff, shown_texts, tab_count,
};
use crate::commands;

/// Two panes: a.txt and b.txt (a showing) on the left, a.txt and c.txt (c
/// showing) on the right, which is active.
fn two_panes(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, dir: &Path) {
    open_file(workspace, cx, &dir.join("a.txt"));
    run(workspace, cx, "ctrl-\\");
    open_file(workspace, cx, &dir.join("c.txt"));
    run(workspace, cx, "ctrl-1");
    open_file(workspace, cx, &dir.join("b.txt"));
    run(workspace, cx, "ctrl-shift-tab");
    run(workspace, cx, "ctrl-2");
    assert_eq!(
        layout(workspace, cx),
        [["a.txt", "b.txt"], ["a.txt", "c.txt"]]
    );
    assert_eq!(shown_tabs(workspace, cx), [0, 1]);
}

/// Each pane's displayed tab index.
fn shown_tabs(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<usize> {
    read(workspace, cx, |ws, cx| {
        ws.panes(cx).iter().map(|pane| pane.active_ix).collect()
    })
}

#[gpui_kit::test]
fn a_restart_puts_the_workspace_back(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    dir.child("src/deep/x.txt")
        .write_str("x")
        .expect("write file");
    two_panes(&workspace, cx, dir.path());
    run(&workspace, cx, "ctrl-b");
    // The panes have their size once the sidebar is all the way shut.
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let mut state = saved(&workspace, cx);
    assert!(!state.sidebar_open);
    state.expanded = vec!["src".into(), "src/deep".into()];

    let (restored, cx) = reopen(cx, dir.path(), state.clone());
    assert_eq!(
        layout(&restored, cx),
        [["a.txt", "b.txt"], ["a.txt", "c.txt"]]
    );
    assert_eq!(shown_tabs(&restored, cx), [0, 1]);
    assert!(!read(&restored, cx, |ws, _| ws.sidebar_open));
    assert_eq!(
        shown_texts(&restored, cx),
        ["a.txt", "b.txt", "a.txt", "c.txt"]
    );
    // Folders reopen as they load, and the next save sees them open.
    let again = saved(&restored, cx);
    assert_eq!(again.expanded, ["src", "src/deep"]);
    assert_eq!(again.dock, state.dock);
}

#[gpui_kit::test]
fn a_file_deleted_meanwhile_is_skipped(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    two_panes(&workspace, cx, dir.path());
    let state = saved(&workspace, cx);
    std::fs::remove_file(dir.path().join("c.txt")).expect("remove file");
    std::fs::remove_file(dir.path().join("b.txt")).expect("remove file");

    let (restored, cx) = reopen(cx, dir.path(), state);
    assert_eq!(layout(&restored, cx), [["a.txt"], ["a.txt"]]);
}

#[gpui_kit::test]
fn a_layout_of_only_missing_files_opens_empty(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    open_file(&workspace, cx, dir.child("a.txt").path());
    let state = saved(&workspace, cx);
    std::fs::remove_file(dir.path().join("a.txt")).expect("remove file");

    let (restored, cx) = reopen(cx, dir.path(), state);
    assert_eq!(tab_count(&restored, cx), 0);
}

#[gpui_kit::test]
fn diff_tabs_and_their_view_come_back(cx: &mut TestAppContext) {
    use gpui_kit::component::diff::DiffMode;
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("a.txt", "a\n")]);
    let a = dir.child("a.txt");
    a.write_str("b\n").expect("write file");
    open_diff(&workspace, cx, a.path());
    dispatch(cx, Box::new(commands::ToggleDiffMode));
    let state = saved(&workspace, cx);
    assert!(state.diff.side_by_side);

    let (restored, cx) = reopen(cx, dir.path(), state);
    assert_eq!(layout(&restored, cx), [["a.txt · Diff"]]);
    assert!(diff_text(&restored, cx).contains("+b"));
    let diff = shown_diff(&restored, cx).expect("a diff tab");
    assert_eq!(cx.update(|_, cx| diff.read(cx).mode(cx)).0, DiffMode::Split);
}

#[gpui_kit::test]
fn switching_projects_reopens_the_folder_in_this_window(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_workspace(cx);
    open_file(&workspace, cx, dir.child("a.txt").path());
    assert_eq!(layout(&workspace, cx), [["a.txt"]]);

    // The open folder is already here: nothing changes.
    cx.update(|window, cx| {
        workspace.update(cx, |ws, cx| {
            ws.open_path(dir.path().to_path_buf(), window, cx)
        });
    });
    cx.run_until_parked();
    assert_eq!(layout(&workspace, cx), [["a.txt"]]);

    let other = TempDir::new().expect("temp dir");
    other.child("z.txt").write_str("z.txt").expect("write file");
    cx.update(|window, cx| {
        workspace.update(cx, |ws, cx| {
            ws.open_path(other.path().to_path_buf(), window, cx)
        });
    });
    cx.run_until_parked();
    // Same workspace, in the same window: the new folder is open and the
    // old folder's tabs are gone.
    assert_eq!(
        read(&workspace, cx, |ws, _| ws.root.clone()),
        other.path().to_path_buf()
    );
    assert_eq!(tab_count(&workspace, cx), 0);
    open_file(&workspace, cx, other.child("z.txt").path());
    assert_eq!(layout(&workspace, cx), [["z.txt"]]);
    assert_eq!(shown_texts(&workspace, cx), ["z.txt"]);
}

#[gpui_kit::test]
fn clicking_a_rail_project_switches_and_restores_its_tabs(cx: &mut TestAppContext) {
    let dir = TempDir::new().expect("temp dir");
    dir.child("a.txt").write_str("a.txt").expect("write file");
    let other = TempDir::new().expect("temp dir");
    other.child("z.txt").write_str("z.txt").expect("write file");
    cx.update(|cx| {
        gpui_kit::init(cx);
        commands::init(cx);
    });
    let (settings, projects, first, second) = cx.update(|cx| {
        let settings = cx.new(|_| crate::settings_store::SettingsStore::in_memory());
        let projects = cx.new(|_| crate::project_store::ProjectStore::in_memory());
        let first = projects
            .update(cx, |store, cx| store.add_path(dir.path(), cx))
            .expect("add first");
        let second = projects
            .update(cx, |store, cx| store.add_path(other.path(), cx))
            .expect("add second");
        (settings, projects, first, second)
    });
    let (workspace, cx) = super::add_rooted_window(cx, |window, cx| {
        cx.new(|cx| Workspace::new(settings, projects, Some(first.clone()), None, window, cx))
    });
    cx.run_until_parked();
    open_file(&workspace, cx, dir.child("a.txt").path());
    assert_eq!(layout(&workspace, cx), [["a.txt"]]);

    cx.update(|window, cx| window.click(format!("rail-project-{}", second.as_str()), cx));
    cx.run_until_parked();
    assert_eq!(
        read(&workspace, cx, |ws, _| ws.root.clone()),
        other.path().to_path_buf()
    );
    assert_eq!(tab_count(&workspace, cx), 0);

    cx.update(|window, cx| window.click(format!("rail-project-{}", first.as_str()), cx));
    cx.run_until_parked();
    assert_eq!(
        read(&workspace, cx, |ws, _| ws.root.clone()),
        dir.path().to_path_buf()
    );
    assert_eq!(layout(&workspace, cx), [["a.txt"]]);
}

#[gpui_kit::test]
fn switching_projects_saves_the_old_one_and_restores_it_on_return(cx: &mut TestAppContext) {
    let dir = TempDir::new().expect("temp dir");
    dir.child("a.txt").write_str("a.txt").expect("write file");
    let other = TempDir::new().expect("temp dir");
    other.child("z.txt").write_str("z.txt").expect("write file");
    let state_dir = TempDir::new().expect("temp dir");
    cx.update(|cx| {
        gpui_kit::init(cx);
        commands::init(cx);
    });
    let (settings, projects, initial) = cx.update(|cx| {
        let settings = cx.new(|_| crate::settings_store::SettingsStore::in_memory());
        let projects = cx.new(|_| {
            crate::project_store::ProjectStore::load(Some(state_dir.path().to_path_buf()))
        });
        let initial = projects
            .update(cx, |store, cx| store.add_path(dir.path(), cx))
            .expect("add initial");
        (settings, projects, initial)
    });
    let (workspace, cx) = super::add_rooted_window(cx, |window, cx| {
        cx.new(|cx| Workspace::new(settings, projects.clone(), Some(initial), None, window, cx))
    });
    cx.run_until_parked();
    open_file(&workspace, cx, dir.child("a.txt").path());

    cx.update(|window, cx| {
        workspace.update(cx, |ws, cx| {
            ws.open_path(other.path().to_path_buf(), window, cx)
        });
    });
    cx.run_until_parked();
    cx.update(|_, cx| projects.update(cx, |store, _| store.flush_blocking()));

    let loaded = cx.update(|_, cx| projects.read(cx).registry().clone());
    assert_eq!(
        loaded.last_or_recent().map(|project| project.path.clone()),
        Some(other.path().to_path_buf())
    );
    let first = loaded
        .find_by_path(dir.path())
        .expect("first project")
        .clone();
    assert!(projects::project_state_path(state_dir.path(), &first.id).is_file());

    // Coming back puts the old folder's tabs back, in this window.
    cx.update(|window, cx| {
        workspace.update(cx, |ws, cx| {
            ws.open_path(dir.path().to_path_buf(), window, cx)
        });
    });
    cx.run_until_parked();
    assert_eq!(layout(&workspace, cx), [["a.txt"]]);
    cx.update(|_, cx| projects.update(cx, |store, _| store.flush_blocking()));
    let loaded = cx.update(|_, cx| projects.read(cx).registry().clone());
    assert_eq!(
        loaded.last_or_recent().map(|project| project.path.clone()),
        Some(dir.path().to_path_buf())
    );
}
