//! Characterization tests for the file tree model: they pin what the tree
//! shows and what disk changes mean for it, through the public API only, so
//! they hold across rewrites of the model's internals.

use std::path::{Path, PathBuf};

use assert_fs::TempDir;
use assert_fs::prelude::*;
use files_core::file_tree::{DiskChanges, Entry, FileTreeModel, read_dir_sorted, sort_entries};

/// A project with folders, files in mixed case, a dotfile, and the folders
/// the tree always hides.
fn project() -> TempDir {
    let dir = TempDir::new().expect("temp dir");
    for file in [
        "src/main.rs",
        "src/lib.rs",
        "src/nested/deep.txt",
        "Docs/readme.md",
        "a.txt",
        "B.txt",
        "c.txt",
        ".env",
        ".git/HEAD",
        "target/debug/app",
        "node_modules/pkg/index.js",
    ] {
        dir.child(file).write_str(file).expect("write file");
    }
    dir.child("zeta").create_dir_all().expect("create dir");
    dir
}

/// Loads `dir` the way the app does: start, read, finish.
fn load(model: &mut FileTreeModel, dir: &Path) {
    assert!(model.start_load(dir), "no load of {dir:?} running");
    model.finish_load(dir.to_path_buf(), read_dir_sorted(dir));
}

/// Expands `dir`, loading it if the model asks to.
fn expand(model: &mut FileTreeModel, dir: &Path) {
    if model.expand(dir.to_path_buf()) {
        load(model, dir);
    }
}

fn loaded(dir: &TempDir) -> FileTreeModel {
    let mut model = FileTreeModel::new(dir.path().to_path_buf());
    load(&mut model, dir.path());
    model
}

#[test]
fn the_root_lists_folders_first_and_hides_build_folders() {
    let dir = project();
    let mut model = FileTreeModel::new(dir.path().to_path_buf());
    assert_eq!(model.outline(), "");
    assert!(model.start_load(dir.path()));
    assert!(model.is_loading_root());
    // A second load of the same folder waits for the first.
    assert!(!model.start_load(dir.path()));
    model.finish_load(dir.path().to_path_buf(), read_dir_sorted(dir.path()));
    assert!(!model.is_loading_root());
    assert!(model.is_loaded(dir.path()));
    insta::assert_snapshot!(model.outline());
}

#[test]
fn expanding_loads_once_and_collapsing_keeps_children() {
    let dir = project();
    let mut model = loaded(&dir);
    let src = dir.child("src");
    assert!(model.expand(src.to_path_buf()), "first expand loads");
    load(&mut model, src.path());
    expand(&mut model, &src.path().join("nested"));
    insta::assert_snapshot!("expanded", model.outline());

    model.collapse(src.path());
    assert!(model.is_loaded(src.path()));
    insta::assert_snapshot!("collapsed", model.outline());

    // Opening it again shows it as it was, without another load.
    assert!(!model.expand(src.to_path_buf()));
    insta::assert_snapshot!("reopened", model.outline());
}

#[test]
fn collapse_all_closes_every_folder() {
    let dir = project();
    let mut model = loaded(&dir);
    expand(&mut model, dir.child("src").path());
    expand(&mut model, &dir.path().join("src/nested"));
    expand(&mut model, dir.child("Docs").path());
    model.collapse_all();
    insta::assert_snapshot!(model.outline());
    // Loaded children stay loaded.
    assert!(model.is_loaded(&dir.path().join("src/nested")));
}

#[test]
fn nodes_carry_entries_and_loaded_children() {
    let dir = project();
    let mut model = loaded(&dir);
    expand(&mut model, dir.child("src").path());
    model.collapse(dir.child("src").path());
    let nodes = model.nodes();
    let src = nodes
        .iter()
        .find(|node| node.entry.name == "src")
        .expect("src listed");
    assert!(src.entry.is_dir);
    assert!(!src.expanded);
    let names: Vec<&str> = src.children.iter().map(|n| n.entry.name.as_str()).collect();
    assert_eq!(names, ["nested", "lib.rs", "main.rs"]);
    assert_eq!(
        src.children[1].entry.path,
        dir.path().join("src").join("lib.rs")
    );
}

