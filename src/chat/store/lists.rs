//! The session list: openAE's conversations and what the providers have.

use super::helpers::{
    discovered_input_from_summary, is_meaningful_title, model_ref_from_spec, model_spec_from_ref,
    native_key,
};
use super::*;

impl ChatStore {
    /// Every openAE conversation of this project, including archived, snoozed
    /// and trashed ones. The UI groups them.
    pub fn conversations(&self) -> &[ConversationRow] {
        &self.lists.conversations
    }

    /// How many conversations have an agent waiting for the user's answer.
    pub fn waiting_on_user(&self) -> usize {
        self.chats
            .lives()
            .filter(|live| !live.held.is_empty())
            .count()
    }

    /// Unlinked provider sessions discovered for this project.
    pub fn external_sessions(&self) -> &[DiscoveredSessionRecord] {
        &self.lists.external
    }

    /// Which session list filter is active.
    pub fn filter(&self) -> SessionFilter {
        self.filter
    }

    /// Switches and persists the session list filter. Provider discovery is
    /// triggered separately by the UI (selecting the filter or its refresh
    /// button), so restoring a persisted filter never connects providers by
    /// itself.
    pub fn set_session_filter(&mut self, filter: SessionFilter, cx: &mut Context<Self>) {
        if self.filter == filter {
            return;
        }
        self.filter = filter;
        self.db.write("store the session filter", move |db| {
            db.set_session_filter(filter)
        });
        self.reload_lists(cx);
        self.changed(cx);
    }

    /// Refreshes discovery for every provider, connecting the ones that are
    /// not connected yet.
    pub fn refresh_discovery(&mut self, cx: &mut Context<Self>) {
        for kind in HarnessKind::ALL {
            if !self.provider_enabled(kind) {
                continue;
            }
            if self.providers[kind].connected() {
                self.refresh_sessions(kind, cx);
            } else {
                self.ensure_provider_connected(kind, cx);
            }
        }
    }

    /// Reads one provider's session list again, stores it as discovery data
    /// and updates linked openAE conversations. On error the previous rows are
    /// kept. While one read is running, asking again means once more after it.
    pub fn refresh_sessions(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        if self.providers[kind].lacks_discovery() {
            return;
        }
        let Some(harness) = self.harness_for(kind) else {
            return;
        };
        if !self.providers[kind].refreshing.begin() {
            return;
        }
        let root = self.root.clone();
        let project_root = self.project_root_string();
        let db = self.db.clone();
        self.provider_call(
            harness,
            move |harness| {
                let summaries = harness.list_sessions(&root)?;
                let inputs: Vec<DiscoveredSessionInput> = summaries
                    .iter()
                    .map(discovered_input_from_summary)
                    .collect();
                let now = when::unix_now();
                db.write("store discovered sessions", move |db| {
                    db.replace_discovered_sessions(&project_root, kind.id(), &inputs, now)
                });
                Ok(summaries)
            },
            move |this, read, cx| {
                let again = this.providers[kind].refreshing.end();
                this.refresh_count = this.refresh_count.wrapping_add(1);
                match read {
                    Ok(summaries) => {
                        let now = when::unix_now();
                        this.providers[kind].error = None;
                        for summary in &summaries {
                            this.absorb(summary, kind, now);
                        }
                        this.reload_lists(cx);
                    }
                    Err(error) => {
                        this.providers[kind].error = Some(error.to_string().into());
                    }
                }
                this.changed(cx);
                if again {
                    this.refresh_sessions(kind, cx);
                }
            },
            cx,
        );
    }

    /// Applies a provider session summary to the linked openAE conversation, if
    /// any. Unlinked sessions live in discovery data instead.
    pub(super) fn absorb(&mut self, summary: &SessionSummary, kind: HarnessKind, now: i64) {
        let native = &summary.session.provider_session_id;
        // Read from the loaded rows: a provider lists every session it ever
        // had, and most belong to no conversation here.
        let Some(conversation_id) = self
            .native_index
            .get(&native_key(Some(kind), native))
            .cloned()
        else {
            return;
        };
        let Some(row) = self.row(&conversation_id) else {
            return;
        };
        let record = row.record.clone();
        let participation = row
            .participations
            .iter()
            .find(|participation| participation.provider_id == kind.id())
            .cloned();
        // The list is about one provider's session; another provider's
        // conversation state isn't its to change.
        let active = record.active_provider == kind.id();
        let title = summary.title.trim();
        let mut effective_title = record.title.clone();
        if is_meaningful_title(title) && title != record.title && !record.title_locked {
            effective_title = title.to_owned();
            let (id, title) = (conversation_id.clone(), effective_title.clone());
            self.db.write("store the conversation's title", move |db| {
                db.auto_title_conversation(&id, &title, now)
            });
        }
        let model = summary.model.as_ref().map(model_spec_from_ref);
        let known = participation.as_ref().is_some_and(|participation| {
            (model.is_none() || participation.model == model)
                && (summary.agent.is_none() || participation.agent == summary.agent)
        });
        if !known {
            let (id, native) = (conversation_id.clone(), native.clone());
            let (agent, model) = (summary.agent.clone(), model.clone());
            self.db.write("update the provider session", move |db| {
                db.update_participation_metadata(
                    &id,
                    kind.id(),
                    &native,
                    agent.as_deref(),
                    model.as_ref(),
                )
            });
        }
        if !active {
            return;
        }
        if model.is_some() && record.model != model {
            let (id, model) = (conversation_id.clone(), model.clone());
            self.db.write("store the model", move |db| {
                db.set_conversation_model(&id, model.as_ref(), now)
            });
        }
        if let Some(agent) = summary.agent.as_deref()
            && record.agent.as_deref() != Some(agent)
        {
            let (id, agent) = (conversation_id.clone(), agent.to_owned());
            self.db.write("store the permission mode", move |db| {
                db.set_conversation_agent(&id, Some(&agent), now)
            });
        }
        if let Some(live) = self.chats.live_mut(&conversation_id) {
            live.title = effective_title;
            if let Some(model) = &model {
                live.model = Some(model_ref_from_spec(model));
            }
            if let Some(agent) = &summary.agent {
                live.agent = Some(agent.clone());
            }
            live.usage = Usage {
                cost_usd: summary.cost_usd,
                tokens: summary.tokens,
            };
        }
    }

