//! Reconciling a conversation with its active provider's transcript.
//!
//! OpenCode (and other providers) can have their sessions driven by more than
//! one client. openAE keeps a canonical copy in SQLite, so it merges the
//! provider's chronological transcript into that copy instead of trusting a
//! one-shot import: known rows keep their ids and metadata, provider entries
//! that openAE has never seen are inserted in provider order, and rows whose
//! provider content was refined (a streaming reply, a finished tool) are
//! refreshed in place. Provider-stable keys make the merge idempotent across
//! reconnects and restarts.

use std::collections::HashMap;

use agent::TranscriptItem;
use agent::events::TranscriptEntry;
use sessions::{MessageKind, OrderedMessage};

use super::helpers::entry_from_canonical;
use super::*;

impl ChatStore {
    /// Fetches the active provider's complete transcript and reconciles it
    /// with the conversation's canonical history.
    ///
    /// Concurrent requests for one conversation are coalesced: while one
    /// fetch is in flight another request means "fetch again when it lands".
    pub(super) fn request_transcript_sync(
        &mut self,
        conversation_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.live.get(conversation_id) else {
            return;
        };
        let kind = live.harness;
        // OpenCode is a shared local server other clients can drive; keep
        // event-triggered reconciliation there. Other providers reconcile on
        // open/attach without paying a full transcript read every turn.
        if kind != HarnessKind::OpenCode {
            return;
        }
        let Some(native) = live.native_session_id.clone() else {
            return;
        };
        let Some(harness) = self.harness_for(kind) else {
            return;
        };
        if !self.syncing.insert(conversation_id.to_owned()) {
            self.sync_again.insert(conversation_id.to_owned());
            return;
        }
        let id = conversation_id.to_owned();
        let session = SessionRef {
            provider_session_id: native.clone(),
        };
        self.provider_call(
            harness,
            move |harness| harness.transcript_items(&session),
            move |this, read, cx| {
                this.syncing.remove(&id);
                // Checks that the conversation still runs on that session.
                this.apply_provider_transcript(&id, kind, &native, read, cx);
                if this.sync_again.remove(&id) {
                    this.request_transcript_sync(&id, cx);
                }
            },
            cx,
        );
    }

    /// Applies one provider transcript fetch: merges it into canonical history
    /// and rebuilds the live transcript tail when anything changed.
    pub(super) fn apply_provider_transcript(
        &mut self,
        conversation_id: &str,
        kind: HarnessKind,
        native_session_id: &str,
        read: Result<Vec<TranscriptItem>, HarnessError>,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.live.get(conversation_id) else {
            return;
        };
        if live.harness != kind || live.native_session_id.as_deref() != Some(native_session_id) {
            return;
        }
        // Only OpenCode is a shared server other clients drive. For the
        // other providers keep their old behavior: seed an empty imported
        // transcript, never rewrite existing history from their replay.
        if kind != HarnessKind::OpenCode && !live.entries.is_empty() {
            return;
        }
        let items = match read {
            Ok(items) => items,
            Err(error) => {
                if live.entries.is_empty() {
                    self.report(
                        conversation_id,
                        "Couldn't load the conversation history",
                        error,
                        cx,
                    );
                }
                return;
            }
        };
        let messages = self
            .sessions_db
            .messages(conversation_id, None)
            .unwrap_or_default();
        let boundary = self.provider_segment_boundary(conversation_id, kind, native_session_id);
        let now = when::unix_now();
        let Some(plan) = plan_provider_sync(&messages, kind.id(), boundary, &items, now) else {
            return;
        };
        if !plan.changed {
            return;
        }
        if self
            .sessions_db
            .replace_ordered_messages(conversation_id, &plan.ordered)
            .log_err("chat", "store the provider's history")
            .is_none()
        {
            return;
        }
        self.reload_live_entries_from_db(conversation_id);
        self.reload_lists();
        self.changed(cx);
        self.transcript_changed(conversation_id, cx);
    }

