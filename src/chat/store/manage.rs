//! What the user does to a conversation as a whole: naming, putting away,
//! deleting.

use sessions::SessionError;

use super::*;

/// How a chat was put away, and since when or until when.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Filed {
    Done(i64),
    Archived(i64),
    Snoozed(i64),
}

/// The same, for those who only show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FiledAs {
    Done,
    Archived,
    Paused,
}

impl Filed {
    fn of(record: &ConversationRecord) -> Option<Self> {
        if record.deleted_at.is_some() {
            return None;
        }
        (record.done_at.map(Self::Done))
            .or_else(|| record.archived_at.map(Self::Archived))
            .or_else(|| record.snoozed_until.map(Self::Snoozed))
    }
}

impl ChatStore {
    /// How a chat is put away, if it is.
    pub fn filed_as(&self, conversation_id: &str) -> Option<FiledAs> {
        Some(match Filed::of(&self.row(conversation_id)?.record)? {
            Filed::Done(_) => FiledAs::Done,
            Filed::Archived(_) => FiledAs::Archived,
            Filed::Snoozed(_) => FiledAs::Paused,
        })
    }

    /// A message goes out in a chat: it is no longer done, archived or
    /// paused. [`Self::file_again`] puts it back if the message can't.
    pub(super) fn take_out(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let Some(row) = self.row_mut(conversation_id) else {
            return;
        };
        let Some(filed) = Filed::of(&row.record) else {
            return;
        };
        row.record.done_at = None;
        row.record.archived_at = None;
        row.record.snoozed_until = None;
        self.chats.entry(conversation_id).filed = Some(filed);
        let id = conversation_id.to_owned();
        self.db.write("take the chat out", move |db| {
            let now = when::unix_now();
            match filed {
                Filed::Done(_) => db.set_done(&id, false, now),
                Filed::Archived(_) => db.set_archived(&id, false, now),
                Filed::Snoozed(_) => db.set_snoozed(&id, None, now),
            }
            .map(drop)
        });
        self.changed(cx);
    }

    /// The message that took a chat out didn't go: it is where it was.
    pub(super) fn file_again(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let Some(filed) = self
            .chats
            .get_mut(conversation_id)
            .and_then(|chat| chat.filed.take())
        else {
            return;
        };
        if let Some(row) = self.row_mut(conversation_id) {
            match filed {
                Filed::Done(at) => row.record.done_at = Some(at),
                Filed::Archived(at) => row.record.archived_at = Some(at),
                Filed::Snoozed(until) => row.record.snoozed_until = Some(until),
            }
        }
        let id = conversation_id.to_owned();
        self.db.write("put the chat back", move |db| {
            match filed {
                Filed::Done(at) => db.set_done(&id, true, at),
                Filed::Archived(at) => db.set_archived(&id, true, at),
                Filed::Snoozed(until) => db.set_snoozed(&id, Some(until), when::unix_now()),
            }
            .map(drop)
        });
        self.changed(cx);
    }

