//! Every open terminal in the app. They outlive the window's current
//! project: switching away and back finds them still running.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Global, SharedString};
use terminal::Launch;

use super::live::{Owner, Terminal};

#[derive(Default)]
struct Terminals {
    open: Vec<Entity<Terminal>>,
    /// How many were ever opened, for their ids.
    opened: usize,
    /// Tells this run's ids from those an earlier run saved in a layout.
    run: Option<u128>,
}

impl Global for Terminals {}

/// Opens a terminal for the project at `root`. It shows nowhere until a tab
/// is made for it.
pub(crate) fn open(root: PathBuf, launch: Launch, owner: Owner, cx: &mut App) -> Entity<Terminal> {
    let all = cx.default_global::<Terminals>();
    all.opened += 1;
    let run = *all.run.get_or_insert_with(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_millis())
    });
    let id = SharedString::from(format!("{run:x}-{}", all.opened));
    let terminal = cx.new(|_| Terminal::new(id, root, launch, owner));
    cx.default_global::<Terminals>().open.push(terminal.clone());
    terminal
}

/// The open terminal called `id`.
pub(crate) fn find(id: &str, cx: &App) -> Option<Entity<Terminal>> {
    all(cx)
        .iter()
        .find(|terminal| terminal.read(cx).id() == id)
        .cloned()
}

/// The open terminals of the project at `root`, oldest first.
pub(crate) fn of(root: &Path, cx: &App) -> Vec<Entity<Terminal>> {
    all(cx)
        .iter()
        .filter(|terminal| terminal.read(cx).root() == root)
        .cloned()
        .collect()
}

/// Ends a terminal: its shell stops once its tab is gone too.
pub(crate) fn close(id: &str, cx: &mut App) {
    let Some(at) = all(cx)
        .iter()
        .position(|terminal| terminal.read(cx).id() == id)
    else {
        return;
    };
    cx.default_global::<Terminals>().open.remove(at);
}

/// Ends every terminal of the project at `root`: its window is closing.
pub(crate) fn close_of(root: &Path, cx: &mut App) {
    let left = all(cx)
        .iter()
        .filter(|terminal| terminal.read(cx).root() != root)
        .cloned()
        .collect();
    cx.default_global::<Terminals>().open = left;
}

/// Ends every terminal: openAE is closing.
pub(crate) fn clear(cx: &mut App) {
    cx.default_global::<Terminals>().open.clear();
}

/// Whether a program runs in a terminal of a project other than `root`.
pub(crate) fn busy_elsewhere(root: &Path, cx: &App) -> bool {
    all(cx).iter().any(|terminal| {
        let terminal = terminal.read(cx);
        terminal.root() != root && terminal.running().is_some()
    })
}

fn all(cx: &App) -> &[Entity<Terminal>] {
    cx.try_global::<Terminals>()
        .map_or(&[], |terminals| &terminals.open)
}