    /// The sequence number after which the active provider session's messages
    /// begin: the last completed handoff into this exact native session, if
    /// any. Earlier rows belong to earlier providers or earlier sessions and
    /// stay fixed in history.
    pub(super) fn provider_segment_boundary(
        &self,
        conversation_id: &str,
        kind: HarnessKind,
        native_session_id: &str,
    ) -> i64 {
        let Ok(Some(handoff)) = self.sessions_db.latest_handoff(conversation_id) else {
            return 0;
        };
        if handoff.state == HandoffState::Completed
            && handoff.to_provider == kind.id()
            && handoff.to_native_session_id.as_deref() == Some(native_session_id)
        {
            handoff.context_to_seq.max(0)
        } else {
            0
        }
    }

    /// Replaces the live entries with the newest canonical page (keeping as
    /// many loaded pages as before). What only the live transcript has, such
    /// as reasoning or a tool still running, keeps its place.
    pub(super) fn reload_live_entries_from_db(&mut self, conversation_id: &str) {
        let loaded = self
            .live
            .get(conversation_id)
            .map(|live| {
                live.persisted
                    .iter()
                    .filter(|id| id.is_some())
                    .count()
                    .max(HISTORY_PAGE)
            })
            .unwrap_or(HISTORY_PAGE);
        let messages = self
            .sessions_db
            .messages_tail(conversation_id, loaded)
            .unwrap_or_default();
        let Some(live) = self.live.get_mut(conversation_id) else {
            return;
        };
        let live_only = take_live_only(live);
        live.oldest_seq = messages.first().map(|message| message.seq);
        live.has_older =
            messages.len() == loaded && messages.first().is_some_and(|message| message.seq > 1);
        for message in &messages {
            if let Some(entry) = entry_from_canonical(message) {
                live.entries.push(entry);
                live.persisted.push(Some(message.id));
            }
        }
        restore_live_only(live, live_only);
    }
}

/// Entries that are not stored, each with the stored row it follows.
type LiveOnly = Vec<(Option<i64>, TranscriptEntry)>;

/// Empties the transcript, handing back what only it had.
fn take_live_only(live: &mut LiveSession) -> LiveOnly {
    let mut after = None;
    let mut kept = Vec::new();
    let persisted = std::mem::take(&mut live.persisted);
    let entries = std::mem::take(&mut live.entries);
    let ids = persisted.into_iter().chain(std::iter::repeat(None));
    for (entry, id) in entries.into_iter().zip(ids) {
        match id {
            Some(id) => after = Some(id),
            None => kept.push((after, entry)),
        }
    }
    kept
}

/// Puts live-only entries back behind the rows they followed, leaving out
/// those the stored history has meanwhile caught up with.
fn restore_live_only(live: &mut LiveSession, kept: LiveOnly) {
    let mut slot = 0;
    let mut last = None;
    for (after, entry) in kept {
        let stored = live.entries.iter().any(|known| match (known, &entry) {
            (TranscriptEntry::Tool { id: known, .. }, TranscriptEntry::Tool { id, .. }) => {
                known == id
            }
            (TranscriptEntry::Reasoning { .. }, _) => false,
            (known, entry) => known == entry,
        });
        if stored {
            continue;
        }
        // Behind its row, or behind the live entry put there just before.
        if after != last || slot == 0 {
            let row = after.and_then(|id| live.persisted.iter().position(|row| *row == Some(id)));
            slot = match (row, after) {
                (Some(row), _) => row + 1,
                (None, None) => 0,
                // Its row is gone or on an older page.
                (None, Some(_)) => continue,
            };
            last = after;
        }
        live.entries.insert(slot, entry);
        live.persisted.insert(slot, None);
        slot += 1;
    }
}

struct ProviderSyncPlan {
    ordered: Vec<OrderedMessage>,
    changed: bool,
}

struct SyncMatch {
    row: usize,
    refresh: bool,
}

