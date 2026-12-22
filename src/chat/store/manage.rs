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
            if let Some(live) = self.live.get_mut(conversation_id) {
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
        if let Some(live) = self.live.get_mut(conversation_id)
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
        self.queued_sends.remove(conversation_id);
        self.pending_switches.remove(conversation_id);
        if self.turn_active(conversation_id) {
            self.interrupt(conversation_id, cx);
        } else {
            self.release_session(conversation_id, cx);
        }
    }

    /// Lets the provider free what an idle conversation's session holds.
    /// The next message starts it again.
    pub fn release_session(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        let busy = self.turn_active(conversation_id)
            || self.live.get(conversation_id).is_some_and(|live| {
                live.status != SessionLiveStatus::Idle
                    || live
                        .activities
                        .iter()
                        .any(|activity| activity.status.is_active())
            });
        if busy {
            return;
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
            if self.live.get(conversation_id).is_some_and(|live| {
                live.execution
                    .as_ref()
                    .is_none_or(|execution| !execution.state.is_active())
            }) {
                self.live.remove(conversation_id);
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
            self.live.remove(conversation_id);
            self.reload_lists();
            self.changed(cx);
        }
    }
}
