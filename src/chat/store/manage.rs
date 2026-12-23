//! What the user does to a conversation as a whole: naming, putting away,
//! deleting.

use super::*;

impl ChatStore {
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
        let now = when::unix_now();
        if self
            .sessions_db
            .rename_conversation(conversation_id, trimmed, now)
            .unwrap_or(false)
        {
            if let Some(live) = self.chats.live_mut(conversation_id) {
                live.title = trimmed.to_owned();
            }
            self.reload_lists();
            self.changed(cx);
        }
    }

    /// Snoozes a conversation: `Some(0)` indefinitely, `Some(timestamp)` until
    /// that Unix second, or `None` to unsnooze.
    pub fn snooze_conversation(
        &mut self,
        conversation_id: &str,
        until: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let now = when::unix_now();
        if self
            .sessions_db
            .set_snoozed(conversation_id, until, now)
            .unwrap_or(false)
        {
            self.reload_lists();
            self.changed(cx);
        }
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
        let now = when::unix_now();
        if self
            .sessions_db
            .set_archived(conversation_id, archived, now)
            .unwrap_or(false)
        {
            self.reload_lists();
            self.changed(cx);
        }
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
            self.sessions_db
                .mark_seen(conversation_id, seen)
                .log_err("chat", "remember the turn was seen");
            self.changed(cx);
        }
    }

    /// Stops the agent of a conversation that is being put away: nobody is
    /// left to watch it or answer it.
    fn stop_for_removal(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        self.chats.take_queued(conversation_id);
        self.chats.unstage(conversation_id);
        if self.turn_active(conversation_id) {
            self.interrupt(conversation_id, cx);
        } else {
            self.release_session(conversation_id, cx);
        }
    }

    /// Whether a conversation's agent works, waits on the user or left
    /// something running.
    fn at_work(&self, conversation_id: &str) -> bool {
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
        if staged_elsewhere || chat.warmed {
            return;
        }
        let Some(target) = self.send_target(conversation_id) else {
            return;
        };
        self.chats.entry(conversation_id).warmed = true;
        let (session, setup) = (target.session, target.setup);
        self.provider_call(
            target.harness,
            move |harness| {
                harness.attach(&session, &setup)?;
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
            // Asks the database too, so only now.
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
    pub(crate) fn come_back(&mut self) {
        self.reload_lists();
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
        let now = when::unix_now();
        if self
            .sessions_db
            .set_done(conversation_id, done, now)
            .unwrap_or(false)
        {
            self.reload_lists();
            self.changed(cx);
        }
    }

    /// Moves an openAE conversation to trash. Provider-native sessions are never
    /// touched.
    pub fn soft_delete_conversation(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        self.stop_for_removal(conversation_id, cx);
        let now = when::unix_now();
        if self
            .sessions_db
            .soft_delete_conversation(conversation_id, now)
            .unwrap_or(false)
        {
            if self.chats.live(conversation_id).is_some_and(|live| {
                live.execution
                    .as_ref()
                    .is_none_or(|execution| !execution.state.is_active())
            }) {
                self.chats.take_live(conversation_id);
            }
            self.reload_lists();
            self.changed(cx);
        }
    }

    /// Restores a conversation from trash.
    pub fn restore_conversation(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let now = when::unix_now();
        if self
            .sessions_db
            .restore_conversation(conversation_id, now)
            .unwrap_or(false)
        {
            self.reload_lists();
            self.changed(cx);
        }
    }

    /// Permanently deletes an openAE conversation and its rows from the local
    /// database. This never deletes anything on a provider, so a native
    /// session can reappear through discovery afterwards.
    pub fn purge_conversation(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        self.stop_for_removal(conversation_id, cx);
        if self
            .sessions_db
            .purge_conversation(conversation_id)
            .unwrap_or(false)
        {
            self.chats.forget(conversation_id);
            self.reload_lists();
            self.changed(cx);
        }
    }
}