/// Computes the canonical-history update that brings `messages` in line with
/// the provider transcript items (persistable entries only; reasoning stays
/// out of canonical history).
fn plan_provider_sync(
    messages: &[CanonicalMessage],
    provider_id: &str,
    boundary: i64,
    items: &[TranscriptItem],
    now: i64,
) -> Option<ProviderSyncPlan> {
    let entries: Vec<&TranscriptItem> = items
        .iter()
        .filter(|item| item.complete && !matches!(item.entry, TranscriptEntry::Reasoning { .. }))
        .collect();
    if entries.is_empty() {
        return None;
    }

    let eligible: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| {
            message.provider_id.as_deref() == Some(provider_id)
                || (message.provider_id.is_none() && message.seq > boundary)
        })
        .map(|(index, _)| index)
        .collect();

    let mut matches: Vec<Option<SyncMatch>> = entries.iter().map(|_| None).collect();
    let mut used = vec![false; messages.len()];

    // 1. Provider keys are authoritative when both sides have one.
    let mut key_map: HashMap<&str, usize> = HashMap::new();
    for &row in &eligible {
        if let Some(key) = messages[row].provider_key.as_deref() {
            key_map.entry(key).or_insert(row);
        }
    }
    for (item_index, item) in entries.iter().enumerate() {
        let Some(key) = item.key.as_deref() else {
            continue;
        };
        let Some(&row) = key_map.get(key) else {
            continue;
        };
        if used[row] {
            continue;
        }
        used[row] = true;
        matches[item_index] = Some(SyncMatch {
            row,
            refresh: !content_matches(&messages[row], &item.entry),
        });
    }

    // 2. Unkeyed rows (openAE's own sends and live entries) match by content in
    // order; the earliest still-unmatched row wins so repeated texts align.
    for (item_index, item) in entries.iter().enumerate() {
        if matches[item_index].is_some() {
            continue;
        }
        for &row in &eligible {
            if used[row] {
                continue;
            }
            let message = &messages[row];
            if item.key.is_some()
                && message.provider_key.is_some()
                && message.provider_key.as_deref() != item.key.as_deref()
            {
                continue;
            }
            if row_matches_entry(message, &item.entry) {
                used[row] = true;
                matches[item_index] = Some(SyncMatch {
                    row,
                    refresh: !content_matches(message, &item.entry),
                });
                break;
            }
        }
    }

    // Where does the current segment start? Provider items matched to rows
    // before the segment belong to earlier history of this provider session
    // (for example a session reused after a round-trip handoff).
    let last_pre_match = matches
        .iter()
        .enumerate()
        .filter_map(|(item_index, found)| {
            let found = found.as_ref()?;
            (messages[found.row].seq <= boundary).then_some(item_index)
        })
        .max();

    let mut match_by_row: HashMap<usize, (usize, bool)> = HashMap::new();
    for (item_index, found) in matches.iter().enumerate() {
        if let Some(found) = found {
            match_by_row.insert(found.row, (item_index, found.refresh));
        }
    }

    let mut ordered: Vec<OrderedMessage> = Vec::with_capacity(messages.len() + entries.len());
    let mut changed = false;
    let mut emitted_rows = vec![false; messages.len()];

    // History before this provider segment stays in its existing order.
    for (row_index, message) in messages.iter().enumerate() {
        if message.seq > boundary {
            continue;
        }
        let (provider_key, refresh) = match match_by_row.get(&row_index) {
            Some(&(item_index, refresh)) => {
                let item = entries[item_index];
                let key = item.key.clone().or_else(|| message.provider_key.clone());
                let refresh = refresh.then(|| {
                    new_message_for_entry(&item.entry, provider_id, item.key.clone(), now)
                });
                (key, refresh)
            }
            None => (message.provider_key.clone(), None),
        };
        if provider_key != message.provider_key || refresh.is_some() {
            changed = true;
        }
        emitted_rows[row_index] = true;
        ordered.push(OrderedMessage::Existing {
            id: message.id,
            provider_key,
            refresh,
        });
    }

    // Current segment: provider entries in provider order, interleaving
    // matched existing rows and new provider rows.
    for (item_index, item) in entries.iter().enumerate() {
        if let Some(found) = &matches[item_index] {
            let row = &messages[found.row];
            if row.seq <= boundary {
                continue;
            }
            let provider_key = item.key.clone().or_else(|| row.provider_key.clone());
            let refresh = found
                .refresh
                .then(|| new_message_for_entry(&item.entry, provider_id, item.key.clone(), now));
            if provider_key != row.provider_key || refresh.is_some() {
                changed = true;
            }
            emitted_rows[found.row] = true;
            ordered.push(OrderedMessage::Existing {
                id: row.id,
                provider_key,
                refresh,
            });
        } else if last_pre_match.is_some_and(|pre| item_index < pre) {
            // An entry from earlier history of a reused native session that
            // is missing in openAE's pre-segment history: leave history intact.
        } else {
            changed = true;
            ordered.push(OrderedMessage::New(new_message_for_entry(
                &item.entry,
                provider_id,
                item.key.clone(),
                now,
            )));
        }
    }

    // Local rows not (yet) present in the provider transcript stay after the
    // provider-ordered entries of this segment.
    for (row_index, message) in messages.iter().enumerate() {
        if message.seq <= boundary || emitted_rows[row_index] || used[row_index] {
            continue;
        }
        ordered.push(OrderedMessage::Existing {
            id: message.id,
            provider_key: message.provider_key.clone(),
            refresh: None,
        });
    }

    // Detect reorders and length changes.
    if !changed {
        if ordered.len() != messages.len() {
            changed = true;
        } else {
            for (slot, item) in ordered.iter().enumerate() {
                match item {
                    OrderedMessage::Existing { id, .. } if *id == messages[slot].id => {}
                    _ => {
                        changed = true;
                        break;
                    }
                }
            }
        }
    }

    Some(ProviderSyncPlan { ordered, changed })
}

