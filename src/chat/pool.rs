//! Chat stores whose project is not on show.
//!
//! A window shows one project at a time. Switching away from one parks its
//! [`ChatStore`] here, so an agent mid-turn carries on; switching back takes
//! the same store. Once nothing in it is running a store stays a while, for
//! the user may come back, and then goes away, and its providers with it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Global, Subscription, Task};
use projects::ProjectId;

use super::ChatStore;
use super::at_work::{self, AgentsAtWork};
use super::store::HarnessKind;

/// How long a store with nothing running stays.
const LINGER: Duration = Duration::from_secs(10 * 60);
/// How many such stores stay at most: each may hold a provider's process.
const MOST_IDLE: usize = 3;

struct Parked {
    store: Entity<ChatStore>,
    /// Since when nothing runs in it, and what ends its stay.
    idle: Option<(Instant, Task<()>)>,
    _watch: Subscription,
}

#[derive(Default)]
struct Pool(HashMap<PathBuf, Parked>);

impl Global for Pool {}

/// Keeps `store` after its window moved to another project. A store that
/// has nothing to keep is left to go.
pub(crate) fn park(store: Entity<ChatStore>, cx: &mut App) {
    let chats = store.read(cx);
    if chats.ended() {
        return;
    }
    if chats.busy() || chats.has_connections() {
        keep(store, cx);
    }
}

/// The store of `project`, whose main folder is `root`: the one there is, or
/// a new one here with the settings of `like`, for an agent of that project
/// to write to one of this. Not from inside `like`.
pub(crate) fn store_for(
    project: ProjectId,
    root: &Path,
    like: &Entity<ChatStore>,
    cx: &mut App,
) -> Entity<ChatStore> {
    if let Some(store) = at_work::store_of(root, cx) {
        return store;
    }
    let other = like.read(cx).for_project(project, root);
    let store = cx.new(|_| other);
    AgentsAtWork::shared(cx).update(cx, |agents, cx| agents.track(&store, cx));
    store.update(cx, |store, cx| store.start_ticker(cx));
    keep(store.clone(), cx);
    store
}

fn keep(store: Entity<ChatStore>, cx: &mut App) {
    let root = store.read(cx).root().to_path_buf();
    let watch = cx.observe(&store, {
        let root = root.clone();
        move |_, cx| {
            let root = root.clone();
            // Not while the store is telling its observers.
            cx.defer(move |cx| settle(&root, cx));
        }
    });
    let parked = Parked {
        store,
        idle: None,
        _watch: watch,
    };
    cx.default_global::<Pool>().0.insert(root.clone(), parked);
    settle(&root, cx);
}

/// Starts or stops the wait after which the store parked for `root` goes.
fn settle(root: &Path, cx: &mut App) {
    let Some(parked) = cx.default_global::<Pool>().0.get(root) else {
        return;
    };
    let (store, waiting) = (parked.store.clone(), parked.idle.is_some());
    let busy = store.read(cx).busy();
    if busy != waiting {
        return;
    }
    let idle = (!busy).then(|| {
        let root = root.to_path_buf();
        let leave = cx.spawn(async move |cx| {
            cx.background_executor().timer(LINGER).await;
            cx.update(|cx| {
                // Its own task goes with it, so not from inside of it.
                cx.defer(move |cx| {
                    cx.default_global::<Pool>().0.remove(&root);
                });
            });
        });
        (Instant::now(), leave)
    });
    let pool = &mut cx.default_global::<Pool>().0;
    if let Some(parked) = pool.get_mut(root) {
        parked.idle = idle;
    }
    let mut resting: Vec<(Instant, PathBuf)> = pool
        .iter()
        .filter_map(|(root, parked)| Some((parked.idle.as_ref()?.0, root.clone())))
        .collect();
    resting.sort();
    let over = resting.len().saturating_sub(MOST_IDLE);
    for (_, root) in resting.into_iter().take(over) {
        pool.remove(&root);
    }
}

/// The agents at work in parked projects.
pub(crate) fn working_agents(cx: &App) -> Vec<HarnessKind> {
    cx.try_global::<Pool>()
        .into_iter()
        .flat_map(|pool| pool.0.values())
        .flat_map(|parked| parked.store.read(cx).working_agents())
        .collect()
}

/// Whether the project at `root` has a store parked here.
pub(crate) fn has(root: &Path, cx: &App) -> bool {
    cx.try_global::<Pool>()
        .is_some_and(|pool| pool.0.contains_key(root))
}

/// The store parked for the project at `root`, if there is one.
pub(crate) fn take(root: &Path, cx: &mut App) -> Option<Entity<ChatStore>> {
    let parked = cx.default_global::<Pool>().0.remove(root)?;
    parked.store.update(cx, |store, cx| store.come_back(cx));
    Some(parked.store)
}

/// Lets go of the store parked for the project at `root`, which is gone.
pub(crate) fn forget(root: &Path, cx: &mut App) {
    cx.default_global::<Pool>().0.remove(root);
}

/// Stops every parked store: openAE is closing.
pub(crate) fn clear(cx: &mut App) {
    cx.default_global::<Pool>().0.clear();
}
