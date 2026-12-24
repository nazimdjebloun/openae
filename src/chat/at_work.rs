//! What the agents of every project are doing, for the project tiles on the
//! rail. A window shows one project, but the agents of others carry on: in
//! another window, or in [`super::pool`]. Without this, one of them could
//! wait for an answer with nothing on screen to say so.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, EntityId, Global, WeakEntity};

use super::ChatStore;

/// What a project's agents are doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AtWork {
    /// Chats with an agent waiting for the user's answer.
    pub waiting: usize,
    /// An agent works, waiting or not.
    pub working: bool,
}

/// Every chat store there is, by entity: the project it is for and what goes
/// on in it. Changes only when a project's state does, not with every word
/// of a reply.
#[derive(Default)]
pub(crate) struct AgentsAtWork(HashMap<EntityId, Tracked>);

struct Tracked {
    store: WeakEntity<ChatStore>,
    root: PathBuf,
    state: AtWork,
}

struct Shared(Entity<AgentsAtWork>);

impl Global for Shared {}

impl AgentsAtWork {
    /// The one for the whole app.
    pub(crate) fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(shared) = cx.try_global::<Shared>() {
            return shared.0.clone();
        }
        let entity = cx.new(|_| Self::default());
        cx.set_global(Shared(entity.clone()));
        entity
    }

    /// Follows `store` until it goes away. Following it twice is harmless.
    pub(crate) fn track(&mut self, store: &Entity<ChatStore>, cx: &mut Context<Self>) {
        let id = store.entity_id();
        if self.0.contains_key(&id) {
            return;
        }
        let root = store.read(cx).root().to_path_buf();
        let tracked = Tracked {
            store: store.downgrade(),
            root,
            state: state_of(store, cx),
        };
        self.0.insert(id, tracked);
        cx.observe(store, move |this, store, cx| {
            let now = state_of(&store, cx);
            if let Some(known) = this.0.get_mut(&id)
                && known.state != now
            {
                known.state = now;
                cx.notify();
            }
        })
        .detach();
        cx.observe_release(store, move |this, _, cx| {
            this.0.remove(&id);
            cx.notify();
        })
        .detach();
        cx.notify();
    }

    /// What goes on in the project at `root`.
    pub(crate) fn of(&self, root: &Path) -> AtWork {
        self.0.values().filter(|tracked| tracked.root == root).fold(
            AtWork::default(),
            |sum, tracked| AtWork {
                waiting: sum.waiting + tracked.state.waiting,
                working: sum.working || tracked.state.working,
            },
        )
    }
}

/// The chats of the project at `root`, when a window shows it or its agents
/// were at work not long ago.
pub(crate) fn store_of(root: &Path, cx: &App) -> Option<Entity<ChatStore>> {
    let agents = cx.try_global::<Shared>()?.0.read(cx);
    agents
        .0
        .values()
        .filter(|tracked| tracked.root == root)
        .find_map(|tracked| tracked.store.upgrade())
}

/// Ends the agents of every project: openAE is closing. They have when
/// [`wait_for_ends`](super::store::wait_for_ends) returns.
pub(crate) fn end_all(cx: &mut App) {
    let stores: Vec<_> = AgentsAtWork::shared(cx)
        .read(cx)
        .0
        .values()
        .filter_map(|tracked| tracked.store.upgrade())
        .collect();
    for store in stores {
        store.update(cx, |store, _| store.end_agents());
    }
}

fn state_of(store: &Entity<ChatStore>, cx: &App) -> AtWork {
    let store = store.read(cx);
    AtWork {
        waiting: store.waiting_on_user(),
        working: store.busy(),
    }
}