fn new_message_for_entry(
    entry: &TranscriptEntry,
    provider_id: &str,
    key: Option<String>,
    now: i64,
) -> NewMessage {
    let message = match entry {
        TranscriptEntry::User { text } => {
            NewMessage::user(text.clone(), Some(provider_id.to_owned()), now)
        }
        TranscriptEntry::AssistantText { text } => {
            NewMessage::assistant(text.clone(), Some(provider_id.to_owned()), now)
        }
        TranscriptEntry::Tool {
            id,
            name,
            ok,
            summary,
        } => NewMessage::tool(
            name.clone(),
            *ok,
            summary.clone(),
            (!id.is_empty()).then(|| id.clone()),
            Some(provider_id.to_owned()),
            now,
        ),
        TranscriptEntry::Reasoning { .. } => {
            NewMessage::assistant(String::new(), Some(provider_id.to_owned()), now)
        }
    };
    message.with_provider_key(key)
}

/// Whether a canonical row and a provider entry describe the same item.
fn row_matches_entry(row: &CanonicalMessage, entry: &TranscriptEntry) -> bool {
    match (row.kind, entry) {
        (MessageKind::User, TranscriptEntry::User { text }) => user_text_matches(&row.text, text),
        (MessageKind::Assistant, TranscriptEntry::AssistantText { text }) => {
            row.text.trim() == text.trim()
        }
        (
            MessageKind::Tool,
            TranscriptEntry::Tool {
                id, name, summary, ..
            },
        ) => {
            if !id.is_empty() && row.tool_ref.as_deref() == Some(id.as_str()) {
                true
            } else {
                row.tool_name.as_deref() == Some(name.as_str()) && row.text.trim() == summary.trim()
            }
        }
        _ => false,
    }
}

/// Whether a matched row's canonical content already equals the provider's
/// latest content. User messages keep their compact form even when the
/// provider holds a larger handoff package containing the same text.
fn content_matches(row: &CanonicalMessage, entry: &TranscriptEntry) -> bool {
    match (row.kind, entry) {
        (MessageKind::User, TranscriptEntry::User { text }) => user_text_matches(&row.text, text),
        (MessageKind::Assistant, TranscriptEntry::AssistantText { text }) => {
            row.text.trim() == text.trim()
        }
        (
            MessageKind::Tool,
            TranscriptEntry::Tool {
                name, ok, summary, ..
            },
        ) => {
            row.tool_name.as_deref() == Some(name.as_str())
                && row.text.trim() == summary.trim()
                && row.tool_ok == *ok
        }
        _ => false,
    }
}

