//! What the agents of every project are doing, for the project tiles on the
//! rail. A window shows one project, but the agents of others carry on: in
//! another window, or in [`super::pool`]. Without this, one of them could
//! wait for an answer with nothing on screen to say so.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, EntityId, Global};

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
pub(crate) struct AgentsAtWork(HashMap<EntityId, (PathBuf, AtWork)>);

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
        self.0.insert(id, (root, state_of(store, cx)));
        cx.observe(store, move |this, store, cx| {
            let now = state_of(&store, cx);
            if let Some((_, known)) = this.0.get_mut(&id)
                && *known != now
            {
                *known = now;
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
        self.0.values().filter(|(path, _)| path == root).fold(
            AtWork::default(),
            |sum, (_, state)| AtWork {
                waiting: sum.waiting + state.waiting,
                working: sum.working || state.working,
            },
        )
    }
}

fn state_of(store: &Entity<ChatStore>, cx: &App) -> AtWork {
    let store = store.read(cx);
    AtWork {
        waiting: store.waiting_on_user(),
        working: store.busy(),
    }
}
