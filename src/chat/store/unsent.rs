//! Chats nothing was ever sent in. An empty one goes without a trace; one
//! with something typed or attached is a draft, and discarding it can be
//! undone. Neither is worth the trash.

use gpui_kit::App;

use super::*;
use crate::chat::drafts::{self, Draft, Edited};
use crate::chat::unsent_projects;

/// How long an empty chat without a tab is left alone. Another openAE may
/// have it open.
const LEFT_EMPTY: i64 = 60 * 60;

/// How far a chat got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Nothing was sent, typed or attached.
    Empty,
    /// Nothing was sent, but something is typed or attached, or the user
    /// named it.
    Draft,
    /// Something was sent.
    Started,
}

/// How a chat left the list, for the window that shows it.
pub enum PutAway {
    /// It is gone for good, or there was nothing in it.
    Gone,
    /// A draft was discarded.
    Discarded(Box<Discarded>),
    /// It is in the trash.
    Trashed {
        /// The conversation's title.
        title: String,
    },
}

/// A discarded draft, to put back.
#[derive(Clone)]
pub struct Discarded {
    record: ConversationRecord,
    draft: Option<Draft>,
}

impl Discarded {
    /// What the list called it.
    pub fn name(&self) -> String {
        match &self.draft {
            Some(draft) if !self.record.title_locked => draft.label(),
            _ => self.record.title.clone(),
        }
    }
}

impl ChatStore {
    /// How far a conversation got.
    pub fn standing(&self, conversation_id: &str, cx: &App) -> Standing {
        self.standing_with(conversation_id, self.row(conversation_id), cx)
    }

    /// [`Self::standing`] of a conversation in the list.
    pub fn standing_of(&self, row: &ConversationRow, cx: &App) -> Standing {
        self.standing_with(&row.record.id, Some(row), cx)
    }

    fn standing_with(&self, id: &str, row: Option<&ConversationRow>, cx: &App) -> Standing {
        let live = self.chats.live(id);
        let sending = self.chats.get(id).is_some_and(Chat::sending);
        let started = sending
            || live.is_some_and(|live| !live.unused())
            // One made just now has no row yet.
            || row.map_or(live.is_none(), |row| {
                !row.never_sent || row.record.deleted_at.is_some()
            });
        if started {
            Standing::Started
        } else if drafts::get(id, cx).is_some() || row.is_some_and(|row| row.record.title_locked) {
            Standing::Draft
        } else {
            Standing::Empty
        }
    }

    /// Whether something waits in the composer of a conversation that was
    /// used before. One that wasn't is a [`Standing::Draft`].
    pub fn unsent(&self, conversation_id: &str, cx: &App) -> bool {
        drafts::get(conversation_id, cx).is_some()
            && self.standing(conversation_id, cx) == Standing::Started
    }

    /// Reads what was typed in this project's chats before a restart.
    pub(crate) fn load_drafts(&self, cx: &mut Context<Self>) {
        drafts::load(self.project.as_str(), &self.db, cx);
        // What still waited goes with the store, but its text must not.
        cx.on_release(|this, cx| this.give_up_waiting(cx)).detach();
    }

    /// Nothing is sent from here any more: every message that waited goes
    /// back to its composer.
    pub(super) fn give_up_waiting(&mut self, cx: &mut App) {
        let ids: Vec<String> = self.chats.iter().map(|(id, _)| id.clone()).collect();
        for id in ids {
            drafts::give_up_waiting(&id, &self.db, cx);
            self.chats.take_queued(&id);
            // A worktree that is being made comes too late for it.
            if let Some(chat) = self.chats.get_mut(&id) {
                chat.making = None;
            }
        }
    }

    /// What is typed in a chat changed. The list shows whether there is
    /// something, and its name while nothing was sent.
    pub(in crate::chat) fn draft_edited(
        &self,
        conversation_id: &str,
        edited: Edited,
        cx: &mut Context<Self>,
    ) {
        let shows = match edited {
            Edited::Inside => false,
            Edited::Renamed => self.standing(conversation_id, cx) != Standing::Started,
            Edited::CameOrWent => true,
        };
        if shows {
            cx.notify();
        }
    }