    /// Reads the session list again, after what was stored so far. Asked for
    /// while it is being read, it is read once more after that.
    pub(super) fn reload_lists(&mut self, cx: &mut Context<Self>) {
        if !self.reading_lists.begin() {
            return;
        }
        let root = self.project_root_string();
        self.with_database(
            move |db| Lists::read(db, &root),
            |this, lists, cx| {
                let again = this.reading_lists.end();
                if let Some(lists) = lists
                    && lists != this.lists
                {
                    this.show_lists(lists);
                    this.changed(cx);
                }
                if again {
                    this.reload_lists(cx);
                }
            },
            cx,
        );
    }

    /// Reads the session list right here, for a store that is only just made
    /// and those that are only in memory.
    pub(super) fn read_lists_now(&mut self) {
        if let Some(lists) = Lists::read(self.db.direct(), &self.project_root_string()) {
            self.show_lists(lists);
        }
    }

    /// Takes over the lists as they were read.
    pub(super) fn show_lists(&mut self, lists: Lists) {
        self.native_index = lists.native_index();
        self.lists = lists;
        // A session that was only just linked may not be among them yet.
        for live in self.chats.lives() {
            if let Some(native) = &live.native_session_id {
                self.native_index.insert(
                    native_key(Some(live.harness), native),
                    live.conversation_id.clone(),
                );
            }
        }
    }

    /// A conversation's row in the session list.
    pub(super) fn row(&self, conversation_id: &str) -> Option<&ConversationRow> {
        self.lists
            .conversations
            .iter()
            .find(|row| row.record.id == conversation_id)
    }

    /// Changes a conversation's row, ahead of reading the list again.
    pub(super) fn row_mut(&mut self, conversation_id: &str) -> Option<&mut ConversationRow> {
        self.lists
            .conversations
            .iter_mut()
            .find(|row| row.record.id == conversation_id)
    }
}

/// What the session list shows, as it is in the database.
#[derive(Default, PartialEq)]
pub(super) struct Lists {
    /// Every conversation of the project.
    pub(super) conversations: Vec<ConversationRow>,
    /// Provider sessions found for the project that belong to none of them.
    pub(super) external: Vec<DiscoveredSessionRecord>,
}

impl Lists {
    /// Reads them with a fixed handful of queries, however many
    /// conversations there are.
    pub(super) fn read(db: &SessionStore, root: &str) -> Option<Self> {
        let records = db
            .conversations_for_project(root)
            .log_err("chat", "read the conversations")?;
        let participations = db
            .participations_for_project(root)
            .log_err("chat", "read the participations")
            .unwrap_or_default();
        let mut participation_map: HashMap<String, Vec<ProviderParticipation>> = HashMap::new();
        for participation in participations {
            participation_map
                .entry(participation.conversation_id.clone())
                .or_default()
                .push(participation);
        }
        let mut executions: HashMap<String, ExecutionRecord> = db
            .latest_executions_for_project(root)
            .log_err("chat", "read the executions")
            .unwrap_or_default()
            .into_iter()
            .map(|execution| (execution.conversation_id.clone(), execution))
            .collect();
        let mut handoffs: HashMap<String, HandoffRecord> = db
            .latest_handoffs_for_project(root)
            .log_err("chat", "read the handoffs")
            .unwrap_or_default()
            .into_iter()
            .map(|handoff| (handoff.conversation_id.clone(), handoff))
            .collect();
        let never_sent = db
            .never_sent_for_project(root)
            .log_err("chat", "read which chats are unused")
            .unwrap_or_default();
        let conversations = records
            .into_iter()
            .map(|record| ConversationRow {
                execution: executions.remove(&record.id),
                handoff: handoffs.remove(&record.id),
                participations: participation_map.remove(&record.id).unwrap_or_default(),
                never_sent: never_sent.contains(&record.id),
                record,
            })
            .collect();
        let external = db
            .unlinked_discovered_sessions(root)
            .log_err("chat", "read the discovered sessions")
            .unwrap_or_default();
        Some(Self {
            conversations,
            external,
        })
    }

    /// Which conversation each provider session belongs to.
    fn native_index(&self) -> HashMap<String, String> {
        let mut index = HashMap::new();
        for row in &self.conversations {
            let used = row
                .participations
                .iter()
                .map(|part| (part.provider_id.as_str(), part.native_session_id.as_str()));
            let active = row
                .record
                .active_native_session_id
                .as_deref()
                .map(|native| (row.record.active_provider.as_str(), native));
            for (provider, native) in used.chain(active) {
                index.insert(
                    native_key(HarnessKind::from_id(provider), native),
                    row.record.id.clone(),
                );
            }
        }
        index
    }
}
