//! Every open terminal in the app. They outlive the window's current
//! project: switching away and back finds them still running.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Global, SharedString};
use settings::Settings;
use terminal::Launch;

use super::live::Terminal;
use crate::agent_tools::Owner;

#[derive(Default)]
struct Terminals {
    open: Vec<Entity<Terminal>>,
    /// How many were ever opened, for their ids.
    opened: usize,
    /// Tells this run's ids from those an earlier run saved in a layout.
    run: Option<u128>,
    /// The program new ones run, when the user chose one.
    shell: Option<String>,
    /// How many lines new ones keep.
    scrollback: Option<usize>,
    /// Agents may use the user's terminals.
    shared: bool,
}

impl Global for Terminals {}

/// Takes what the settings say about terminals.
pub(crate) fn apply(settings: &Settings, cx: &mut App) {
    let shell = settings.terminal_shell.trim();
    let all = cx.default_global::<Terminals>();
    all.shell = (!shell.is_empty()).then(|| shell.to_owned());
    all.scrollback = Some(settings.terminal_scrollback.lines());
    all.shared = settings.agents_use_terminals;
}

/// A shell in `folder`: the one chosen in settings, or the user's own.
pub(crate) fn launch_in(folder: PathBuf, cx: &App) -> Launch {
    let chosen = cx.try_global::<Terminals>();
    Launch {
        shell: chosen.and_then(|terminals| terminals.shell.clone()),
        scrollback: chosen.and_then(|terminals| terminals.scrollback),
        ..Launch::in_folder(folder)
    }
}

/// Whether the agent of `conversation` may see and use `terminal`: its own
/// and one the user sent it always, the user's when they share it, and
/// another chat's never.
pub(crate) fn open_to(terminal: &Terminal, conversation: &str, cx: &App) -> bool {
    terminal.given().has(conversation)
        || terminal.owner().lets_in(conversation, shared(terminal, cx))
}

/// Whether the user shares `terminal`, one of their own, with agents.
pub(crate) fn shared(terminal: &Terminal, cx: &App) -> bool {
    terminal.shared().unwrap_or_else(|| {
        cx.try_global::<Terminals>()
            .is_some_and(|terminals| terminals.shared)
    })
}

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

/// The open terminals of the project folder `root`, oldest first.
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

/// Ends a terminal and has its tab close, wherever that is.
pub(crate) fn end(terminal: &Entity<Terminal>, cx: &mut App) {
    let id = terminal.read(cx).id().clone();
    terminal.update(cx, Terminal::end);
    close(&id, cx);
}

/// Ends every terminal of a project in `folders`: its window is closing, or a
/// worktree of it goes.
pub(crate) fn close_of(folders: &[PathBuf], cx: &mut App) {
    let left = all(cx)
        .iter()
        .filter(|terminal| !folders.iter().any(|root| root == terminal.read(cx).root()))
        .cloned()
        .collect();
    cx.default_global::<Terminals>().open = left;
}

/// Ends every terminal: openAE is closing.
pub(crate) fn clear(cx: &mut App) {
    cx.default_global::<Terminals>().open.clear();
}

/// How many programs run in terminals of the folders that are `meant`.
pub(crate) fn busy_in(meant: impl Fn(&Path) -> bool, cx: &App) -> usize {
    all(cx)
        .iter()
        .map(|terminal| terminal.read(cx))
        .filter(|terminal| meant(terminal.root()) && terminal.running().is_some())
        .count()
}

fn all(cx: &App) -> &[Entity<Terminal>] {
    cx.try_global::<Terminals>()
        .map_or(&[], |terminals| &terminals.open)
}