/// User text equality, also recognizing openAE's handoff package prompt which
/// wraps the user's message after its `## New user message` marker.
fn user_text_matches(stored: &str, provider: &str) -> bool {
    let stored = stored.trim();
    let provider = provider.trim();
    if stored == provider {
        return true;
    }
    const MARKER: &str = "## New user message";
    if let Some(index) = provider.rfind(MARKER) {
        return provider[index + MARKER.len()..].trim() == stored;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use sessions::NewMessage;

    pub(super) fn row(
        id: i64,
        seq: i64,
        kind: MessageKind,
        text: &str,
        tool_ref: Option<&str>,
    ) -> CanonicalMessage {
        CanonicalMessage {
            id,
            conversation_id: "conv".to_owned(),
            seq,
            kind,
            text: text.to_owned(),
            tool_name: matches!(kind, MessageKind::Tool).then(|| "bash".to_owned()),
            tool_ok: matches!(kind, MessageKind::Tool).then_some(true),
            tool_ref: tool_ref.map(str::to_owned),
            provider_id: Some("opencode".to_owned()),
            provider_key: None,
            execution_id: None,
            handoff_id: None,
            created_at: seq,
        }
    }

    pub(super) fn item(key: &str, entry: TranscriptEntry) -> TranscriptItem {
        TranscriptItem {
            key: Some(key.to_owned()),
            entry,
            complete: true,
        }
    }

    pub(super) fn existing_ids(plan: &ProviderSyncPlan) -> Vec<i64> {
        plan.ordered
            .iter()
            .filter_map(|item| match item {
                OrderedMessage::Existing { id, .. } => Some(*id),
                OrderedMessage::New(_) => None,
            })
            .collect()
    }

    #[test]
    pub(super) fn provider_order_repairs_a_reversed_import_without_duplicating() {
        let messages = vec![
            row(1, 1, MessageKind::Assistant, "answer", None),
            row(2, 2, MessageKind::User, "question", None),
        ];
        let items = vec![
            item(
                "m1:user",
                TranscriptEntry::User {
                    text: "question".into(),
                },
            ),
            item(
                "m1:part:0",
                TranscriptEntry::AssistantText {
                    text: "answer".into(),
                },
            ),
        ];
        let plan = plan_provider_sync(&messages, "opencode", 0, &items, 10).expect("plan");
        assert!(plan.changed);
        assert_eq!(existing_ids(&plan), vec![2, 1]);
        assert!(matches!(
            plan.ordered[0],
            OrderedMessage::Existing { id: 2, .. }
        ));
        // The user row now remembers its provider key.
        match &plan.ordered[0] {
            OrderedMessage::Existing { provider_key, .. } => {
                assert_eq!(provider_key.as_deref(), Some("m1:user"));
            }
            _ => panic!("expected existing user row"),
        }
    }

    #[test]
    pub(super) fn external_turns_are_inserted_after_local_history() {
        let messages = vec![
            row(1, 1, MessageKind::User, "hello", None),
            row(2, 2, MessageKind::Assistant, "hi", None),
        ];
        let items = vec![
            item(
                "m1:user",
                TranscriptEntry::User {
                    text: "hello".into(),
                },
            ),
            item(
                "m1:part:0",
                TranscriptEntry::AssistantText { text: "hi".into() },
            ),
            item(
                "m2:user",
                TranscriptEntry::User {
                    text: "from desktop".into(),
                },
            ),
            item(
                "m2:part:0",
                TranscriptEntry::AssistantText {
                    text: "sure".into(),
                },
            ),
        ];
        let plan = plan_provider_sync(&messages, "opencode", 0, &items, 10).expect("plan");
        assert!(plan.changed);
        let fresh: Vec<&str> = plan
            .ordered
            .iter()
            .filter_map(|item| match item {
                OrderedMessage::New(message) => Some(message.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(fresh, vec!["from desktop", "sure"]);
    }

    #[test]
    pub(super) fn provider_key_match_refreshes_a_finished_reply_in_place() {
        let mut old = row(1, 1, MessageKind::Assistant, "Hel", None);
        old.provider_key = Some("m1:part:0".to_owned());
        let messages = vec![old];
        let items = vec![item(
            "m1:part:0",
            TranscriptEntry::AssistantText {
                text: "Hello there".into(),
            },
        )];
        let plan = plan_provider_sync(&messages, "opencode", 0, &items, 10).expect("plan");
        assert!(plan.changed);
        match &plan.ordered[0] {
            OrderedMessage::Existing {
                id: 1,
                refresh: Some(refresh),
                ..
            } => {
                assert_eq!(refresh.text, "Hello there");
            }
            other => panic!("expected refreshed existing row, got {other:?}"),
        }
    }

    #[test]
    pub(super) fn handoff_package_matches_its_compact_user_message() {
        let mut user = row(1, 1, MessageKind::User, "continue please", None);
        user.provider_id = Some("opencode".to_owned());
        let busy = row(2, 2, MessageKind::User, "noise", None);
        let messages = vec![user, busy];
        let package = "You are continuing an openAE conversation...\n\n## New user message\n\ncontinue please";
        let items = vec![
            item(
                "m0:user",
                TranscriptEntry::User {
                    text: package.into(),
                },
            ),
            item(
                "m0:part:0",
                TranscriptEntry::AssistantText { text: "ok".into() },
            ),
            item(
                "m1:user",
                TranscriptEntry::User {
                    text: "noise".into(),
                },
            ),
        ];
        let plan = plan_provider_sync(&messages, "opencode", 0, &items, 10).expect("plan");
        // The handoff prompt must not become a second visible user message or
        // replace the compact stored text.
        let new_user = plan
            .ordered
            .iter()
            .filter(|item| matches!(item, OrderedMessage::New(message) if message.kind == MessageKind::User))
            .count();
        assert_eq!(new_user, 0);
        match &plan.ordered[0] {
            OrderedMessage::Existing {
                id,
                refresh,
                provider_key,
                ..
            } => {
                assert_eq!(*id, 1);
                assert!(refresh.is_none());
                assert_eq!(provider_key.as_deref(), Some("m0:user"));
            }
            other => panic!("expected compact user row first, got {other:?}"),
        }
    }

    #[test]
    pub(super) fn pre_segment_rows_stay_fixed_and_reused_session_history_is_not_duplicated() {
        // Conversation history: old OpenCode turn (seq 1) -> Claude (seq 2) ->
        // handoff back to the same OpenCode native session (boundary 2).
        let mut old_user = row(1, 1, MessageKind::User, "first", None);
        old_user.provider_key = Some("m0:user".to_owned());
        let mut claude = row(2, 2, MessageKind::User, "switch", None);
        claude.provider_id = Some("claude".to_owned());
        let mut new_user = row(3, 3, MessageKind::User, "back again", None);
        new_user.provider_key = Some("m1:user".to_owned());
        let messages = vec![old_user, claude, new_user];
        let items = vec![
            item(
                "m0:user",
                TranscriptEntry::User {
                    text: "first".into(),
                },
            ),
            item(
                "m1:user",
                TranscriptEntry::User {
                    text: "back again".into(),
                },
            ),
        ];
        let plan = plan_provider_sync(&messages, "opencode", 2, &items, 10).expect("plan");
        assert!(!plan.changed);
        assert!(
            !plan
                .ordered
                .iter()
                .any(|item| matches!(item, OrderedMessage::New(_)))
        );
        assert!(matches!(
            plan.ordered[0],
            OrderedMessage::Existing { id: 1, .. }
        ));
        assert!(matches!(
            plan.ordered[1],
            OrderedMessage::Existing { id: 2, .. }
        ));
        assert!(matches!(
            plan.ordered[2],
            OrderedMessage::Existing { id: 3, .. }
        ));
    }

    #[test]
    pub(super) fn tool_key_match_refreshes_a_finished_tool_row() {
        let mut running = row(1, 1, MessageKind::Tool, "", Some("call_1"));
        running.tool_ok = None;
        running.provider_key = Some("m1:part:1".to_owned());
        let items = vec![item(
            "m1:part:1",
            TranscriptEntry::Tool {
                id: "call_1".into(),
                name: "bash".into(),
                ok: Some(true),
                summary: "ok".into(),
            },
        )];
        let plan = plan_provider_sync(&[running], "opencode", 0, &items, 10).expect("plan");
        assert!(plan.changed);
        match &plan.ordered[0] {
            OrderedMessage::Existing {
                refresh: Some(refresh),
                ..
            } => {
                assert_eq!(refresh.tool_ok, Some(true));
                assert_eq!(refresh.text, "ok");
                assert_eq!(refresh.tool_ref.as_deref(), Some("call_1"));
            }
            other => panic!("expected refreshed tool row, got {other:?}"),
        }
    }

    #[test]
    pub(super) fn a_new_message_constructor_keeps_its_provider_key() {
        let message = NewMessage::user("hi", Some("opencode".into()), 1)
            .with_provider_key(Some("m:user".into()));
        assert_eq!(message.provider_key.as_deref(), Some("m:user"));
        let _ = HashSet::<i64>::new();
    }
}
