//! What the store keeps about each chat and each provider.

use std::ops::{Index, IndexMut};

use super::*;

/// The chats something is known or under way of, by openAE conversation id.
#[derive(Default)]
pub(super) struct Chats(HashMap<String, Chat>);

/// One chat, beyond what its row in the list says.
#[derive(Default)]
pub(super) struct Chat {
    /// Its conversation, while it is loaded.
    live: Option<LiveSession>,
    /// Its first message's provider session is being created.
    pub(super) creating: bool,
    /// Its staged model is being applied before a send.
    pub(super) applying: bool,
    /// Its provider session is being picked up again.
    pub(super) attaching: bool,
    /// Its provider's transcript is being read.
    pub(super) syncing: Reading,
    /// An older page of its history is being read.
    pub(super) loading_older: bool,
    /// What happened in it while it was not loaded, until it is.
    pub(super) missed: Vec<(HarnessKind, SessionUpdate)>,
    /// Its first message has a worktree made for it.
    pub(super) new_worktree: bool,
    /// That worktree is being made, with a message or without.
    pub(super) making: Option<super::folders::Making>,
    /// What to say once its message went out, which clears what was said
    /// before.
    pub(super) to_tell: Vec<String>,
    /// The folder it is moving to, as its own is gone.
    pub(super) going_to: Option<super::handoff::Destination>,
    /// It was loaded for a tab nobody has looked at yet: its provider
    /// session is left alone until then.
    pub(super) dormant: bool,
    /// Its session was made ready for a message.
    pub(super) warmed: bool,
    /// Its session was let go of since it was last used.
    pub(super) rested: bool,
    /// The provider and model for its next message.
    pub(super) staged: Option<PendingSwitch>,
    /// The choice the switch being prepared was started with, staged again
    /// when it doesn't work out.
    pub(super) staged_before: Option<PendingSwitch>,
    /// The provider it leaves is writing a summary for the next one.
    pub(super) writer: Option<super::handoff::Writer>,
    /// A message waiting for its provider: to connect, or to be ready for
    /// the conversation after a switch.
    pub(super) queued: Option<String>,
    /// How it was put away before the message that is on its way took it out.
    pub(super) filed: Option<super::manage::Filed>,
    /// When it was last at work or typed in.
    pub(super) used: Option<Instant>,
    /// The tabs that show it hold the other end.
    pub(super) watched: Weak<Watched>,
}

impl Chat {
    /// Whether a message is on its way to the agent.
    pub(super) fn sending(&self) -> bool {
        self.queued.is_some() || self.creating || self.applying
    }

    /// Whether what is loaded of it is still needed.
    pub(super) fn in_use(&self) -> bool {
        self.sending()
            || self.attaching
            || self.syncing.running()
            || self.staged.is_some()
            || self.new_worktree
            || self.going_to.is_some()
            || self.watched.strong_count() > 0
    }
}

impl Chats {
    pub(super) fn get(&self, id: &str) -> Option<&Chat> {
        self.0.get(id)
    }

    pub(super) fn get_mut(&mut self, id: &str) -> Option<&mut Chat> {
        self.0.get_mut(id)
    }

    /// The chat `id`, to note something about it.
    pub(super) fn entry(&mut self, id: &str) -> &mut Chat {
        if !self.0.contains_key(id) {
            self.0.insert(id.to_owned(), Chat::default());
        }
        #[expect(clippy::expect_used, reason = "it was put there just now")]
        self.0.get_mut(id).expect("a chat that was just added")
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&String, &Chat)> {
        self.0.iter()
    }

    /// The loaded conversation `id`.
    pub(super) fn live(&self, id: &str) -> Option<&LiveSession> {
        self.0.get(id)?.live.as_ref()
    }

    pub(super) fn live_mut(&mut self, id: &str) -> Option<&mut LiveSession> {
        self.0.get_mut(id)?.live.as_mut()
    }

    /// Every loaded conversation.
    pub(super) fn lives(&self) -> impl Iterator<Item = &LiveSession> {
        self.0.values().filter_map(|chat| chat.live.as_ref())
    }

    pub(super) fn lives_mut(&mut self) -> impl Iterator<Item = &mut LiveSession> {
        self.0.values_mut().filter_map(|chat| chat.live.as_mut())
    }

    /// The loaded chats nothing happened in for `long`. For one that is at
    /// work it starts over.
    pub(super) fn idle_for(&mut self, long: Duration) -> Vec<String> {
        let now = Instant::now();
        let mut idle = Vec::new();
        for (id, chat) in &mut self.0 {
            let Some(live) = &chat.live else { continue };
            if live.status != SessionLiveStatus::Idle || live.working() {
                chat.used = Some(now);
                chat.rested = false;
            } else if now.duration_since(*chat.used.get_or_insert(now)) > long {
                idle.push(id.clone());
            }
        }
        idle
    }

