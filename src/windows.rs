//! Which project each workspace window shows. A project already open in
//! another window is brought to the front instead of opened twice.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::{AnyWindowHandle, App, Global, WindowId};
use projects::ProjectId;

#[derive(Default)]
struct WindowProjects {
    /// The project, and the folder it is in.
    by_window: HashMap<WindowId, (Option<ProjectId>, PathBuf)>,
}

impl Global for WindowProjects {}

/// Records that `window` shows `project` (or the project prompt).
pub(crate) fn register(window: WindowId, project: Option<ProjectId>, root: PathBuf, cx: &mut App) {
    let global = if cx.has_global::<WindowProjects>() {
        cx.global_mut::<WindowProjects>()
    } else {
        cx.set_global(WindowProjects::default());
        cx.global_mut::<WindowProjects>()
    };
    global.by_window.insert(window, (project, root));
}

/// Whether `window` has shown a project (or the project prompt) before.
pub(crate) fn is_known(window: WindowId, cx: &App) -> bool {
    cx.try_global::<WindowProjects>()
        .is_some_and(|shown| shown.by_window.contains_key(&window))
}

/// Forgets a closed window. Gives the folder it showed.
pub(crate) fn closed(window: WindowId, cx: &mut App) -> Option<PathBuf> {
    if !cx.has_global::<WindowProjects>() {
        return None;
    }
    let shown = cx.global_mut::<WindowProjects>().by_window.remove(&window);
    shown.map(|(_, root)| root)
}

/// Whether no window shows a project, as when openAE starts.
pub(crate) fn none(cx: &App) -> bool {
    cx.try_global::<WindowProjects>()
        .is_none_or(|shown| shown.by_window.is_empty())
}

/// Whether at most one window shows a project. Settings and usage don't.
pub(crate) fn only_one(cx: &App) -> bool {
    cx.try_global::<WindowProjects>()
        .is_none_or(|shown| shown.by_window.len() <= 1)
}

/// An open window showing `project`, other than `except`, if there is one.
pub(crate) fn window_showing(
    project: &ProjectId,
    except: Option<WindowId>,
    cx: &App,
) -> Option<AnyWindowHandle> {
    if !cx.has_global::<WindowProjects>() {
        return None;
    }
    let id = cx
        .global::<WindowProjects>()
        .by_window
        .iter()
        .find_map(|(id, (shown, _))| {
            (Some(*id) != except && shown.as_ref() == Some(project)).then_some(*id)
        })?;
    cx.windows()
        .into_iter()
        .find(|handle| handle.window_id() == id)
}

/// Brings `window` to the front.
pub(crate) fn focus(window: AnyWindowHandle, cx: &mut App) {
    window
        .update(cx, |_, window, _| window.activate_window())
        .ok();
}
