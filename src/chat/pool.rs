//! Chat stores whose project is not on show but whose agents still work.
//!
//! A window shows one project at a time. Switching away from one with an
//! agent mid-turn parks its [`ChatStore`] here, so the agent carries on;
//! switching back takes the same store. A parked store goes away, and its
//! providers with it, as soon as nothing in it is running.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::{App, Entity, Global, Subscription};

use super::ChatStore;

struct Parked {
    store: Entity<ChatStore>,
    _watch: Subscription,
}

#[derive(Default)]
struct Pool(HashMap<PathBuf, Parked>);

impl Global for Pool {}

/// Keeps `store` running after its window moved to another project. A store
/// with nothing running is left to go.
pub(crate) fn park(store: Entity<ChatStore>, cx: &mut App) {
    if !store.read(cx).busy() {
        return;
    }
    let root = store.read(cx).root().to_path_buf();
    let watch = cx.observe(&store, |store, cx| {
        if store.read(cx).busy() {
            return;
        }
        let root = store.read(cx).root().to_path_buf();
        // Not while the store is telling its observers.
        cx.defer(move |cx| {
            let idle = cx
                .default_global::<Pool>()
                .0
                .get(&root)
                .map(|parked| parked.store.clone())
                .is_some_and(|store| !store.read(cx).busy());
            if idle {
                cx.default_global::<Pool>().0.remove(&root);
            }
        });
    });
    let parked = Parked {
        store,
        _watch: watch,
    };
    cx.default_global::<Pool>().0.insert(root, parked);
}

/// The store parked for the project at `root`, if there is one.
pub(crate) fn take(root: &Path, cx: &mut App) -> Option<Entity<ChatStore>> {
    let parked = cx.default_global::<Pool>().0.remove(root)?;
    Some(parked.store)
}

/// Stops every parked store: openAE is closing.
pub(crate) fn clear(cx: &mut App) {
    cx.default_global::<Pool>().0.clear();
}
