//! The History tab: the log, paging, search, branches, a commit's detail and
//! compares.

use std::path::Path;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use super::super::Workspace;
use super::{
    commit_at, diff_text, dispatch, git, history, history_click, history_file_click, history_tab,
    layout, open_repo_workspace, reopen, run, saved, scm_click, scm_workspace, settle,
};
use crate::commands;

/// `first`, then `second` (tag v1, a body), then `rename b` (b.txt renamed
/// to c.txt and edited) on main; `side only` on branch side from `second`.
/// The History tab open.
fn history_workspace(
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, &mut VisualTestContext, TempDir) {
    let files = [("a.txt", "one\n"), ("b.txt", "1\n2\n3\n4\n5\n")];
    let (workspace, cx, dir) = open_repo_workspace(cx, &files);
    dir.child("a.txt")
        .write_str("one\ntwo\n")
        .expect("write file");
    git(dir.path(), &["add", "-A"]);
    commit_at(dir.path(), "second\n\nThe body says why.", 100);
    git(dir.path(), &["tag", "v1"]);
    git(dir.path(), &["mv", "b.txt", "c.txt"]);
    dir.child("c.txt")
        .write_str("1\n2\n3\n4\n5\n6\n")
        .expect("write file");
    git(dir.path(), &["add", "-A"]);
    commit_at(dir.path(), "rename b", 200);
    git(dir.path(), &["checkout", "-q", "-b", "side", "v1"]);
    dir.child("side.txt").write_str("s\n").expect("write file");
    git(dir.path(), &["add", "-A"]);
    commit_at(dir.path(), "side only", 300);
    git(dir.path(), &["checkout", "-q", "main"]);
    dispatch(cx, Box::new(commands::RefreshSourceControl));
    dispatch(cx, Box::new(commands::ShowHistory));
    (workspace, cx, dir)
}

#[gpui_kit::test]
fn the_history_tab_lists_commits_newest_first_with_their_labels(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = history_workspace(cx);
    assert_eq!(layout(&workspace, cx), [["History"]]);
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.subjects(cx)),
        ["rename b", "second", "first"]
    );
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.labels(cx)),
        ["rename b: main", "second: v1"]
    );
    // The command and the Source Control header button turn to the same tab.
    dispatch(cx, Box::new(commands::ShowHistory));
    dispatch(cx, Box::new(commands::ShowSourceControl));
    settle(cx);
    cx.update(|window, cx| window.click("scm-history", cx));
    cx.run_until_parked();
    assert_eq!(layout(&workspace, cx), [["History"]]);
}

/// Adds `count` commits on main, `c1` to `c<count>`, each a second apart.
fn many_commits(dir: &Path, count: usize) {
    use std::io::Write as _;
    let now = crate::when::unix_now();
    let mut stream = String::new();
    for n in 1..=count {
        let message = format!("c{n}");
        let text = format!("{n}\n");
        stream += &format!(
            "commit refs/heads/main\ncommitter openAE <openae@example.com> {} +0000\n",
            now + n as i64
        );
        stream += &format!("data {}\n{message}\n", message.len());
        if n == 1 {
            stream += "from refs/heads/main^0\n";
        }
        stream += &format!("M 644 inline n.txt\ndata {}\n{text}\n", text.len());
    }
    let mut import = std::process::Command::new("git")
        .args(["fast-import", "--quiet"])
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("git runs");
    import
        .stdin
        .take()
        .expect("stdin")
        .write_all(stream.as_bytes())
        .expect("write stream");
    assert!(import.wait().expect("git finishes").success());
    git(dir, &["reset", "-q", "--hard"]);
}

#[gpui_kit::test]
fn the_log_loads_the_next_page_as_the_list_nears_its_end(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("n.txt", "0\n")]);
    many_commits(dir.path(), 250);
    dispatch(cx, Box::new(commands::RefreshSourceControl));
    dispatch(cx, Box::new(commands::ShowHistory));
    let tab = history_tab(&workspace, cx);
    cx.update(|window, cx| tab.update(cx, |tab, cx| tab.set_page(100, window, cx)));
    settle(cx);
    let subjects = history(&workspace, cx, |tab, cx| tab.subjects(cx));
    assert_eq!(subjects.len(), 100);
    assert_eq!(subjects[0], "c250");
    assert!(history(&workspace, cx, |tab, cx| tab.has_more(cx)));

    // Scrolling to the end asks for the next page, until the log runs out.
    let down =
        gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-100_000.)));
    for loaded in [200, 251] {
        cx.update(|window, cx| window.scroll("history-list", down, cx));
        settle(cx);
        assert_eq!(
            history(&workspace, cx, |tab, cx| tab.subjects(cx)).len(),
            loaded
        );
    }
    let subjects = history(&workspace, cx, |tab, cx| tab.subjects(cx));
    assert_eq!(subjects[250], "first");
    assert!(!history(&workspace, cx, |tab, cx| tab.has_more(cx)));
}

#[gpui_kit::test]
fn search_narrows_the_log_and_clearing_it_brings_everything_back(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = history_workspace(cx);
    let search = history(&workspace, cx, |tab, _| tab.search().clone());
    cx.update(|window, cx| search.update(cx, |search, cx| search.focus(window, cx)));
    cx.update(|window, cx| window.input("RENAME", cx));
    // Nothing happens until typing stops.
    cx.run_until_parked();
    assert_eq!(history(&workspace, cx, |tab, cx| tab.subjects(cx)).len(), 3);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.subjects(cx)),
        ["rename b"]
    );

    cx.update(|window, cx| search.update(cx, |search, cx| search.replace_all("", window, cx)));
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    assert_eq!(history(&workspace, cx, |tab, cx| tab.subjects(cx)).len(), 3);
}

