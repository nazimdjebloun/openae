//! Which parts of a page are folded open.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, SharedString, Window, div};

use crate::ui;

/// How long a part folding away is still drawn: until it has closed over
/// itself (see [`ui::unfold`]).
const SETTLE: Duration = Duration::from_millis(400);

/// The open parts of a page, by key.
pub(crate) struct Folds<K> {
    open: HashSet<K>,
    turned: HashMap<K, Instant>,
}

impl<K> Default for Folds<K> {
    fn default() -> Self {
        Self {
            open: HashSet::new(),
            turned: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash + Clone> Folds<K> {
    pub(crate) fn is_open(&self, key: &K) -> bool {
        self.open.contains(key)
    }

    pub(crate) fn open_keys(&self) -> impl Iterator<Item = &K> {
        self.open.iter()
    }

    /// Something of it is on screen: it is open, or still folding away. What
    /// it holds needs building only then.
    pub(crate) fn draws(&self, key: &K) -> bool {
        self.is_open(key) || self.turned.get(key).is_some_and(|at| at.elapsed() < SETTLE)
    }

    /// Opens or folds it; `true` when it is open now.
    pub(crate) fn toggle(&mut self, key: K) -> bool {
        let open = !self.open.remove(&key);
        if open {
            self.open.insert(key.clone());
        }
        self.turned.insert(key, Instant::now());
        open
    }

    pub(crate) fn open(&mut self, key: K) {
        if self.open.insert(key.clone()) {
            self.turned.insert(key, Instant::now());
        }
    }

    pub(crate) fn fold_all(&mut self) {
        for key in self.open.drain() {
            self.turned.insert(key, Instant::now());
        }
    }

    pub(crate) fn any_open(&self) -> bool {
        !self.open.is_empty()
    }
}

/// `content` folding open and shut. It is built beforehand, by a view that
/// has its own context at hand; `None` while nothing of it shows.
pub(crate) fn fold(
    id: impl Into<SharedString>,
    open: bool,
    content: Option<AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    ui::unfold(id, open, window, cx, move |_, _| {
        content.unwrap_or_else(|| div().into_any_element())
    })
}
