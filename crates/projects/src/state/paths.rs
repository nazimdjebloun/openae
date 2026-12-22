//! Paths saved relative to their folder, and a saved dock layout pruned of
//! the tabs that can't come back.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// `path` relative to `root`, with `/` separators. `None` outside `root`.
pub fn relative_path(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    Some(
        relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// The absolute path for a [`relative_path`]. `None` if it would leave
/// `root` (an absolute path, or `..`), so a hand-edited file can't point
/// outside the folder.
pub fn resolve_relative(root: &Path, relative: &str) -> Option<PathBuf> {
    if relative.starts_with('/') {
        return None;
    }
    let mut path = root.to_path_buf();
    for part in relative.split('/').filter(|part| !part.is_empty()) {
        let mut components = Path::new(part).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(name)), None) => path.push(name),
            _ => return None,
        }
    }
    Some(path)
}

/// Removes leaf panels for which `keep(panel_name, info)` is false from a
/// dumped dock layout, in place. A tab group keeps its displayed tab if that
/// survives, or else shows the tab before it. Groups left empty are dropped
/// along with their slot size; the dock tidies single-child splits itself
/// when it loads the layout.
///
/// The layout is the dock's persisted schema: nodes with `panel_name`,
/// `children` and an `info` of `{"stack": ..}`, `{"tabs": ..}` or
/// `{"panel": ..}` (a leaf). Returns false when no panel is left.
pub fn prune_dock(dock: &mut Value, keep: &dyn Fn(&str, &Value) -> bool) -> bool {
    let center = match dock.get_mut("center") {
        Some(center) => center,
        None => dock,
    };
    prune_node(center, keep)
}

/// Prunes `node`; false if nothing is left of it.
pub(super) fn prune_node(node: &mut Value, keep: &dyn Fn(&str, &Value) -> bool) -> bool {
    let name = node["panel_name"].as_str().unwrap_or_default().to_string();
    let Some(info) = node.get("info").and_then(Value::as_object).cloned() else {
        return false;
    };
    if let Some(panel) = info.get("panel") {
        return keep(&name, panel);
    }
    let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) else {
        return false;
    };
    let kept: Vec<bool> = children
        .iter_mut()
        .map(|child| prune_node(child, keep))
        .collect();
    let mut ix = 0;
    children.retain(|_| {
        ix += 1;
        kept[ix - 1]
    });
    let left = children.len();

    if info.contains_key("tabs") {
        let active = node["info"]["tabs"]["active_index"].as_u64().unwrap_or(0) as usize;
        // Kept tabs up to and including the active one, less one: the
        // active tab's new index, or the one before it if it went.
        let before = kept.iter().take(active + 1).filter(|kept| **kept).count();
        let active = before.saturating_sub(1).min(left.saturating_sub(1));
        node["info"]["tabs"]["active_index"] = Value::from(active);
    } else if let Some(sizes) = node
        .get_mut("info")
        .and_then(|info| info.get_mut("stack"))
        .and_then(|stack| stack.get_mut("sizes"))
        .and_then(Value::as_array_mut)
        && sizes.len() == kept.len()
    {
        let mut ix = 0;
        sizes.retain(|_| {
            ix += 1;
            kept[ix - 1]
        });
    }
    left > 0
}