#[gpui_kit::test]
fn the_all_branches_toggle_picks_up_another_branchs_commit(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = history_workspace(cx);
    settle(cx);
    cx.update(|window, cx| window.click("history-all-branches", cx));
    cx.run_until_parked();
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.subjects(cx)),
        ["side only", "rename b", "second", "first"]
    );
    assert!(
        history(&workspace, cx, |tab, cx| tab.labels(cx)).contains(&"side only: side".to_owned())
    );
    cx.update(|window, cx| window.click("history-all-branches", cx));
    cx.run_until_parked();
    assert_eq!(history(&workspace, cx, |tab, cx| tab.subjects(cx)).len(), 3);
}

#[gpui_kit::test]
fn a_commit_shows_its_files_and_a_file_opens_its_commit_diff(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = history_workspace(cx);
    history_click(&workspace, cx, "second", false);
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.detail_text(cx)),
        ["second", "M a.txt"]
    );
    history_file_click(&workspace, cx, "M a.txt");
    let short = history(&workspace, cx, |tab, cx| tab.selected_short(cx));
    assert_eq!(
        layout(&workspace, cx),
        [vec!["History".to_owned(), format!("a.txt · {short}")]]
    );
    assert_eq!(
        diff_text(&workspace, cx),
        "--- a/a.txt\n+++ b/a.txt\n@@ -1 +1,2 @@\n one\n+two\n"
    );

    // A rename diffs the old name's text against the new name's.
    dispatch(cx, Box::new(commands::ShowHistory));
    history_click(&workspace, cx, "rename b", false);
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.detail_text(cx)),
        ["rename b", "R c.txt"]
    );
    history_file_click(&workspace, cx, "R c.txt");
    assert_eq!(
        diff_text(&workspace, cx),
        "--- a/b.txt\n+++ b/c.txt\n@@ -1,5 +1,6 @@\n 1\n 2\n 3\n 4\n 5\n+6\n"
    );
}

#[gpui_kit::test]
fn ctrl_click_compares_two_commits(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = history_workspace(cx);
    history_click(&workspace, cx, "rename b", false);
    history_click(&workspace, cx, "first", true);
    let detail = history(&workspace, cx, |tab, cx| tab.detail_text(cx));
    assert!(detail[0].contains(".."), "{detail:?}");
    assert_eq!(detail[1..], ["M a.txt", "R c.txt"]);
    history_file_click(&workspace, cx, "M a.txt");
    // From the older commit to the newer, whichever was clicked first.
    assert_eq!(
        diff_text(&workspace, cx),
        "--- a/a.txt\n+++ b/a.txt\n@@ -1 +1,2 @@\n one\n+two\n"
    );

    // A plain click goes back to one commit.
    dispatch(cx, Box::new(commands::ShowHistory));
    history_click(&workspace, cx, "first", false);
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.detail_text(cx))[0],
        "first"
    );
}

#[gpui_kit::test]
fn a_new_commit_shows_up_and_the_selection_stays(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = history_workspace(cx);
    history_click(&workspace, cx, "second", false);
    dir.child("a.txt").write_str("three\n").expect("write file");
    git(dir.path(), &["add", "-A"]);
    commit_at(dir.path(), "third", 400);
    dispatch(cx, Box::new(commands::RefreshSourceControl));
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.subjects(cx)),
        ["third", "rename b", "second", "first"]
    );
    assert_eq!(
        history(&workspace, cx, |tab, cx| tab.selected_subject(cx)).as_deref(),
        Some("second")
    );
}

#[gpui_kit::test]
fn clicking_a_stash_shows_it_in_the_history_tab(cx: &mut TestAppContext) {
    let (workspace, cx, _dir) = scm_workspace(cx);
    scm_click(&workspace, cx, "Stashes", "stash wip");
    assert_eq!(layout(&workspace, cx), [["History"]]);
    let detail = history(&workspace, cx, |tab, cx| tab.detail_text(cx));
    assert_eq!(detail, ["On main: wip", "M b.txt"]);
}

#[gpui_kit::test]
fn the_history_tab_and_a_commit_diff_come_back(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = history_workspace(cx);
    history_click(&workspace, cx, "rename b", false);
    history_file_click(&workspace, cx, "R c.txt");
    let short = history(&workspace, cx, |tab, cx| tab.selected_short(cx));
    let tabs = [vec!["History".to_owned(), format!("c.txt · {short}")]];
    assert_eq!(layout(&workspace, cx), tabs);
    let state = saved(&workspace, cx);

    let (restored, cx) = reopen(cx, dir.path(), state);
    assert_eq!(layout(&restored, cx), tabs);
    let text = diff_text(&restored, cx);
    assert!(text.starts_with("--- a/b.txt\n+++ b/c.txt\n"), "{text}");
    // The restored tab reads the log once the repo is known.
    run(&restored, cx, "ctrl-1");
    let history_view = history_tab(&restored, cx);
    let subjects = cx.update(|_, cx| history_view.read(cx).subjects(cx));
    assert_eq!(subjects, ["rename b", "second", "first"]);
}
