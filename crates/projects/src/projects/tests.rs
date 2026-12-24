use std::path::{Path, PathBuf};

use assert_fs::TempDir;
use assert_fs::prelude::*;

use super::*;

#[test]
fn monogram_takes_one_or_two_initials() {
    assert_eq!(monogram("app"), "AP");
    assert_eq!(monogram("APP"), "AP");
    assert_eq!(monogram("my-cool_project"), "MC");
    assert_eq!(monogram("solo"), "SO");
    assert_eq!(monogram("x"), "X");
    assert_eq!(monogram("  "), "?");
    assert_eq!(monogram("élan vital"), "ÉV");
}

#[test]
fn color_is_stable_and_override_wins() {
    let id = ProjectId("abc".into());
    let mut project = Project::new(id, 1, PathBuf::from("/work/app"), 10);
    let stable = project.color_index();
    assert!(stable < COLOR_COUNT);
    assert_eq!(project.color_index(), stable);
    assert_eq!(
        Project::new(ProjectId("abc".into()), 2, PathBuf::from("/elsewhere"), 1).color_index(),
        stable
    );
    project.color = Some(3);
    assert_eq!(project.color_index(), 3);
    project.color = Some(99);
    assert_eq!(project.color_index(), 99 % COLOR_COUNT);
}

#[test]
fn a_folder_is_one_project_however_it_is_written_and_after_it_was_removed() {
    let dir = TempDir::new().expect("temp dir");
    let mut registry = Registry::default();
    let id = registry.add(dir.path(), 100, || 7);
    registry.get_mut(&id).expect("project").name = "Mine".into();

    let same = PathBuf::from(format!(
        "{}{}",
        dir.path().display(),
        std::path::MAIN_SEPARATOR
    ));
    assert_eq!(registry.add(&same, 200, || 8), id);
    assert_eq!(registry.projects.len(), 1);
    assert_eq!(registry.get(&id).expect("project").opened_at, 200);

    assert!(registry.remove(&id, 300));
    assert!(registry.get(&id).is_none());
    assert!(registry.removed_by_path(&same).is_some());
    assert_eq!(registry.add(&same, 400, || 9), id);
    let back = registry.get(&id).expect("project");
    assert_eq!((back.name.as_str(), back.main_checkout), ("Mine", 7));
    assert_eq!(back.removed_at, None);
    assert!(registry.removed.is_empty());
}

#[test]
fn ordered_pins_first_and_the_last_opened_is_found() {
    let mut registry = Registry::default();
    let a = registry.add(Path::new("/work/a"), 10, || 1);
    let b = registry.add(Path::new("/work/b"), 20, || 2);
    // In the same moment, yet after.
    let c = registry.add(Path::new("/work/c"), 20, || 3);
    registry.get_mut(&b).expect("b").pinned = true;
    let order: Vec<ProjectId> = registry
        .ordered()
        .iter()
        .map(|project| project.id.clone())
        .collect();
    assert_eq!(order, [b.clone(), a, c.clone()]);
    assert_eq!(registry.last_opened().map(|p| &p.id), Some(&c));
    registry.remove(&c, 30);
    assert_eq!(registry.last_opened().map(|p| &p.id), Some(&b));
}

#[test]
fn favicon_search_prefers_openae_icon_then_usual_places() {
    let dir = TempDir::new().expect("temp dir");
    assert_eq!(find_favicon(dir.path()), None);
    dir.child("public/favicon.png")
        .write_str("png")
        .expect("write");
    assert_eq!(
        find_favicon(dir.path()),
        Some(dir.path().join("public").join("favicon.png"))
    );
    dir.child("favicon.ico").write_str("ico").expect("write");
    assert_eq!(
        find_favicon(dir.path()),
        Some(dir.path().join("favicon.ico"))
    );
    dir.child(".openae/icon.svg")
        .write_str("svg")
        .expect("write");
    assert_eq!(
        find_favicon(dir.path()),
        Some(dir.path().join(".openae").join("icon.svg"))
    );
    // Too-large files are ignored.
    let huge = TempDir::new().expect("temp dir");
    let big = "x".repeat(MAX_ICON_BYTES as usize + 1);
    huge.child("favicon.png").write_str(&big).expect("write");
    assert_eq!(find_favicon(huge.path()), None);
}

#[test]
fn relink_keeps_who_the_project_is() {
    let mut registry = Registry::default();
    let id = registry.add(Path::new("/work/old"), 1, || 1);
    registry.get_mut(&id).expect("project").name = "Mine".into();
    let moved = Path::new("/work/new");
    registry.relink(&id, moved);
    let project = registry.get(&id).expect("project");
    assert_eq!(project.name, "Mine");
    assert_eq!(project.path, normalize_path(moved));
}