    /// Renames a conversation and locks the title against automatic updates.
    pub fn rename_conversation(
        &mut self,
        conversation_id: &str,
        title: &str,
        cx: &mut Context<Self>,
    ) {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return;
        }
        let title = trimmed.to_owned();
        let shown = title.clone();
        self.change_conversation(
            conversation_id,
            "rename the conversation",
            move |db, id, now| db.rename_conversation(id, &title, now),
            move |this, id, cx| {
                if let Some(live) = this.chats.live_mut(id) {
                    live.title = shown;
                }
                this.give_title(id, true, cx);
            },
            cx,
        );
    }

    /// Does something to a conversation as a whole, then shows the list as it
    /// is after that. `then` runs in between, unless nothing came of it.
    pub(super) fn change_conversation(
        &mut self,
        conversation_id: &str,
        what: &'static str,
        change: impl FnOnce(&SessionStore, &str, i64) -> Result<bool, SessionError> + Send + 'static,
        then: impl FnOnce(&mut Self, &str, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let id = conversation_id.to_owned();
        let conversation = id.clone();
        self.with_database(
            move |db| {
                change(db, &conversation, when::unix_now())
                    .log_err("chat", what)
                    .unwrap_or(false)
            },
            move |this, changed, cx| {
                if changed {
                    then(this, &id, cx);
                    this.reload_row(&id, cx);
                    this.changed(cx);
                }
            },
            cx,
        );
    }

    /// Snoozes a conversation: `Some(0)` indefinitely, `Some(timestamp)` until
    /// that Unix second, or `None` to unsnooze.
    pub fn snooze_conversation(
        &mut self,
        conversation_id: &str,
        until: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        self.change_conversation(
            conversation_id,
            "snooze the conversation",
            move |db, id, now| db.set_snoozed(id, until, now),
            |_, _, _| {},
            cx,
        );
    }

    /// Archives or unarchives a conversation without discarding its history
    /// or provider associations.
    pub fn archive_conversation(
        &mut self,
        conversation_id: &str,
        archived: bool,
        cx: &mut Context<Self>,
    ) {
        if archived {
            self.stop_for_removal(conversation_id, cx);
        }
        self.change_conversation(
            conversation_id,
            "archive the conversation",
            move |db, id, now| db.set_archived(id, archived, now),
            |_, _, _| {},
            cx,
        );
    }

    /// Acknowledges a completed execution the user has just viewed (by
    /// opening its row or focusing its tab): the done check clears until
    /// the next execution completes.
    pub fn acknowledge_completion(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        if let Some(live) = self.chats.live_mut(conversation_id)
            && let Some(execution) = &live.execution
            && execution.state == sessions::ExecutionState::Completed
            && live.seen_execution_id != Some(execution.id)
        {
            let seen = execution.id;
            live.seen_execution_id = Some(seen);
            let id = conversation_id.to_owned();
            self.db.write("remember the turn was seen", move |db| {
                db.mark_seen(&id, seen)
            });
            self.changed(cx);
        }
    }

    /// Stops the agent of a conversation that is being put away: nobody is
    /// left to watch it or answer it.
    pub(super) fn stop_for_removal(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        // A parent that is put away or loses its folder stops its children.
        self.cancel_delegations_of(conversation_id, cx);
        // Its message would never go out: it stays in the composer.
        if let Some(text) = self.chats.take_queued(conversation_id) {
            self.return_text(conversation_id, text, cx);
        }
        self.give_up_worktree(conversation_id, cx);
        self.chats.unstage(conversation_id);
        if self.turn_active(conversation_id) {
            self.interrupt(conversation_id, cx);
        } else {
            self.release_session(conversation_id, cx);
        }
    }

    /// Whether a conversation's agent works, waits on the user or left
    /// something running.
    pub(super) fn at_work(&self, conversation_id: &str) -> bool {
        self.turn_active(conversation_id)
            || self
                .chats
                .live(conversation_id)
                .is_some_and(|live| live.status != SessionLiveStatus::Idle || live.working())
    }

    /// What a tab keeps while it shows the conversation, which stays loaded
    /// for that long.
    pub fn watch(&mut self, conversation_id: &str) -> Arc<Watched> {
        let chat = self.chats.entry(conversation_id);
        if let Some(watched) = chat.watched.upgrade() {
            return watched;
        }
        let watched = Arc::new(Watched);
        chat.watched = Arc::downgrade(&watched);
        watched
    }

    /// The user writes a message: has the session ready by the time it is
    /// sent.
    pub fn warm_session(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let chat = self.chats.entry(conversation_id);
        chat.used = Some(Instant::now());
        chat.rested = false;
        let staged_elsewhere = chat
            .staged
            .as_ref()
            .is_some_and(|staged| staged.provider.is_some());
        if staged_elsewhere || chat.warmed || self.lost_folder(conversation_id).is_some() {
            return;
        }
        let Some(target) = self.send_target(conversation_id) else {
            return;
        };
        self.chats.entry(conversation_id).warmed = true;
        let (session, folder, setup) = (target.session, target.folder, target.setup);
        self.provider_call(
            target.harness,
            move |harness| {
                harness.attach(&session, &folder, &setup)?;
                harness.warm(&session)
            },
            // Sending the message runs into the same, and says so then.
            |_, warmed, _| {
                warmed.log_err("chat", "get the session ready");
            },
            cx,
        );
    }

    /// Lets go of what conversations that nothing happened in for a while
    /// hold: their session's process, and what was loaded of those no tab
    /// shows.
    pub(super) fn rest_idle(&mut self, cx: &mut Context<Self>) {
        /// How long a conversation is left as it is.
        const REST_AFTER: Duration = Duration::from_secs(10 * 60);
        for id in self.chats.idle_for(REST_AFTER) {
            if self.at_work(&id) {
                continue;
            }
            let chat = self.chats.entry(&id);
            if !std::mem::replace(&mut chat.rested, true) {
                chat.warmed = false;
                if let Some(target) = self.send_target(&id) {
                    let session = target.session;
                    self.provider_call(
                        target.harness,
                        move |harness| {
                            harness.rest(&session);
                            Ok(())
                        },
                        |_, _, _| {},
                        cx,
                    );
                }
            }
            self.unload(&id);
        }
    }

    /// Forgets what was loaded of an idle conversation, unless a tab shows
    /// it or something is under way in it. Opening it reads it again.
    fn unload(&mut self, id: &str) {
        let in_use = self.chats.get(id).is_some_and(Chat::in_use);
        if !in_use && !self.at_work(id) {
            self.chats.forget(id);
        }
    }

    /// A window shows the project again. Another one may have changed its
    /// chats meanwhile, so what nothing goes on in is read again.
    pub(crate) fn come_back(&mut self, cx: &mut Context<Self>) {
        self.reload_lists(cx);
        let loaded: Vec<String> = self
            .chats
            .lives()
            .map(|live| live.conversation_id.clone())
            .collect();
        for id in loaded {
            self.unload(&id);
        }
    }

    /// Lets the provider free what an idle conversation's session holds.
    /// The next message starts it again.
    pub fn release_session(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        if self.at_work(conversation_id) {
            return;
        }
        if let Some(chat) = self.chats.get_mut(conversation_id) {
            chat.warmed = false;
        }
        let Some(target) = self.send_target(conversation_id) else {
            return;
        };
        let session = target.session;
        self.provider_call(
            target.harness,
            move |harness| {
                harness.release(&session);
                Ok(())
            },
            |_, _, _| {},
            cx,
        );
    }

    /// Marks a conversation done (work accepted) or not done. Done keeps
    /// the conversation and its history; it is undoable and distinct from
    /// archiving or trashing.
    pub fn set_done_conversation(
        &mut self,
        conversation_id: &str,
        done: bool,
        cx: &mut Context<Self>,
    ) {
        self.change_conversation(
            conversation_id,
            "mark the conversation done",
            move |db, id, now| db.set_done(id, done, now),
            |_, _, _| {},
            cx,
        );
    }

    /// Moves an openAE conversation to trash. Provider-native sessions are never
    /// touched.
    pub fn soft_delete_conversation(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        self.stop_for_removal(conversation_id, cx);
        self.change_conversation(
            conversation_id,
            "move the conversation to the trash",
            |db, id, now| db.soft_delete_conversation(id, now),
            |this, id, cx| {
                if !this.turn_active(id) {
                    this.chats.take_live(id);
                }
                let mut title = String::new();
                if let Some(row) = this.row_mut(id) {
                    row.record.deleted_at = Some(when::unix_now());
                    title.clone_from(&row.record.title);
                }
                this.put_away(id, PutAway::Trashed { title }, cx);
            },
            cx,
        );
    }

    /// Restores a conversation from trash, and its tab when it is to
    /// `reopen`.
    pub fn restore_conversation(
        &mut self,
        conversation_id: &str,
        reopen: bool,
        cx: &mut Context<Self>,
    ) {
        self.change_conversation(
            conversation_id,
            "restore the conversation",
            |db, id, now| db.restore_conversation(id, now),
            move |this, id, cx| {
                if let Some(row) = this.row_mut(id) {
                    row.record.deleted_at = None;
                }
                crate::chat::unsent_projects::refresh(&this.db, cx);
                if reopen {
                    this.open_conversation(id, cx);
                }
            },
            cx,
        );
    }

    /// Permanently deletes an openAE conversation and its rows from the local
    /// database. This never deletes anything on a provider, so a native
    /// session can reappear through discovery afterwards.
    pub fn purge_conversation(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        self.stop_for_removal(conversation_id, cx);
        self.change_conversation(
            conversation_id,
            "delete the conversation",
            |db, id, _| db.purge_conversation(id),
            |this, id, cx| {
                crate::chat::drafts::take(id, cx);
                this.drop_row(id);
                this.put_away(id, PutAway::Gone, cx);
                // Its sessions belong to no conversation now.
                this.reload_lists(cx);
                this.db.clear_away();
            },
            cx,
        );
    }
}
