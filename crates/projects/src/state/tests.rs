use assert_fs::TempDir;
use assert_fs::prelude::*;
use serde_json::json;

use super::paths::prune_node;
use super::*;

fn leaf(name: &str, path: &str) -> Value {
    json!({ "panel_name": name, "children": [], "info": { "panel": { "path": path } } })
}

fn tabs(active: usize, children: Vec<Value>) -> Value {
    json!({ "panel_name": "TabPanel", "children": children, "info": { "tabs": { "active_index": active } } })
}

fn split(axis: usize, sizes: Vec<f32>, children: Vec<Value>) -> Value {
    json!({ "panel_name": "StackPanel", "children": children, "info": { "stack": { "sizes": sizes, "axis": axis } } })
}

/// Two panes side by side: a file and a session on the left (the session
/// showing), a diff on the right.
fn sample_dock() -> Value {
    json!({
        "version": 1,
        "center": split(0, vec![600.0, 400.0], vec![
            tabs(1, vec![leaf("file", "src/main.rs"), json!({ "panel_name": "session", "children": [], "info": { "panel": null } })]),
            tabs(0, vec![leaf("diff", "src/lib.rs")]),
        ]),
    })
}

fn sample() -> AppState {
    let root = PathBuf::from("/work/app");
    AppState {
        last_root: Some(root.clone()),
        recent: vec![root.clone()],
        workspaces: BTreeMap::from([(
            root,
            WorkspaceState {
                version: STATE_VERSION,
                dock: Some(sample_dock()),
                sidebar_open: false,
                panel: SidebarPanel::Sessions,
                expanded: vec!["src".into(), "src/ui".into()],
                window_bounds: Some(WindowBoundsState {
                    x: 40.0,
                    y: 60.0,
                    width: 1280.0,
                    height: 820.0,
                    maximized: false,
                }),
                diff: DiffViewState {
                    side_by_side: true,
                    wrap: false,
                },
                inline_blame: false,
            },
        )]),
    }
}

#[test]
fn state_round_trips_through_json() {
    let state = sample();
    let text = serde_json::to_string(&state).expect("serializes");
    let back: AppState = serde_json::from_str(&text).expect("parses");
    assert_eq!(back, state);
}

#[test]
fn the_file_format_is_deliberate() {
    let mut state = sample();
    for workspace in state.workspaces.values_mut() {
        workspace.dock = workspace.dock.take().map(sort_keys);
    }
    insta::assert_snapshot!(serde_json::to_string_pretty(&state).expect("serializes"));
}

/// `value` with every object's keys in order. serde_json keeps insertion order
/// when another crate in the build turns on `preserve_order`, so the snapshot
/// sorts the dock's keys itself to read the same either way.
fn sort_keys(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(k, v)| (k, sort_keys(v)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sort_keys).collect()),
        other => other,
    }
}

#[test]
fn save_then_load_gives_the_same_state() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("nested/state.json");
    save(&path, &sample()).expect("saves");
    assert_eq!(load(&path), (sample(), None));
    assert!(
        !dir.child("nested/state.json.tmp").exists(),
        "the temp file is renamed away"
    );
}

#[test]
fn a_missing_file_gives_defaults() {
    let dir = TempDir::new().expect("temp dir");
    assert_eq!(
        load(&dir.path().join("state.json")),
        (AppState::default(), None)
    );
}

#[test]
fn a_corrupt_file_gives_defaults_and_a_backup() {
    let dir = TempDir::new().expect("temp dir");
    let file = dir.child("state.json");
    file.write_str("{ not json").expect("write file");
    let (state, problem) = load(file.path());
    assert_eq!(state, AppState::default());
    assert!(matches!(problem, Some(LoadProblem::Corrupt(_))));
    assert!(!file.exists());
    dir.child("state.json.bak").assert("{ not json");
}

#[test]
fn an_unknown_version_is_set_aside_and_dropped() {
    let dir = TempDir::new().expect("temp dir");
    let mut state = sample();
    let future = WorkspaceState {
        version: STATE_VERSION + 1,
        ..WorkspaceState::default()
    };
    state
        .workspaces
        .insert(PathBuf::from("/work/other"), future);
    let path = dir.path().join("state.json");
    save(&path, &state).expect("saves");

    let (loaded, problem) = load(&path);
    assert_eq!(
        problem,
        Some(LoadProblem::UnknownVersion(STATE_VERSION + 1))
    );
    assert_eq!(loaded, sample(), "the known folder survives");
    assert!(dir.child("state.json.bak").exists());
}

#[test]
fn saving_one_folder_keeps_the_others() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("state.json");
    save(&path, &sample()).expect("saves");
    let other = WorkspaceState {
        sidebar_open: true,
        expanded: vec!["docs".into()],
        ..WorkspaceState::default()
    };
    save_workspace(&path, Path::new("/work/other"), other.clone()).expect("saves");

    let (state, _) = load(&path);
    assert_eq!(state.last_root.as_deref(), Some(Path::new("/work/other")));
    assert_eq!(state.workspaces[Path::new("/work/other")], other);
    assert_eq!(
        state.workspaces[Path::new("/work/app")],
        sample().workspaces[Path::new("/work/app")]
    );
}

