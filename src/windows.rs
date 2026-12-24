//! Which project each workspace window shows. A project already open in
//! another window is brought to the front instead of opened twice.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::{AnyWindowHandle, App, Global, WeakEntity, WindowId};
use projects::ProjectId;

use crate::workspace::Workspace;

#[derive(Default)]
struct WindowProjects {
    by_window: HashMap<WindowId, Shown>,
}

/// What a window shows.
pub(crate) struct Shown {
    pub(crate) project: Option<ProjectId>,
    /// The project's own folder, whichever of its worktrees is on show.
    pub(crate) root: PathBuf,
    pub(crate) workspace: WeakEntity<Workspace>,
}

impl Global for WindowProjects {}

/// Records what `window` shows.
pub(crate) fn register(window: WindowId, shown: Shown, cx: &mut App) {
    let global = if cx.has_global::<WindowProjects>() {
        cx.global_mut::<WindowProjects>()
    } else {
        cx.set_global(WindowProjects::default());
        cx.global_mut::<WindowProjects>()
    };
    global.by_window.insert(window, shown);
}

/// Whether `window` has shown a project (or the project prompt) before.
pub(crate) fn is_known(window: WindowId, cx: &App) -> bool {
    cx.try_global::<WindowProjects>()
        .is_some_and(|shown| shown.by_window.contains_key(&window))
}

/// Forgets a closed window. Gives the project it showed, and that one's own
/// folder.
pub(crate) fn closed(window: WindowId, cx: &mut App) -> Option<(Option<ProjectId>, PathBuf)> {
    if !cx.has_global::<WindowProjects>() {
        return None;
    }
    let shown = cx.global_mut::<WindowProjects>().by_window.remove(&window);
    shown.map(|shown| (shown.project, shown.root))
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
        .find_map(|(id, shown)| {
            (Some(*id) != except && shown.project.as_ref() == Some(project)).then_some(*id)
        })?;
    cx.windows()
        .into_iter()
        .find(|handle| handle.window_id() == id)
}

/// The workspace in `window`.
pub(crate) fn workspace_in(window: AnyWindowHandle, cx: &App) -> Option<WeakEntity<Workspace>> {
    let shown = cx.try_global::<WindowProjects>()?;
    Some(shown.by_window.get(&window.window_id())?.workspace.clone())
}

/// Brings `window` to the front.
pub(crate) fn focus(window: AnyWindowHandle, cx: &mut App) {
    window
        .update(cx, |_, window, _| window.activate_window())
        .ok();
}
