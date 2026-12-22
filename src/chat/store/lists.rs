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
        &self.conversations
    }

    /// How many conversations have an agent waiting for the user's answer.
    pub fn waiting_on_user(&self) -> usize {
        self.live
            .values()
            .filter(|live| !live.held.is_empty())
            .count()
    }

    /// Unlinked provider sessions discovered for this project.
    pub fn external_sessions(&self) -> &[DiscoveredSessionRecord] {
        &self.external_sessions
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
        self.sessions_db
            .set_session_filter(filter)
            .log_err("chat", "store the session filter");
        self.reload_lists();
        self.changed(cx);
    }

    /// Refreshes discovery for every provider, connecting the ones that are
    /// not connected yet.
    pub fn refresh_discovery(&mut self, cx: &mut Context<Self>) {
        for kind in HarnessKind::ALL {
            if !self.provider_enabled(kind) {
                continue;
            }
            if self.harnesses.contains_key(&kind) {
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
        if self.unsupported_discovery.contains(&kind) {
            return;
        }
        let Some(harness) = self.harness_for(kind) else {
            return;
        };
        if !self.refreshing.insert(kind) {
            self.refresh_again.insert(kind);
            return;
        }
        let root = self.root.clone();
        let project_root = self.project_root_string();
        let db = self.sessions_db.clone();
        self.provider_call(
            harness,
            move |harness| {
                let summaries = harness.list_sessions(&root)?;
                let inputs: Vec<DiscoveredSessionInput> = summaries
                    .iter()
                    .map(discovered_input_from_summary)
                    .collect();
                db.replace_discovered_sessions(&project_root, kind.id(), &inputs, when::unix_now())
                    .log_err("chat", "store discovered sessions");
                Ok(summaries)
            },
            move |this, read, cx| {
                this.refreshing.remove(&kind);
                this.refresh_count = this.refresh_count.wrapping_add(1);
                match read {
                    Ok(summaries) => {
                        let now = when::unix_now();
                        this.errors.remove(&kind);
                        for summary in &summaries {
                            this.absorb(summary, kind, now);
                        }
                        this.reload_lists();
                    }
                    Err(error) => {
                        this.errors.insert(kind, error.to_string().into());
                    }
                }
                this.changed(cx);
                if this.refresh_again.remove(&kind) {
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
        let Some(row) = self
            .conversations
            .iter()
            .find(|row| row.record.id == conversation_id)
        else {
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
        if is_meaningful_title(title)
            && title != record.title
            && self
                .sessions_db
                .auto_title_conversation(&conversation_id, title, now)
                .unwrap_or(false)
        {
            effective_title = title.to_owned();
        }
        let model = summary.model.as_ref().map(model_spec_from_ref);
        let known = participation.as_ref().is_some_and(|participation| {
            (model.is_none() || participation.model == model)
                && (summary.agent.is_none() || participation.agent == summary.agent)
        });
        if !known {
            self.sessions_db
                .update_participation_metadata(
                    &conversation_id,
                    kind.id(),
                    native,
                    summary.agent.as_deref(),
                    model.as_ref(),
                )
                .log_err("chat", "update the provider session");
        }
        if !active {
            return;
        }
        if model.is_some() && record.model != model {
            self.sessions_db
                .set_conversation_model(&conversation_id, model.as_ref(), now)
                .log_err("chat", "store the model");
        }
        if let Some(agent) = summary.agent.as_deref()
            && record.agent.as_deref() != Some(agent)
        {
            self.sessions_db
                .set_conversation_agent(&conversation_id, Some(agent), now)
                .log_err("chat", "store the permission mode");
        }
        if let Some(live) = self.live.get_mut(&conversation_id) {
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

    /// Re-reads the session list rows and external sessions from SQLite with
    /// a fixed handful of queries (no per-conversation fan-out).
    pub(super) fn reload_lists(&mut self) {
        let root = self.project_root_string();
        let Ok(records) = self.sessions_db.conversations_for_project(&root) else {
            return;
        };
        let participations = self
            .sessions_db
            .participations_for_project(&root)
            .log_err("chat", "read the participations")
            .unwrap_or_default();
        let executions = self
            .sessions_db
            .latest_executions_for_project(&root)
            .log_err("chat", "read the executions")
            .unwrap_or_default();
        let handoffs = self
            .sessions_db
            .latest_handoffs_for_project(&root)
            .log_err("chat", "read the handoffs")
            .unwrap_or_default();
        let mut participation_map: HashMap<String, Vec<ProviderParticipation>> = HashMap::new();
        for participation in participations {
            participation_map
                .entry(participation.conversation_id.clone())
                .or_default()
                .push(participation);
        }
        let execution_map: HashMap<String, ExecutionRecord> = executions
            .into_iter()
            .map(|execution| (execution.conversation_id.clone(), execution))
            .collect();
        let handoff_map: HashMap<String, HandoffRecord> = handoffs
            .into_iter()
            .map(|handoff| (handoff.conversation_id.clone(), handoff))
            .collect();
        let mut rows = Vec::with_capacity(records.len());
        let mut native_index = HashMap::new();
        let mut kinds = HashMap::new();
        for record in records {
            let parts = participation_map.remove(&record.id).unwrap_or_default();
            for participation in &parts {
                native_index.insert(
                    native_key(
                        HarnessKind::from_id(&participation.provider_id),
                        &participation.native_session_id,
                    ),
                    record.id.clone(),
                );
            }
            if let Some(native) = &record.active_native_session_id {
                native_index.insert(
                    native_key(HarnessKind::from_id(&record.active_provider), native),
                    record.id.clone(),
                );
            }
            if let Some(kind) = HarnessKind::from_id(&record.active_provider) {
                kinds.insert(record.id.clone(), kind);
            }
            rows.push(ConversationRow {
                execution: execution_map.get(&record.id).cloned(),
                handoff: handoff_map.get(&record.id).cloned(),
                participations: parts,
                record,
            });
        }
        self.native_index = native_index;
        self.kinds = kinds;
        self.conversations = rows;
        self.external_sessions = self
            .sessions_db
            .unlinked_discovered_sessions(&root)
            .log_err("chat", "read the discovered sessions")
            .unwrap_or_default();
    }
}
