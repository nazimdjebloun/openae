//! Every open page in the app. They outlive the window's current project:
//! switching away and back finds them as they were.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use browser::Url;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Global, SharedString};
use settings::Settings;

use super::live::WebPage;
use crate::agent_tools::Owner;

#[derive(Default)]
struct Pages {
    open: Vec<Entity<WebPage>>,
    /// How many were ever opened, for their ids.
    opened: usize,
    /// Tells this run's ids from those an earlier run saved in a layout.
    run: Option<u128>,
    /// Agents may use the user's pages.
    shared: bool,
}

impl Global for Pages {}

/// Takes what the settings say about the browser.
pub(crate) fn apply(settings: &Settings, cx: &mut App) {
    cx.default_global::<Pages>().shared = settings.agents_use_browser;
}

/// Opens a page for the project at `root`, at `address` when there is one.
/// It shows nowhere until a tab is made for it.
pub(crate) fn open(
    root: PathBuf,
    address: Option<Url>,
    owner: Owner,
    cx: &mut App,
) -> Entity<WebPage> {
    let id = new_id(cx);
    let page = cx.new(|_| WebPage::new(id, root, address, owner));
    keep(&page, cx);
    page
}

pub(super) fn new_id(cx: &mut App) -> SharedString {
    let all = cx.default_global::<Pages>();
    all.opened += 1;
    let run = *all.run.get_or_insert_with(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_millis())
    });
    format!("{run:x}-{}", all.opened).into()
}

pub(super) fn keep(page: &Entity<WebPage>, cx: &mut App) {
    cx.default_global::<Pages>().open.push(page.clone());
}

/// The open page called `id`.
pub(crate) fn find(id: &str, cx: &App) -> Option<Entity<WebPage>> {
    all(cx)
        .iter()
        .find(|page| page.read(cx).id() == id)
        .cloned()
}

/// The open pages of the project folder `root`, oldest first.
pub(crate) fn of(root: &Path, cx: &App) -> Vec<Entity<WebPage>> {
    all(cx)
        .iter()
        .filter(|page| page.read(cx).root() == root)
        .cloned()
        .collect()
}

/// Whether the user shares `page`, one of their own, with agents.
pub(crate) fn shared(page: &WebPage, cx: &App) -> bool {
    page.shared()
        .unwrap_or_else(|| cx.try_global::<Pages>().is_some_and(|pages| pages.shared))
}

/// Whether the agent of `conversation` may see and use `page`.
pub(crate) fn open_to(page: &WebPage, conversation: &str, cx: &App) -> bool {
    page.given().has(conversation) || page.owner().lets_in(conversation, shared(page, cx))
}

/// Lets go of a page: it closes once its tab is gone too.
pub(crate) fn close(id: &str, cx: &mut App) {
    let Some(at) = all(cx).iter().position(|page| page.read(cx).id() == id) else {
        return;
    };
    cx.default_global::<Pages>().open.remove(at);
    rest(cx);
}

/// Closes a page and has its tab close, wherever that is.
pub(crate) fn end(page: &Entity<WebPage>, cx: &mut App) {
    page.update(cx, WebPage::end);
}

/// Closes every page of a project in `folders`: its window is closing, or a
/// worktree of it goes.
pub(crate) fn close_of(folders: &[PathBuf], cx: &mut App) {
    let left = all(cx)
        .iter()
        .filter(|page| !folders.iter().any(|root| root == page.read(cx).root()))
        .cloned()
        .collect();
    cx.default_global::<Pages>().open = left;
    rest(cx);
}

/// With no page left, the browser ends too, after a while.
fn rest(cx: &mut App) {
    if all(cx).is_empty() {
        super::engine::rest(cx);
    }
}

/// Whether any page is open.
pub(crate) fn any(cx: &App) -> bool {
    !all(cx).is_empty()
}

/// Closes every page, and the browser with them: openAE is closing.
pub(crate) fn clear(cx: &mut App) {
    cx.default_global::<Pages>().open.clear();
    super::engine::end(cx);
}

fn all(cx: &App) -> &[Entity<WebPage>] {
    cx.try_global::<Pages>().map_or(&[], |pages| &pages.open)
}
