//! The file tree follows `.gitignore` files, in a folder that is not a git
//! repo, nested ones included, and picks up edits to them.

use std::path::Path;

use assert_fs::TempDir;
use assert_fs::prelude::*;
use files_core::file_tree::{FileTreeModel, read_dir_sorted, read_ignore_file};

fn project() -> TempDir {
    let dir = TempDir::new().expect("temp dir");
    dir.child(".gitignore")
        .write_str("*.log\nbuild/\n")
        .expect("write .gitignore");
    dir.child("sub/.gitignore")
        .write_str("secret.txt\n")
        .expect("write nested .gitignore");
    for file in [
        "main.rs",
        "app.log",
        "build/out.bin",
        "sub/notes.txt",
        "sub/secret.txt",
        "sub/trace.log",
    ] {
        dir.child(file).write_str(file).expect("write file");
    }
    dir
}

/// Loads `dir` with its rules, the way the app does.
fn load(model: &mut FileTreeModel, dir: &Path) {
    assert!(model.start_load(dir));
    model.set_ignore(dir.to_path_buf(), read_ignore_file(dir));
    model.finish_load(dir.to_path_buf(), read_dir_sorted(dir));
}

#[test]
fn ignored_paths_are_not_listed() {
    let dir = project();
    let mut model = FileTreeModel::new(dir.path().to_path_buf());
    load(&mut model, dir.path());
    let sub = dir.path().join("sub");
    assert!(model.expand(sub.clone()));
    load(&mut model, &sub);
    insta::assert_snapshot!(model.outline(), @r"
    ▾ sub/
        .gitignore
        notes.txt
      .gitignore
      main.rs
    ");
}

#[test]
fn ignored_paths_are_not_reported_as_changes() {
    let dir = project();
    let mut model = FileTreeModel::new(dir.path().to_path_buf());
    load(&mut model, dir.path());
    let sub = dir.path().join("sub");
    model.expand(sub.clone());
    load(&mut model, &sub);
    let root = dir.path();
    let changes = model.disk_changes(vec![
        root.join("app.log"),
        root.join("build/out.bin"),
        root.join("sub/secret.txt"),
        root.join("sub/trace.log"),
        root.join("sub/notes.txt"),
        root.join("sub/.gitignore"),
    ]);
    assert_eq!(
        changes.visible,
        [root.join("sub/notes.txt"), root.join("sub/.gitignore")]
    );
    assert_eq!(changes.reload, [sub]);
    assert_eq!(changes.ignore_files, [root.join("sub/.gitignore")]);
}

#[test]
fn an_edited_gitignore_applies_after_a_reload() {
    let dir = project();
    let mut model = FileTreeModel::new(dir.path().to_path_buf());
    load(&mut model, dir.path());
    dir.child(".gitignore")
        .write_str("main.rs\n")
        .expect("rewrite .gitignore");
    let changes = model.disk_changes(vec![dir.path().join(".gitignore")]);
    assert_eq!(changes.ignore_files, [dir.path().join(".gitignore")]);
    for loaded in model.loaded_dirs() {
        load(&mut model, &loaded);
    }
    insta::assert_snapshot!(model.outline(), @r"
    ▸ build/
    ▸ sub/
      .gitignore
      app.log
    ");
    assert!(
        model
            .disk_changes(vec![dir.path().join("main.rs")])
            .visible
            .is_empty()
    );
}
