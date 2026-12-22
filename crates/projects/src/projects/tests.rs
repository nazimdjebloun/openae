use std::path::{Path, PathBuf};

use assert_fs::TempDir;
use assert_fs::prelude::*;
use serde_json::json;

use super::*;
use crate::state::{AppState, STATE_VERSION, SidebarPanel, WorkspaceState};

fn workspace(open: bool) -> WorkspaceState {
    WorkspaceState {
        sidebar_open: open,
        panel: SidebarPanel::SourceControl,
        expanded: vec!["src".into()],
        ..WorkspaceState::default()
    }
}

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
    let mut project = Project::new(id, PathBuf::from("/work/app"), 10);
    let stable = project.color_index();
    assert!(stable < COLOR_COUNT);
    assert_eq!(project.color_index(), stable);
    assert_eq!(
        Project::new(ProjectId("abc".into()), PathBuf::from("/elsewhere"), 1).color_index(),
        stable
    );
    project.color = Some(3);
    assert_eq!(project.color_index(), 3);
    project.color = Some(99);
    assert_eq!(project.color_index(), 99 % COLOR_COUNT);
}

#[test]
fn adding_the_same_folder_dedupes_and_selects_it() {
    let dir = TempDir::new().expect("temp dir");
    let mut registry = ProjectsFile::default();
    let (a, added) = registry.add(dir.path(), 100);
    assert!(added);
    assert_eq!(registry.projects.len(), 1);
    assert_eq!(registry.last_project.as_ref(), Some(&a));

    // A trailing-separator spelling of the same folder selects the project.
    let same = PathBuf::from(format!(
        "{}{}",
        dir.path().display(),
        std::path::MAIN_SEPARATOR
    ));
    let (again, added) = registry.add(&same, 200);
    assert!(!added);
    assert_eq!(again, a);
    assert_eq!(registry.projects.len(), 1);
    assert_eq!(registry.get(&a).expect("project").last_opened_at, 200);
}

#[test]
fn ordered_pins_first_and_last_or_recent_falls_back() {
    let mut registry = ProjectsFile::default();
    let (a, _) = registry.add(Path::new("/work/a"), 10);
    let (b, _) = registry.add(Path::new("/work/b"), 20);
    let (c, _) = registry.add(Path::new("/work/c"), 30);
    registry.get_mut(&b).expect("b").pinned = true;
    let order: Vec<ProjectId> = registry
        .ordered()
        .iter()
        .map(|project| project.id.clone())
        .collect();
    assert_eq!(order, [b.clone(), a.clone(), c.clone()]);
    assert_eq!(registry.last_or_recent().map(|p| &p.id), Some(&c));

    // Removing the last project falls back to the most recently opened.
    registry.remove(&c);
    assert_eq!(registry.last_or_recent().map(|p| &p.id), Some(&b));
    assert!(registry.get(&c).is_none());
}

#[test]
fn per_project_state_round_trips_and_corrupt_only_loses_that_project() {
    let dir = TempDir::new().expect("temp dir");
    let id = ProjectId("p1".into());
    let path = project_state_path(dir.path(), &id);
    let state = workspace(false);
    save_project_state(&path, &state).expect("save");
    let (loaded, problem) = load_project_state(&path);
    assert_eq!(problem, None);
    assert_eq!(loaded, Some(state));

    let bad = project_state_path(dir.path(), &ProjectId("p2".into()));
    std::fs::create_dir_all(bad.parent().expect("parent")).expect("dirs");
    std::fs::write(&bad, "{oops").expect("write");
    let (loaded, problem) = load_project_state(&bad);
    assert_eq!(loaded, None);
    assert!(matches!(problem, Some(LoadProblem::Corrupt(_))));
    assert!(!bad.exists());
    // The other project's state survived.
    assert_eq!(load_project_state(&path).0, Some(workspace(false)));
}

