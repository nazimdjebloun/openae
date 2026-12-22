use std::path::Path;

use assert_fs::TempDir;
use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use super::BranchPicker;
use crate::git::repo_store::RepoStore;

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

/// A repo on `main` with branches `feature/a` (merged) and `other`, where
/// f.txt differs, and an open picker over it.
fn picker(cx: &mut TestAppContext) -> (Entity<BranchPicker>, &mut VisualTestContext, TempDir) {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.path();
    git(root, &["init", "-q"]);
    // The app's own git calls read the repo config, not the `-c` above.
    for (key, value) in [
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
        ("user.name", "openAE"),
        ("user.email", "openae@example.com"),
    ] {
        git(root, &["config", key, value]);
    }
    std::fs::write(root.join("f.txt"), "main\n").expect("write");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "first"]);
    git(root, &["branch", "feature/a"]);
    git(root, &["switch", "-qc", "other"]);
    std::fs::write(root.join("f.txt"), "other\n").expect("write");
    git(root, &["commit", "-qam", "other"]);
    git(root, &["switch", "-q", "main"]);

    cx.update(gpui_kit::init);
    let root = root.to_path_buf();
    let (picker, cx) = cx.add_window_view(|window, cx| {
        let repo = cx.new(|cx| RepoStore::new(root, cx));
        BranchPicker::new(repo, window, cx)
    });
    cx.run_until_parked();
    open(&picker, cx);
    (picker, cx, dir)
}

fn open(picker: &Entity<BranchPicker>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| picker.update(cx, |p, cx| p.set_open(true, window, cx)));
    cx.run_until_parked();
}

fn rows(picker: &Entity<BranchPicker>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|_, cx| picker.read(cx).rows(cx))
}

fn type_query(picker: &Entity<BranchPicker>, cx: &mut VisualTestContext, text: &str) {
    cx.update(|window, cx| picker.update(cx, |p, cx| p.type_query(text, window, cx)));
    cx.run_until_parked();
}

fn pick(picker: &Entity<BranchPicker>, cx: &mut VisualTestContext, label: &str) {
    cx.update(|window, cx| picker.update(cx, |p, cx| p.pick(label, window, cx)));
    cx.run_until_parked();
}

fn head(dir: &Path) -> String {
    git(dir, &["branch", "--show-current"])
}

fn branches(dir: &Path) -> String {
    git(dir, &["branch", "--format=%(refname:short)"])
}

#[gpui_kit::test]
fn branches_list_current_first_and_filter(cx: &mut TestAppContext) {
    let (picker, cx, _dir) = picker(cx);
    assert_eq!(rows(&picker, cx), ["main (current)", "feature/a", "other"]);
    type_query(&picker, cx, "FEA");
    assert_eq!(rows(&picker, cx), ["Create branch FEA", "feature/a"]);
    type_query(&picker, cx, "other");
    assert_eq!(
        rows(&picker, cx),
        ["other"],
        "an existing name offers no create"
    );
}

#[gpui_kit::test]
fn a_new_name_creates_a_branch_and_switches_to_it(cx: &mut TestAppContext) {
    let (picker, cx, dir) = picker(cx);
    type_query(&picker, cx, "bad name");
    assert_eq!(
        rows(&picker, cx),
        ["bad name: A branch name can't have spaces"]
    );
    pick(&picker, cx, "bad name: A branch name can't have spaces");
    assert_eq!(head(dir.path()), "main", "a bad name does nothing");

    type_query(&picker, cx, "fix/login");
    pick(&picker, cx, "Create branch fix/login");
    assert_eq!(head(dir.path()), "fix/login");
    assert!(
        !cx.update(|_, cx| picker.read(cx).is_open()),
        "the picker closes"
    );
}