#[test]
fn entries_sort_folders_first_then_name_ignoring_case() {
    let entry = |name: &str, is_dir| Entry {
        path: PathBuf::from(name),
        name: name.to_string(),
        is_dir,
        ignored: false,
        modified: None,
    };
    let mut entries = vec![
        entry("b", false),
        entry("a", false),
        entry("Z", true),
        entry("A", false),
        entry("y", true),
        entry("_x", false),
    ];
    sort_entries(&mut entries);
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["y", "Z", "_x", "A", "a", "b"]);
}

#[test]
fn a_folder_that_cannot_be_read_is_dropped_and_collapsed() {
    let dir = project();
    let mut model = loaded(&dir);
    let src = dir.child("src");
    expand(&mut model, src.path());
    expand(&mut model, &src.path().join("nested"));
    std::fs::remove_dir_all(src.path()).expect("remove src");

    // Reading it again fails: it is no longer loaded nor open, though the
    // root still lists it until the root is read again.
    load(&mut model, src.path());
    assert!(!model.is_loaded(src.path()));
    insta::assert_snapshot!("dropped", model.outline());
    load(&mut model, dir.path());
    insta::assert_snapshot!("root_reloaded", model.outline());
}

#[test]
fn adding_a_file_keeps_open_folders_open() {
    let dir = project();
    let mut model = loaded(&dir);
    expand(&mut model, dir.child("src").path());
    expand(&mut model, &dir.path().join("src/nested"));
    dir.child("src/added.rs").write_str("").expect("write file");
    load(&mut model, dir.child("src").path());
    insta::assert_snapshot!(model.outline());
}

#[test]
fn disk_changes_skip_hidden_paths_and_reload_loaded_folders() {
    let dir = project();
    let mut model = loaded(&dir);
    expand(&mut model, dir.child("src").path());
    let root = dir.path();
    let changes = model.disk_changes(vec![
        root.join("src/new.rs"),
        root.join("target/debug/app"),
        root.join(".git/index"),
        root.join("node_modules/pkg/index.js"),
        root.join("Docs/readme.md"),
        root.join("src"),
    ]);
    assert_eq!(
        changes,
        DiskChanges {
            visible: vec![
                root.join("src/new.rs"),
                root.join("Docs/readme.md"),
                root.join("src"),
            ],
            // Docs isn't loaded, so nothing reloads for its file.
            reload: vec![root.to_path_buf(), root.join("src")],
            ..DiskChanges::default()
        }
    );
    assert_eq!(model.disk_changes(Vec::new()), DiskChanges::default());
}

#[test]
fn a_project_inside_a_hidden_name_still_shows() {
    let dir = TempDir::new().expect("temp dir");
    let root = dir.child("target/project");
    root.child("main.rs").write_str("").expect("write file");
    let mut model = FileTreeModel::new(root.to_path_buf());
    load(&mut model, root.path());
    assert_eq!(model.outline(), "  main.rs\n");
    let changes = model.disk_changes(vec![root.path().join("main.rs")]);
    assert_eq!(changes.visible, [root.path().join("main.rs")]);
    assert_eq!(changes.reload, [root.to_path_buf()]);
}

#[test]
fn saved_folders_reopen_as_their_parents_load() {
    let dir = project();
    let root = dir.path();
    let mut model = FileTreeModel::new(root.to_path_buf());
    model.expand_when_loaded([root.join("src/nested"), root.join("src"), root.join("gone")]);

    // Load the way the app does: each folder that opens is loaded in turn.
    let mut queue = vec![root.to_path_buf()];
    while let Some(next) = queue.pop() {
        load(&mut model, &next);
        queue.extend(model.take_pending_children(&next));
    }
    assert_eq!(
        model.expanded_dirs(),
        [root.join("src"), root.join("src/nested")]
    );
    // A folder that wasn't there stopped waiting: creating it later doesn't
    // open it.
    dir.child("gone").create_dir_all().expect("create dir");
    load(&mut model, root);
    assert!(model.take_pending_children(root).is_empty());
}

#[test]
fn only_folders_that_can_be_seen_count_as_expanded() {
    let dir = project();
    let root = dir.path();
    let mut model = loaded(&dir);
    expand(&mut model, &root.join("src"));
    expand(&mut model, &root.join("src/nested"));
    expand(&mut model, &root.join("Docs"));
    assert_eq!(
        model.expanded_dirs(),
        [root.join("Docs"), root.join("src"), root.join("src/nested")]
    );
    model.collapse(&root.join("src"));
    assert_eq!(model.expanded_dirs(), [root.join("Docs")]);
}