#[test]
fn registry_round_trips_and_corrupt_is_set_aside() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.child(PROJECTS_FILE);
    let mut registry = ProjectsFile::default();
    let (id, _) = registry.add(Path::new("/work/app"), 5);
    registry.get_mut(&id).expect("project").name = "App".into();
    registry.get_mut(&id).expect("project").icon =
        ProjectIcon::Custom(PathBuf::from("/icons/app.png"));
    save_projects(path.path(), &registry).expect("save");
    let (loaded, problem) = load_projects(path.path());
    assert_eq!(problem, None);
    assert_eq!(loaded, registry);

    path.write_str("nope").expect("write");
    let (empty, problem) = load_projects(path.path());
    assert_eq!(empty, ProjectsFile::default());
    assert!(matches!(problem, Some(LoadProblem::Corrupt(_))));
    assert!(dir.child("projects.json.bak").path().exists());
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
fn legacy_state_migrates_to_projects_and_per_project_files() {
    let dir = TempDir::new().expect("temp dir");
    let a = dir.path().join("alpha");
    let b = dir.path().join("beta");
    std::fs::create_dir_all(&a).expect("dir");
    std::fs::create_dir_all(&b).expect("dir");
    let old = AppState {
        last_root: Some(b.clone()),
        recent: vec![b.clone(), a.clone()],
        workspaces: [(a.clone(), workspace(false)), (b.clone(), workspace(true))]
            .into_iter()
            .collect(),
    };
    dir.child(STATE_FILE)
        .write_str(&serde_json::to_string_pretty(&old).expect("json"))
        .expect("write old state");

    let migrated = migrate_legacy_state(dir.path())
        .expect("migrate")
        .expect("migrated");
    assert_eq!(migrated.projects.len(), 2);
    let last = migrated.last_or_recent().expect("last project");
    assert_eq!(last.path, normalize_path(&b));
    assert_eq!(
        load_project_state(&project_state_path(dir.path(), &last.id)).0,
        Some(workspace(true))
    );
    let alpha = migrated.find_by_path(&a).expect("alpha project");
    assert_eq!(
        load_project_state(&project_state_path(dir.path(), &alpha.id)).0,
        Some(workspace(false))
    );
    assert!(!dir.child(STATE_FILE).path().exists());
    assert!(dir.child("state.json.migrated").path().exists());
    // Someone's projects registry wins over old state from now on.
    assert_eq!(
        migrate_legacy_state(dir.path()).expect("second migrate"),
        None
    );
}

#[test]
fn newer_registry_version_is_left_untouched() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.child(PROJECTS_FILE);
    let raw = json!({ "version": 99, "projects": [] }).to_string();
    path.write_str(&raw).expect("write");
    let (registry, problem) = load_projects(path.path());
    assert_eq!(registry, ProjectsFile::default());
    assert_eq!(problem, Some(LoadProblem::UnknownVersion(99)));
    assert_eq!(std::fs::read_to_string(path.path()).expect("kept"), raw);
}

#[test]
fn relink_keeps_identity_and_state_file_name() {
    let dir = TempDir::new().expect("temp dir");
    let mut registry = ProjectsFile::default();
    let (id, _) = registry.add(Path::new("/work/old"), 1);
    registry.get_mut(&id).expect("project").name = "Mine".into();
    let moved = Path::new("/work/new");
    registry.relink(&id, moved);
    let project = registry.get(&id).expect("project");
    assert_eq!(project.name, "Mine");
    assert_eq!(project.path, normalize_path(moved));
    assert_eq!(
        project_state_path(dir.path(), &id).file_name(),
        Some(std::ffi::OsStr::new(&format!("{}.json", id.as_str())))
    );
}

#[test]
fn newer_project_state_is_left_in_place() {
    let dir = TempDir::new().expect("temp dir");
    let path = project_state_path(dir.path(), &ProjectId("x".into()));
    let mut state = workspace(true);
    state.version = STATE_VERSION + 5;
    save_project_state(&path, &state).expect("save");
    let (loaded, problem) = load_project_state(&path);
    assert_eq!(loaded, None);
    assert!(matches!(problem, Some(LoadProblem::UnknownVersion(_))));
    assert!(path.is_file());
}
