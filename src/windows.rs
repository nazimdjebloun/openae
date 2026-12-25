//! What each workspace window shows. A folder is on show in one window at
//! most: every way of opening one brings that window to the front instead,
//! since two on one folder would save over each other's tabs. The folders of
//! one project can be in windows of their own, which share its chats.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::{AnyWindowHandle, App, Global, WeakEntity, WindowId};
use projects::ProjectId;

use crate::workspace::Workspace;

#[derive(Default)]
struct WindowProjects {
    by_window: HashMap<WindowId, Known>,
    /// Counts up each time the user turns to a window.
    turns: u64,
}

/// What a window shows.
pub(crate) struct Shown {
    pub(crate) project: Option<ProjectId>,
    /// The project's folder or the worktree of it, unless that is missing.
    pub(crate) checkout: Option<i64>,
    /// The project's own folder, whichever of its worktrees is on show.
    pub(crate) root: PathBuf,
    pub(crate) workspace: WeakEntity<Workspace>,
}

struct Known {
    shown: Shown,
    /// When the user last turned to it, counted in turns.
    turn: u64,
}

/// What windows there are, by when the user last turned to them.
fn known(cx: &App) -> Vec<(WindowId, &Shown)> {
    let Some(windows) = cx.try_global::<WindowProjects>() else {
        return Vec::new();
    };
    let mut known: Vec<_> = windows
        .by_window
        .iter()
        .map(|(id, shown)| (*id, shown))
        .collect();
    known.sort_by_key(|(_, known)| std::cmp::Reverse(known.turn));
    known
        .into_iter()
        .map(|(id, known)| (id, &known.shown))
        .collect()
}

fn handle(window: WindowId, cx: &App) -> Option<AnyWindowHandle> {
    cx.windows()
        .into_iter()
        .find(|handle| handle.window_id() == window)
}

impl Global for WindowProjects {}

/// Records what `window` shows.
pub(crate) fn register(window: WindowId, shown: Shown, cx: &mut App) {
    let windows = cx.default_global::<WindowProjects>();
    windows.turns += 1;
    let next = windows.turns;
    // One that only shows something else stands where it stood.
    let turn = windows
        .by_window
        .get(&window)
        .map_or(next, |known| known.turn);
    windows.by_window.insert(window, Known { shown, turn });
}

/// The user turned to `window`.
pub(crate) fn turned_to(window: WindowId, cx: &mut App) {
    let windows = cx.default_global::<WindowProjects>();
    windows.turns += 1;
    let turn = windows.turns;
    if let Some(known) = windows.by_window.get_mut(&window) {
        known.turn = turn;
    }
}

/// Whether `window` has shown a project (or the project prompt) before.
pub(crate) fn is_known(window: WindowId, cx: &App) -> bool {
    cx.try_global::<WindowProjects>()
        .is_some_and(|shown| shown.by_window.contains_key(&window))
}

/// Forgets a closed window. Gives the project it showed, and that one's own
/// folder, unless another window shows that project too.
pub(crate) fn closed(window: WindowId, cx: &mut App) -> Option<(Option<ProjectId>, PathBuf)> {
    if !cx.has_global::<WindowProjects>() {
        return None;
    }
    let windows = &mut cx.global_mut::<WindowProjects>().by_window;
    let Shown { project, root, .. } = windows.remove(&window)?.shown;
    let goes_on = project.is_some() && windows.values().any(|known| known.shown.project == project);
    (!goes_on).then_some((project, root))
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

/// The window showing `project`, other than `except`, that the user turned to
/// last, if there is one.
pub(crate) fn window_showing(
    project: &ProjectId,
    except: Option<WindowId>,
    cx: &App,
) -> Option<AnyWindowHandle> {
    let (window, _) = known(cx)
        .into_iter()
        .find(|(id, shown)| Some(*id) != except && shown.project.as_ref() == Some(project))?;
    handle(window, cx)
}

/// The window showing the folder `checkout` of a project, other than
/// `except`, if there is one.
pub(crate) fn window_on(
    checkout: i64,
    except: Option<WindowId>,
    cx: &App,
) -> Option<AnyWindowHandle> {
    let (window, _) = known(cx)
        .into_iter()
        .find(|(id, shown)| Some(*id) != except && shown.checkout == Some(checkout))?;
    handle(window, cx)
}

/// The window that acts on what happens in a chat of `project`: the one that
/// shows the chat's folder `checkout`, or else the one the user turned to
/// last.
pub(crate) fn window_for(project: &ProjectId, checkout: Option<i64>, cx: &App) -> Option<WindowId> {
    let windows: Vec<_> = known(cx)
        .into_iter()
        .filter(|(_, shown)| shown.project.as_ref() == Some(project))
        .collect();
    windows
        .iter()
        .find(|(_, shown)| checkout.is_some() && shown.checkout == checkout)
        .or(windows.first())
        .map(|(id, _)| *id)
}

/// The window with a project that the user turned to last.
pub(crate) fn last(cx: &App) -> Option<AnyWindowHandle> {
    let (window, _) = *known(cx).first()?;
    handle(window, cx)
}

/// The windows showing `project`.
pub(crate) fn all_on(project: &ProjectId, cx: &App) -> Vec<AnyWindowHandle> {
    known(cx)
        .into_iter()
        .filter(|(_, shown)| shown.project.as_ref() == Some(project))
        .filter_map(|(id, _)| handle(id, cx))
        .collect()
}

/// The workspaces of the windows showing `project`, other than `except`.
pub(crate) fn others_on(
    project: &ProjectId,
    except: WindowId,
    cx: &App,
) -> Vec<WeakEntity<Workspace>> {
    known(cx)
        .into_iter()
        .filter(|(id, shown)| *id != except && shown.project.as_ref() == Some(project))
        .map(|(_, shown)| shown.workspace.clone())
        .collect()
}

/// The workspaces of all windows.
pub(crate) fn workspaces(cx: &App) -> Vec<WeakEntity<Workspace>> {
    known(cx)
        .into_iter()
        .map(|(_, shown)| shown.workspace.clone())
        .collect()
}

/// The workspace in `window`.
pub(crate) fn workspace_in(window: AnyWindowHandle, cx: &App) -> Option<WeakEntity<Workspace>> {
    let windows = cx.try_global::<WindowProjects>()?;
    let known = windows.by_window.get(&window.window_id())?;
    Some(known.shown.workspace.clone())
}

/// Brings `window` to the front.
pub(crate) fn focus(window: AnyWindowHandle, cx: &mut App) {
    window
        .update(cx, |_, window, _| window.activate_window())
        .ok();
}
