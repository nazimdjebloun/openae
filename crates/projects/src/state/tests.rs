use std::path::Path;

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
fn what_a_view_lacks_gets_its_default() {
    let view: ProjectView =
        serde_json::from_value(json!({ "sidebar_open": false })).expect("reads");
    assert!(!view.sidebar_open);
    assert!(view.inline_blame);
}
