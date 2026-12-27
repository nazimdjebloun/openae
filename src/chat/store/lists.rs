//! The session list: openAE's conversations and what the providers have.

use std::collections::BTreeSet;

use agent::titles;
use sessions::SessionError;

use super::helpers::{
    discovered_input_from_summary, is_meaningful_title, model_ref_from_spec, model_spec_from_ref,
    native_key, tokens_to_store,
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
            .filter(|live| {
                !self.is_delegated(&live.conversation_id)
                    && (!live.held.is_empty() || live.delegation_needs_input.is_some())
            })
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

    /// Switches the session list filter, and has the window keep it in the
    /// settings. Provider discovery is triggered separately by the UI
    /// (selecting the filter or its refresh button), so restoring a persisted
    /// filter never connects providers by itself.
    pub fn set_session_filter(&mut self, filter: SessionFilter, cx: &mut Context<Self>) {
        if self.filter == filter {
            return;
        }
        self.filter = filter;
        cx.emit(ChatEvent::FilterPicked(filter));
        self.changed(cx);
    }

    /// Refreshes discovery for every provider, connecting the ones that are
    /// not connected yet.
    pub fn refresh_discovery(&mut self, cx: &mut Context<Self>) {
        for kind in HarnessKind::ALL {
            if !self.provider_available(kind) {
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
        let project = self.project.clone();
        self.with_database(
            move |db| {
                db.folders(&project)
                    .log_err("chat", "read the project's folders")
                    .unwrap_or_default()
            },
            move |this, folders, cx| this.read_sessions(kind, harness, folders, cx),
            cx,
        );
    }

    /// Asks a provider for the sessions it has in `folders`.
    fn read_sessions(
        &mut self,
        kind: HarnessKind,
        harness: Arc<dyn Harness>,
        folders: Vec<(i64, PathBuf)>,
        cx: &mut Context<Self>,
    ) {
        let db = self.db.clone();
        self.provider_call(
            harness,
            move |harness| {
                let mut all = Vec::new();
                for (checkout, folder) in folders {
                    let summaries = harness.list_sessions(&folder)?;
                    let inputs: Vec<DiscoveredSessionInput> = summaries
                        .iter()
                        .map(discovered_input_from_summary)
                        .collect();
                    let now = when::unix_now();
                    db.write("store discovered sessions", move |db| {
                        db.replace_discovered_sessions(checkout, kind.id(), &inputs, now)
                    });
                    all.extend(summaries);
                }
                Ok(all)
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
                        this.note_usage(&summaries, kind);
                        // What was read before the turn ended may be older
                        // than the title the agent gave in it.
                        if !again {
                            this.give_titles(kind, cx);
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
        // Its own title may come back shortened.
        let ours = summary.title == titles::marked(&record.title);
        let title = titles::unmarked(&summary.title);
        let mut effective_title = record.title.clone();
        // What was only said in it is no better than the title it has.
        let better = summary.named || !is_meaningful_title(&record.title);
        if better
            && !ours
            && is_meaningful_title(title)
            && title != record.title
            && !record.title_locked
        {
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
                tokens_of_turn: false,
            };
        }
    }

    /// Keeps what a provider says its sessions used in all, for those openAE
    /// has a conversation in that no turn runs in.
    fn note_usage(&self, summaries: &[SessionSummary], kind: HarnessKind) {
        let totals: Vec<_> = summaries
            .iter()
            // Without a cost it tells nothing about usage.
            .filter(|summary| summary.cost_usd.is_some())
            .filter(|summary| {
                let native = &summary.session.provider_session_id;
                self.native_index
                    .get(&native_key(Some(kind), native))
                    .is_some_and(|id| !self.turn_active(id))
            })
            .map(|summary| {
                let total = SessionUsage {
                    cost_usd: summary.cost_usd,
                    tokens: tokens_to_store(&summary.tokens),
                };
                (summary.session.provider_session_id.clone(), total)
            })
            .collect();
        if !totals.is_empty() {
            self.db.write("store what sessions used", move |db| {
                db.note_usage(kind.id(), &totals)
            });
        }
    }

    /// Reads the whole session list again, after what was stored so far.
    /// Where only one conversation changed, [`Self::reload_row`] does.
    pub(super) fn reload_lists(&mut self, cx: &mut Context<Self>) {
        self.stale.all = true;
        self.read_stale(cx);
    }

    /// Reads one conversation's row again, after what was stored so far.
    pub(super) fn reload_row(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        self.stale.rows.insert(conversation_id.to_owned());
        self.read_stale(cx);
    }

    /// Reads what is out of date. What gets so while that runs is read after
    /// it, all at once.
    fn read_stale(&mut self, cx: &mut Context<Self>) {
        if self.stale.reading {
            return;
        }
        let rows = std::mem::take(&mut self.stale.rows);
        if std::mem::take(&mut self.stale.all) {
            let project = self.project.clone();
            self.stale.reading = true;
            self.with_database(
                move |db| Lists::read(db, project.as_str()),
                |this, lists, cx| {
                    if let Some(lists) = lists
                        && lists != this.lists
                    {
                        this.show_lists(lists);
                        this.changed(cx);
                    }
                    this.stale.reading = false;
                    this.read_stale(cx);
                },
                cx,
            );
        } else if !rows.is_empty() {
            self.stale.reading = true;
            self.with_database(
                move |db| {
                    rows.into_iter()
                        .filter_map(|id| {
                            let row = Lists::read_row(db, &id)
                                .log_err("chat", "read a row of the session list")?;
                            Some((id, row))
                        })
                        .collect::<Vec<_>>()
                },
                |this, rows, cx| {
                    let mut changed = false;
                    for (id, row) in rows {
                        changed |= this.show_row(&id, row);
                    }
                    if changed {
                        this.changed(cx);
                    }
                    this.stale.reading = false;
                    this.read_stale(cx);
                },
                cx,
            );
        }
    }

    /// Takes over a conversation's row as it was read; `None` when it is
    /// gone. Returns whether that changed anything.
    fn show_row(&mut self, id: &str, row: Option<ConversationRow>) -> bool {
        if self.row(id) == row.as_ref() {
            return false;
        }
        self.drop_row(id);
        if let Some(row) = row {
            for (provider, native) in sessions_of(&row) {
                let key = native_key(HarnessKind::from_id(provider), native);
                self.native_index.insert(key, id.to_owned());
            }
            // It may have been found on its provider before it had a row.
            let index = &self.native_index;
            self.lists.external.retain(|found| {
                let kind = HarnessKind::from_id(&found.provider_id);
                !index.contains_key(&native_key(kind, &found.native_session_id))
            });
            // The order they are read in, newest first.
            let when = |row: &ConversationRow| (row.record.last_activity_at, row.record.created_at);
            let rows = &mut self.lists.conversations;
            let place = rows.partition_point(|other| when(other) > when(&row));
            rows.insert(place, row);
        }
        true
    }

    /// Shows the session list right away, for a store that is only just made
    /// and those that are only in memory.
    pub(super) fn read_lists_now(&mut self) {
        if let Some(lists) = self.db.first_lists(self.project.as_str()) {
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
        self.refresh_all_delegated_views();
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

/// The provider sessions of a conversation, by their provider.
fn sessions_of(row: &ConversationRow) -> impl Iterator<Item = (&str, &str)> {
    let used = row
        .participations
        .iter()
        .map(|part| (part.provider_id.as_str(), part.native_session_id.as_str()));
    let active = row
        .record
        .active_native_session_id
        .as_deref()
        .map(|native| (row.record.active_provider.as_str(), native));
    used.chain(active)
}

/// What of the session list is out of date.
#[derive(Default)]
pub(super) struct Stale {
    /// Something of it is being read.
    reading: bool,
    /// All of it is.
    all: bool,
    /// The conversations whose row is.
    rows: BTreeSet<String>,
}

/// What the session list shows, as it is in the database.
#[derive(Default, PartialEq)]
pub(super) struct Lists {
    /// Every conversation of the project, delegated children included.
    pub(super) conversations: Vec<ConversationRow>,
    /// Every delegated sub-agent of the project, oldest first.
    pub(super) delegations: Vec<sessions::DelegationRecord>,
    /// Provider sessions found for the project that belong to none of them.
    pub(super) external: Vec<DiscoveredSessionRecord>,
}

impl Lists {
    /// Reads them with a fixed handful of queries, however many
    /// conversations there are.
    pub(super) fn read(db: &SessionStore, project: &str) -> Option<Self> {
        let records = db
            .conversations_for_project(project)
            .log_err("chat", "read the conversations")?;
        let participations = db
            .participations_for_project(project)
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
            .latest_executions_for_project(project)
            .log_err("chat", "read the executions")
            .unwrap_or_default()
            .into_iter()
            .map(|execution| (execution.conversation_id.clone(), execution))
            .collect();
        let mut handoffs: HashMap<String, HandoffRecord> = db
            .latest_handoffs_for_project(project)
            .log_err("chat", "read the handoffs")
            .unwrap_or_default()
            .into_iter()
            .map(|handoff| (handoff.conversation_id.clone(), handoff))
            .collect();
        let never_sent = db
            .never_sent_for_project(project)
            .log_err("chat", "read which chats are unused")
            .unwrap_or_default();
        let delegations = db
            .delegations_for_project(project)
            .log_err("chat", "read the delegated sub-agents")
            .unwrap_or_default();
        let delegated_children: std::collections::HashSet<&str> = delegations
            .iter()
            .map(|delegation| delegation.child_chat_id.as_str())
            .collect();
        let conversations = records
            .into_iter()
            .map(|mut record| {
                // The query computes this too; keeping it in step here covers
                // a row read between the two writes.
                record.delegated = delegated_children.contains(record.id.as_str());
                ConversationRow {
                    execution: executions.remove(&record.id),
                    handoff: handoffs.remove(&record.id),
                    participations: participation_map.remove(&record.id).unwrap_or_default(),
                    never_sent: never_sent.contains(&record.id),
                    record,
                }
            })
            .collect();
        let external = db
            .unlinked_discovered_sessions(project)
            .log_err("chat", "read the discovered sessions")
            .unwrap_or_default()
            .into_iter()
            .map(|mut found| {
                found.title = titles::unmarked(&found.title).to_owned();
                found
            })
            .collect();
        Some(Self {
            conversations,
            delegations,
            external,
        })
    }

    /// Reads the row of one conversation, `None` when it is gone.
    fn read_row(db: &SessionStore, id: &str) -> Result<Option<ConversationRow>, SessionError> {
        let Some(record) = db.conversation(id)? else {
            return Ok(None);
        };
        let mut handoff = db.latest_handoff(id)?;
        if let Some(handoff) = &mut handoff {
            // The list has no use for it, and leaves it out.
            handoff.summary.clear();
        }
        Ok(Some(ConversationRow {
            participations: db.participations(id)?,
            execution: db.latest_execution(id)?,
            handoff,
            never_sent: db.never_sent(id)?,
            record,
        }))
    }

    /// Which conversation each provider session belongs to.
    fn native_index(&self) -> HashMap<String, String> {
        let mut index = HashMap::new();
        for row in &self.conversations {
            for (provider, native) in sessions_of(row) {
                index.insert(
                    native_key(HarnessKind::from_id(provider), native),
                    row.record.id.clone(),
                );
            }
        }
        index
    }
}