    pub(super) fn is_loaded(&self, id: &str) -> bool {
        self.live(id).is_some()
    }

    /// Keeps a loaded conversation, in place of what was loaded of it.
    pub(super) fn load(&mut self, live: LiveSession) {
        let chat = self.entry(&live.conversation_id.clone());
        chat.live = Some(live);
    }

    /// Takes a loaded conversation out, to change it next to the rest of the
    /// store. It has to be put back.
    pub(super) fn take_live(&mut self, id: &str) -> Option<LiveSession> {
        self.0.get_mut(id)?.live.take()
    }

    /// The provider or model picked for the chat's next message.
    pub(super) fn staged(&self, id: &str) -> Option<&PendingSwitch> {
        self.0.get(id)?.staged.as_ref()
    }

    pub(super) fn staged_mut(&mut self, id: &str) -> Option<&mut PendingSwitch> {
        self.0.get_mut(id)?.staged.as_mut()
    }

    pub(super) fn unstage(&mut self, id: &str) -> Option<PendingSwitch> {
        self.0.get_mut(id)?.staged.take()
    }

    /// Takes back the message that waits for the chat's provider.
    pub(super) fn take_queued(&mut self, id: &str) -> Option<String> {
        self.0.get_mut(id)?.queued.take()
    }

    /// Forgets everything about a chat.
    pub(super) fn forget(&mut self, id: &str) {
        self.0.remove(id);
    }
}

/// Every provider openAE can drive, by kind.
#[derive(Default)]
pub(super) struct Providers([Provider; HarnessKind::ALL.len()]);

/// What the store knows of one provider.
#[derive(Default)]
pub(super) struct Provider {
    /// Its connection, kept so that its chats go on while new ones start
    /// elsewhere.
    pub(super) harness: Option<Arc<dyn Harness>>,
    /// It is being connected right now.
    pub(super) connecting: bool,
    /// Who waits for that.
    pub(super) waiters: Vec<ConnectWaiter>,
    /// Why it couldn't be connected or its sessions couldn't be read.
    pub(super) error: Option<SharedString>,
    /// Set while it is updated and must not start: whether it is wanted
    /// once that is over.
    pub(super) held: Option<bool>,
    /// The program it was started from.
    pub(super) program: Option<ProgramStamp>,
    /// Its program was updated: it starts again once nothing works in it.
    pub(super) outdated: bool,
    pub(super) capabilities: Option<Capabilities>,
    pub(super) catalog: Option<Catalog>,
    /// The catalog is being read right now.
    pub(super) reading_catalog: bool,
    /// The last time, it couldn't be read.
    pub(super) catalog_failed: bool,
    /// The provider's paid subscription has ended (Claude): it stays signed
    /// in, but isn't offered for new chats or models until it is active again.
    pub(super) plan_ended: bool,
    /// Its session list is being read.
    pub(super) refreshing: Reading,
}

impl Provider {
    pub(super) fn connected(&self) -> bool {
        self.harness.is_some()
    }

    /// Whether it is known to have no list of sessions.
    pub(super) fn lacks_discovery(&self) -> bool {
        self.capabilities
            .is_some_and(|capabilities| !capabilities.session_discovery)
    }
}

impl Providers {
    pub(super) fn iter(&self) -> impl Iterator<Item = &Provider> {
        self.0.iter()
    }
}

impl Index<HarnessKind> for Providers {
    type Output = Provider;

    fn index(&self, kind: HarnessKind) -> &Provider {
        &self.0[kind as usize]
    }
}

impl IndexMut<HarnessKind> for Providers {
    fn index_mut(&mut self, kind: HarnessKind) -> &mut Provider {
        &mut self.0[kind as usize]
    }
}

/// Something read one at a time: asking again while it is being read means
/// once more after that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Reading {
    #[default]
    Idle,
    Running,
    RunningThenAgain,
}

impl Reading {
    pub(super) fn running(self) -> bool {
        self != Self::Idle
    }

    /// Whether to start reading now.
    pub(super) fn begin(&mut self) -> bool {
        let idle = !self.running();
        *self = if idle {
            Self::Running
        } else {
            Self::RunningThenAgain
        };
        idle
    }

    /// The read is over. Whether it was asked for again meanwhile.
    pub(super) fn end(&mut self) -> bool {
        std::mem::take(self) == Self::RunningThenAgain
    }
}
