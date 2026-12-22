//! Staging, unstaging and discarding single blocks and picked lines.

use std::path::Path;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use gpui_kit::component::diff::DiffSide;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use super::super::Workspace;
use super::{disk_batch, git, git_out, open_repo_workspace, pin_git_config, shown_diff};
use crate::git::diff_panel::{DiffPanel, DiffSource, DiffTarget};

const TWELVE: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\neleven\ntwelve\n";

/// A repo with f.txt changed in two places (`two` to `TWO`, and a new last
/// line), and its diff from `source` open.
fn lines_workspace(
    cx: &mut TestAppContext,
    source: DiffSource,
) -> (
    Entity<Workspace>,
    &mut VisualTestContext,
    TempDir,
    Entity<DiffPanel>,
) {
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("f.txt", TWELVE)]);
    pin_git_config(dir.path());
    let f = dir.child("f.txt");
    f.write_str(&format!("{}thirteen\n", TWELVE.replace("two", "TWO")))
        .expect("write file");
    if source == DiffSource::Staged {
        git(dir.path(), &["add", "f.txt"]);
    }
    disk_batch(&workspace, cx, vec![f.to_path_buf()]);
    open_source_diff(&workspace, cx, f.path(), source);
    let diff = shown_diff(&workspace, cx).expect("a diff tab");
    (workspace, cx, dir, diff)
}

fn open_source_diff(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    path: &Path,
    source: DiffSource,
) {
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_diff(DiffTarget::new(path, source), window, cx);
        });
    });
    cx.run_until_parked();
}

/// f.txt in the index.
fn indexed(dir: &Path) -> String {
    git_out(dir, &["show", ":f.txt"])
}

fn blocks(diff: &Entity<DiffPanel>, cx: &mut VisualTestContext) -> Vec<(DiffSide, usize)> {
    cx.update(|_, cx| diff.read(cx).block_buttons(cx))
}

#[gpui_kit::test]
fn changes_stage_block_by_block_from_the_gutter(cx: &mut TestAppContext) {
    let (_workspace, cx, dir, diff) = lines_workspace(cx, DiffSource::Unstaged);
    assert_eq!(
        blocks(&diff, cx),
        [(DiffSide::Original, 2), (DiffSide::Modified, 13)],
        "one button at the start of each block"
    );
    let first = gpui_kit::component::diff::DiffLinePosition::new(
        cx.update(|_, cx| diff.read(cx).block_path(cx))
            .expect("a file"),
        DiffSide::Original,
        2,
    );
    cx.update(|window, cx| diff.update(cx, |d, cx| d.apply_block(&first, window, cx)));
    cx.run_until_parked();
    assert_eq!(indexed(dir.path()), TWELVE.replace("two", "TWO"));
    assert_eq!(
        blocks(&diff, cx),
        [(DiffSide::Modified, 13)],
        "the unstaged diff keeps only the other block"
    );
}