#[test]
fn the_latest_folder_heads_the_recent_list() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("state.json");
    save(&path, &sample()).expect("saves");
    for root in ["/work/a", "/work/b", "/work/a"] {
        save_workspace(&path, Path::new(root), WorkspaceState::default()).expect("saves");
    }
    let (state, _) = load(&path);
    let recent = |paths: &[&str]| paths.iter().map(PathBuf::from).collect::<Vec<_>>();
    assert_eq!(state.recent, recent(&["/work/a", "/work/b", "/work/app"]));

    // A file from before the list keeps its folders on offer, after it.
    let old = AppState {
        recent: recent(&["/work/b"]),
        ..state
    };
    assert_eq!(
        old.recent_roots(),
        recent(&["/work/b", "/work/a", "/work/app"])
    );
}

#[test]
fn the_recent_list_is_capped() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("state.json");
    for n in 0..RECENT_LIMIT + 3 {
        let root = format!("/work/{n}");
        save_workspace(&path, Path::new(&root), WorkspaceState::default()).expect("saves");
    }
    let (state, _) = load(&path);
    assert_eq!(state.recent.len(), RECENT_LIMIT);
    assert_eq!(
        state.recent[0],
        PathBuf::from(format!("/work/{}", RECENT_LIMIT + 2))
    );
}

#[test]
fn pruning_drops_sessions_and_keeps_the_rest_in_place() {
    let mut dock = sample_dock();
    assert!(prune_dock(&mut dock, &|name, _| name != "session"));
    assert_eq!(
        dock["center"],
        split(
            0,
            vec![600.0, 400.0],
            vec![
                // The session was showing: the tab before it shows instead.
                tabs(0, vec![leaf("file", "src/main.rs")]),
                tabs(0, vec![leaf("diff", "src/lib.rs")]),
            ]
        )
    );
}

#[test]
fn pruning_keeps_the_active_tab_when_it_survives() {
    let mut node = tabs(
        2,
        vec![leaf("file", "a"), leaf("file", "gone"), leaf("file", "c")],
    );
    assert!(prune_node(&mut node, &|_, info| info["path"] != "gone"));
    assert_eq!(node, tabs(1, vec![leaf("file", "a"), leaf("file", "c")]));
}

#[test]
fn an_emptied_pane_leaves_with_its_size() {
    let mut dock = sample_dock();
    assert!(prune_dock(&mut dock, &|name, _| name == "file"));
    assert_eq!(
        dock["center"],
        split(
            0,
            vec![600.0],
            vec![tabs(0, vec![leaf("file", "src/main.rs")])]
        )
    );
}

#[test]
fn pruning_everything_reports_an_empty_layout() {
    let mut dock = sample_dock();
    assert!(!prune_dock(&mut dock, &|_, _| false));
}

#[test]
fn relative_paths_stay_inside_the_root() {
    let root = Path::new("/work/app");
    let path = root.join("src").join("main.rs");
    assert_eq!(relative_path(root, &path).as_deref(), Some("src/main.rs"));
    assert_eq!(resolve_relative(root, "src/main.rs"), Some(path));
    assert_eq!(relative_path(root, Path::new("/elsewhere/x")), None);
    assert_eq!(resolve_relative(root, "../secret"), None);
    assert_eq!(resolve_relative(root, "/etc/passwd"), None);
}

#[test]
fn a_state_from_before_inline_blame_has_it_on() {
    let json = serde_json::json!({
        "version": STATE_VERSION,
        "sidebar_open": true,
        "panel": "files",
    });
    let state: WorkspaceState = serde_json::from_value(json).expect("reads");
    assert!(state.inline_blame);
}

#[test]
fn changes_written_over_the_file_keep_other_folders_and_match_memory() {
    let dir = TempDir::new().unwrap();
    let path = dir.child(STATE_FILE).to_path_buf();
    // Another window saved a folder this one never loaded.
    let other = PathBuf::from("/work/other");
    save_workspace(&path, &other, WorkspaceState::default()).unwrap();

    let (a, b) = (PathBuf::from("/work/a"), PathBuf::from("/work/b"));
    let workspace = WorkspaceState {
        sidebar_open: false,
        ..WorkspaceState::default()
    };
    let changes = [
        StateChange::Opened(a.clone()),
        StateChange::Saved {
            root: a.clone(),
            workspace: workspace.clone(),
        },
        StateChange::Opened(b.clone()),
    ];
    write_changes(&path, &changes).unwrap();
    let (on_disk, problem) = load(&path);
    assert_eq!(problem, None);
    assert_eq!(on_disk.last_root.as_ref(), Some(&b));
    assert_eq!(on_disk.recent, [b.clone(), a.clone(), other.clone()]);
    assert_eq!(on_disk.workspaces.get(&a), Some(&workspace));
    assert!(on_disk.workspaces.contains_key(&other));

    // The same changes made in memory give the same state.
    let (mut memory, _) = load(&path);
    memory.workspaces.remove(&a);
    memory.recent.retain(|root| *root == other);
    memory.last_root = None;
    for change in &changes {
        memory.apply(change);
    }
    assert_eq!(memory, on_disk);
}