    /// The user closed a conversation's tab. An empty one goes with it.
    pub fn tab_closed(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        if self.standing(conversation_id, cx) == Standing::Empty {
            self.discard_conversation(conversation_id, cx);
        }
    }

    /// Removes a conversation nothing was ever sent in, past the trash. Any
    /// other is left as it is.
    pub fn discard_conversation(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        if self.standing(conversation_id, cx) == Standing::Started {
            return;
        }
        let draft = drafts::take(conversation_id, cx);
        let id = conversation_id.to_owned();
        let asked = id.clone();
        self.with_database(
            move |db| {
                db.discard_conversation(&asked)
                    .log_err("chat", "discard the conversation")
                    .flatten()
            },
            move |this, record, cx| {
                let Some(record) = record else {
                    // Another openAE sent something in it meanwhile.
                    if let Some(draft) = draft {
                        drafts::keep(&id, draft, &this.db, cx);
                    }
                    this.reload_row(&id, cx);
                    return;
                };
                let how = if draft.is_some() || record.title_locked {
                    PutAway::Discarded(Box::new(Discarded { record, draft }))
                } else {
                    PutAway::Gone
                };
                this.drop_row(&id);
                this.put_away(&id, how, cx);
                this.reload_row(&id, cx);
                this.changed(cx);
            },
            cx,
        );
    }

    /// Puts a discarded draft back, and its tab if it had one.
    pub fn put_back(&mut self, discarded: Discarded, reopen: bool, cx: &mut Context<Self>) {
        let Discarded { record, draft } = discarded;
        let id = record.id.clone();
        self.with_database(
            move |db| {
                db.put_back_conversation(&record)
                    .log_err("chat", "put the draft back")
                    .is_some()
            },
            move |this, back, cx| {
                if !back {
                    return;
                }
                if let Some(draft) = draft {
                    drafts::keep(&id, draft, &this.db, cx);
                }
                this.reload_row(&id, cx);
                if reopen {
                    this.open_conversation(&id, cx);
                }
                this.changed(cx);
            },
            cx,
        );
    }

    /// Removes the empty chats nobody can be using: no tab shows them, and
    /// nothing happened in them for a while. `open` are the ones with a tab
    /// in the folder on show; another folder's tabs are its own to know.
    pub(crate) fn clear_left_empty(&mut self, open: &[String], cx: &mut Context<Self>) {
        let before = when::unix_now() - LEFT_EMPTY;
        let left: Vec<String> = self
            .lists
            .conversations
            .iter()
            .filter(|row| {
                let record = &row.record;
                record.updated_at < before
                    && self
                        .shown
                        .as_ref()
                        .is_none_or(|(checkout, _)| *checkout == record.checkout_id)
                    && record.archived_at.is_none()
                    && record.done_at.is_none()
                    && record.snoozed_until.is_none()
                    && !open.contains(&record.id)
                    && self.standing_of(row, cx) == Standing::Empty
            })
            .map(|row| row.record.id.clone())
            .collect();
        if left.is_empty() {
            return;
        }
        self.db
            .write("remove empty chats", move |db| db.discard_empty(&left));
        self.reload_lists(cx);
    }

    /// Whether putting a conversation away would stop its agent, or keep a
    /// message from reaching it.
    pub fn stops_work(&self, conversation_id: &str) -> bool {
        self.at_work(conversation_id) || self.chats.get(conversation_id).is_some_and(Chat::sending)
    }

    /// Tells the window that a conversation left the list.
    pub(super) fn put_away(&mut self, id: &str, how: PutAway, cx: &mut Context<Self>) {
        if !matches!(how, PutAway::Trashed { .. }) {
            self.chats.forget(id);
        }
        unsent_projects::refresh(&self.db, cx);
        cx.emit(ChatEvent::PutAway {
            conversation_id: id.to_owned(),
            how,
        });
    }

    /// Takes a conversation out of the list, ahead of reading that again.
    pub(super) fn drop_row(&mut self, id: &str) {
        self.lists.conversations.retain(|row| row.record.id != id);
    }
}