#[gpui_kit::test]
fn selected_lines_stage_and_discard(cx: &mut TestAppContext) {
    let (_workspace, cx, dir, diff) = lines_workspace(cx, DiffSource::Unstaged);
    // Only the added `TWO`: `two` stays in the index beside it.
    cx.update(|_, cx| {
        diff.update(cx, |d, cx| {
            d.select_lines(DiffSide::Modified, 1, DiffSide::Modified, 3, cx)
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.click("diff-stage-lines", cx));
    cx.run_until_parked();
    assert!(
        indexed(dir.path()).starts_with("one\ntwo\nTWO\nthree\n"),
        "{}",
        indexed(dir.path())
    );

    // Across both sides: the removed `two` and the added `thirteen`.
    cx.update(|_, cx| {
        diff.update(cx, |d, cx| {
            d.select_lines(DiffSide::Original, 2, DiffSide::Modified, 13, cx)
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.click("diff-discard-lines", cx));
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| diff.read(cx).asked().cloned()).as_deref(),
        Some("Discard these 2 lines?")
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("f.txt")).expect("read"),
        TWELVE.replace("two", "two\nTWO"),
        "the disk matches the index again"
    );
}

#[gpui_kit::test]
fn staged_lines_unstage(cx: &mut TestAppContext) {
    let (_workspace, cx, dir, diff) = lines_workspace(cx, DiffSource::Staged);
    assert_eq!(
        blocks(&diff, cx),
        [(DiffSide::Original, 2), (DiffSide::Modified, 13)]
    );
    cx.update(|_, cx| {
        diff.update(cx, |d, cx| {
            d.select_lines(DiffSide::Modified, 13, DiffSide::Modified, 13, cx)
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.click("diff-unstage-lines", cx));
    cx.run_until_parked();
    assert_eq!(indexed(dir.path()), TWELVE.replace("two", "TWO"));
    assert!(
        std::fs::read_to_string(dir.path().join("f.txt"))
            .expect("read")
            .ends_with("thirteen\n"),
        "the file on disk keeps it"
    );
}

#[gpui_kit::test]
fn new_files_and_head_diffs_pick_no_lines(cx: &mut TestAppContext) {
    let (workspace, cx, dir) = open_repo_workspace(cx, &[("f.txt", TWELVE)]);
    let new = dir.child("new.txt");
    new.write_str("n\n").expect("write file");
    git(dir.path(), &["add", "new.txt"]);
    dir.child("f.txt")
        .write_str("changed\n")
        .expect("write file");
    disk_batch(
        &workspace,
        cx,
        vec![new.to_path_buf(), dir.child("f.txt").to_path_buf()],
    );
    open_source_diff(&workspace, cx, new.path(), DiffSource::Staged);
    let diff = shown_diff(&workspace, cx).expect("a diff tab");
    assert_eq!(blocks(&diff, cx), [], "git takes a new file whole");
    open_source_diff(&workspace, cx, &dir.path().join("f.txt"), DiffSource::Head);
    let diff = shown_diff(&workspace, cx).expect("a diff tab");
    assert_eq!(blocks(&diff, cx), [], "HEAD against disk spans the index");
}

#[gpui_kit::test]
fn lines_git_refuses_show_in_the_tab(cx: &mut TestAppContext) {
    let (_workspace, cx, dir, diff) = lines_workspace(cx, DiffSource::Unstaged);
    cx.update(|_, cx| {
        diff.update(cx, |d, cx| {
            d.select_lines(DiffSide::Modified, 13, DiffSide::Modified, 13, cx)
        })
    });
    cx.run_until_parked();
    // The file goes back before the tab hears of it: git has nothing to pick.
    std::fs::write(dir.path().join("f.txt"), TWELVE).expect("write file");
    cx.update(|window, cx| window.click("diff-stage-lines", cx));
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| diff.read(cx).line_error().cloned())
            .as_deref(),
        Some("There are no changes in this file to pick from")
    );
    cx.update(|window, cx| window.click("diff-line-error-close", cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| diff.read(cx).line_error().cloned()), None);
}

#[gpui_kit::test]
fn the_tab_follows_the_index_while_the_file_stays_partly_staged(cx: &mut TestAppContext) {
    let (_workspace, cx, dir, diff) = lines_workspace(cx, DiffSource::Unstaged);
    let select = |cx: &mut VisualTestContext, side, start, end| {
        cx.update(|_, cx| diff.update(cx, |d, cx| d.select_lines(side, start, side, end, cx)));
        cx.run_until_parked();
        cx.update(|window, cx| window.click("diff-stage-lines", cx));
        cx.run_until_parked();
    };
    // Partly staged: `thirteen`.
    select(cx, DiffSide::Modified, 13, 13);
    assert_eq!(blocks(&diff, cx), [(DiffSide::Original, 2)]);
    // Still partly staged after `TWO` too, but the tab reads the index again.
    select(cx, DiffSide::Modified, 2, 2);
    assert!(indexed(dir.path()).starts_with("one\ntwo\nTWO\n"));
    let shown = cx.update(|_, cx| diff.read(cx).showing());
    assert!(shown.contains("\n-two\n TWO\n"), "{shown}");
    assert_eq!(blocks(&diff, cx), [(DiffSide::Original, 2)]);
}