#[gpui_kit::test]
fn a_switch_that_would_overwrite_changes_offers_to_stash(cx: &mut TestAppContext) {
    let (picker, cx, dir) = picker(cx);
    pick(&picker, cx, "feature/a");
    assert_eq!(head(dir.path()), "feature/a", "nothing in the way");

    open(&picker, cx);
    std::fs::write(dir.path().join("f.txt"), "edited\n").expect("write");
    pick(&picker, cx, "other");
    assert_eq!(head(dir.path()), "feature/a");
    let asked = cx
        .update(|_, cx| picker.read(cx).asked().cloned())
        .expect("asks");
    assert_eq!(
        asked.title.as_ref(),
        "Stash your changes and switch to other?"
    );
    assert_eq!(asked.ok.as_ref(), "Stash and switch");
    assert!(!asked.danger, "stashing loses nothing");
    assert!(asked.body.contains("Stashes"), "{}", asked.body);

    cx.update(|_, cx| picker.update(cx, |p, cx| p.accept(cx)));
    cx.run_until_parked();
    assert_eq!(head(dir.path()), "other");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("f.txt")).expect("read"),
        "other\n"
    );
    assert!(git(dir.path(), &["stash", "list"]).contains("openAE: before switching to other"));
}

#[gpui_kit::test]
fn a_branch_renames_through_the_filter(cx: &mut TestAppContext) {
    let (picker, cx, dir) = picker(cx);
    cx.update(|window, cx| picker.update(cx, |p, cx| p.rename("other", window, cx)));
    cx.run_until_parked();
    assert_eq!(rows(&picker, cx), ["other: Type the new name"]);
    type_query(&picker, cx, "main");
    assert_eq!(rows(&picker, cx), ["main: A branch has that name"]);
    type_query(&picker, cx, "renamed");
    pick(&picker, cx, "Rename other to renamed");
    assert_eq!(branches(dir.path()), "feature/a\nmain\nrenamed");
}

#[gpui_kit::test]
fn an_unmerged_branch_deletes_only_after_asking(cx: &mut TestAppContext) {
    let (picker, cx, dir) = picker(cx);
    // Every delete asks first now, merged or not.
    cx.update(|window, cx| picker.update(cx, |p, cx| p.delete_branch("feature/a", window, cx)));
    cx.run_until_parked();
    assert_eq!(
        branches(dir.path()),
        "feature/a\nmain\nother",
        "merged: asks first"
    );
    let asked = cx
        .update(|_, cx| picker.read(cx).asked().cloned())
        .expect("asks before deleting a merged branch");
    assert_eq!(asked.title.as_ref(), "Delete feature/a?");
    cx.update(|_, cx| picker.update(cx, |p, cx| p.accept(cx)));
    cx.run_until_parked();
    assert_eq!(
        branches(dir.path()),
        "main\nother",
        "merged: deleted after asking"
    );

    cx.update(|window, cx| picker.update(cx, |p, cx| p.delete_branch("other", window, cx)));
    cx.run_until_parked();
    assert_eq!(branches(dir.path()), "main\nother");
    // The first ask is the generic confirm; git then refuses and the
    // force-delete asks again, in danger colors.
    let asked = cx
        .update(|_, cx| picker.read(cx).asked().cloned())
        .expect("asks first");
    assert_eq!(asked.title.as_ref(), "Delete other?");
    assert!(!asked.danger);
    cx.update(|_, cx| picker.update(cx, |p, cx| p.accept(cx)));
    cx.run_until_parked();
    assert_eq!(
        branches(dir.path()),
        "main\nother",
        "unmerged: refused, asks again"
    );
    let asked = cx
        .update(|_, cx| picker.read(cx).asked().cloned())
        .expect("asks");
    assert_eq!(asked.title.as_ref(), "Delete other anyway?");
    assert_eq!(asked.ok.as_ref(), "Delete");
    assert!(asked.danger);
    assert!(asked.body.contains("loses them"), "{}", asked.body);
    cx.update(|_, cx| picker.update(cx, |p, cx| p.accept(cx)));
    cx.run_until_parked();
    assert_eq!(branches(dir.path()), "main");
}

#[gpui_kit::test]
fn headings_are_never_the_choice(cx: &mut TestAppContext) {
    let (picker, cx, dir) = picker(cx);
    type_query(&picker, cx, "other");
    // The list puts its selection on the first row, the heading; Enter
    // still picks the branch under it.
    cx.update(|window, cx| {
        picker.update(cx, |p, cx| {
            p.list.update(cx, |list, cx| {
                list.set_selected_index(Some(gpui_kit::component::IndexPath::new(0)), window, cx);
                gpui_kit::component::list::ListDelegate::confirm(
                    list.delegate_mut(),
                    false,
                    window,
                    cx,
                );
            });
        })
    });
    cx.run_until_parked();
    assert_eq!(head(dir.path()), "other");
}
