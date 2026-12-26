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
use host::steps::COMPACTION;
use sessions::{MessageKind, OrderedMessage, SessionError};

use super::helpers::{Page, move_lines, newest_page, push_stored};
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
        let Some(live) = self.chats.live(conversation_id) else {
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
        if !self.chats.entry(conversation_id).syncing.begin() {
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
                let again = this
                    .chats
                    .get_mut(&id)
                    .is_some_and(|chat| chat.syncing.end());
                // Checks that the conversation still runs on that session.
                this.apply_provider_transcript(&id, kind, &native, read, cx);
                if again {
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
        let Some(live) = self.chats.live(conversation_id) else {
            return;
        };
        if live.harness != kind || live.native_session_id.as_deref() != Some(native_session_id) {
            return;
        }
        if !live.takes_transcript() {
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
        // As many loaded pages stay loaded.
        let page = live
            .persisted
            .iter()
            .filter(|id| id.is_some())
            .count()
            .max(HISTORY_PAGE);
        let linked = self.link_activities(conversation_id, &items);
        if self.settle_activities(conversation_id, &items) || linked {
            self.transcript_changed(conversation_id, cx);
        }
        // What is said from now on is stored after this.
        let newest_id = self.db.new_id();
        let id = conversation_id.to_owned();
        let conversation = id.clone();
        let native = native_session_id.to_owned();
        self.with_database(
            move |db| {
                merge_provider_history(db, &conversation, kind, &native, &items, page)
                    .log_err("chat", "store the provider's history")
                    .flatten()
            },
            move |this, page, cx| {
                let Some(page) = page else {
                    return;
                };
                if let Some(live) = this.chats.live_mut(&id) {
                    show_history(live, page, newest_id);
                }
                this.reload_row(&id, cx);
                this.changed(cx);
                this.transcript_changed(&id, cx);
            },
            cx,
        );
    }
}

/// Merges a provider's transcript into the stored history. Returns the newest
/// `page` messages when that changed anything.
fn merge_provider_history(
    db: &SessionStore,
    conversation_id: &str,
    kind: HarnessKind,
    native_session_id: &str,
    items: &[TranscriptItem],
    page: usize,
) -> Result<Option<Page>, SessionError> {
    let messages = db.messages(conversation_id, None)?;
    // What comes before belongs to earlier providers or sessions, and stays as
    // it is.
    let boundary = db.moved_in_after(conversation_id, kind.id(), native_session_id)?;
    let now = when::unix_now();
    let Some(plan) =
        plan_provider_sync(&messages, kind.id(), boundary, items, now).filter(|plan| plan.changed)
    else {
        return Ok(None);
    };
    let messages = db.replace_ordered_messages(conversation_id, &plan.ordered)?;
    Ok(Some(newest_page(&messages, page)))
}

/// Replaces the live entries with the newest page of the stored history.
/// What that doesn't have keeps its place: what only the live transcript has,
/// such as reasoning or a tool still running, and messages stored since, whose
/// ids are above `newest_id`.
pub(super) fn show_history(live: &mut LiveSession, page: Page, newest_id: i64) {
    let before = live.entries.len();
    let kept = take_unread(live, newest_id);
    live.oldest_seq = page.messages.first().map(|message| message.seq);
    live.has_older = page.has_older;
    live.began = page.began;
    live.seams.clear();
    for message in &page.messages {
        push_stored(live, message);
    }
    put_back(live, kept);
    // They are about what happened lately, so they are found from the end.
    let now = live.entries.len();
    move_lines(live, |at| now.saturating_sub(before.saturating_sub(at)));
}

/// An entry that is not in the history that was read.
struct Unread {
    /// The stored row it follows.
    after: Option<i64>,
    /// Its own row, when it was stored since.
    row: Option<i64>,
    entry: TranscriptEntry,
}

/// Empties the transcript, handing back what the history doesn't have.
fn take_unread(live: &mut LiveSession, newest_id: i64) -> Vec<Unread> {
    let mut after = None;
    let mut kept = Vec::new();
    let persisted = std::mem::take(&mut live.persisted);
    let entries = std::mem::take(&mut live.entries);
    let ids = persisted.into_iter().chain(std::iter::repeat(None));
    for (entry, row) in entries.into_iter().zip(ids) {
        match row {
            Some(id) if id <= newest_id => after = Some(id),
            row => kept.push(Unread { after, row, entry }),
        }
    }
    kept
}

/// Puts such entries back behind the rows they followed, leaving out those the
/// stored history has meanwhile caught up with.
fn put_back(live: &mut LiveSession, kept: Vec<Unread>) {
    let mut slot = 0;
    let mut last = None;
    for Unread { after, row, entry } in kept {
        let caught_up = match row {
            Some(_) => live.persisted.contains(&row),
            None => live.entries.iter().any(|known| match (known, &entry) {
                (TranscriptEntry::Tool { id: known, .. }, TranscriptEntry::Tool { id, .. }) => {
                    known == id
                }
                (TranscriptEntry::Reasoning { .. }, _) => false,
                (known, entry) => known == entry,
            }),
        };
        if caught_up {
            continue;
        }
        // Behind its row, or behind the entry put there just before.
        if row.is_some() || after != last || slot == 0 {
            let place = after.and_then(|id| live.persisted.iter().position(|row| *row == Some(id)));
            slot = match (place, after) {
                // It was stored after everything that was read.
                _ if row.is_some() => live.entries.len(),
                (Some(place), _) => place + 1,
                (None, None) => 0,
                // Its row is gone or on an older page.
                (None, Some(_)) => continue,
            };
            last = after;
        }
        live.entries.insert(slot, entry);
        live.persisted.insert(slot, row);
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

    // 3. A reply that was cut off here, as openAE closed in the middle of it:
    // the provider may have kept a little more or less of it.
    for (item_index, item) in entries.iter().enumerate() {
        let TranscriptEntry::AssistantText { text } = &item.entry else {
            continue;
        };
        if matches[item_index].is_some() {
            continue;
        }
        let cut_off = eligible.iter().copied().find(|&row| {
            let message = &messages[row];
            !used[row]
                && message.kind == MessageKind::Assistant
                && message.provider_key.is_none()
                && is_start_of_other(&message.text, text)
        });
        if let Some(row) = cut_off {
            used[row] = true;
            matches[item_index] = Some(SyncMatch { row, refresh: true });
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
                // What it started is shown with it by this time, so it is
                // when it was said, not when openAE heard of it.
                item.said_at_ms.map_or(now, |ms| ms / 1000),
            )));
        }
    }

    // Local rows not (yet) present in the provider transcript stay after the
    // provider-ordered entries of this segment.
    for (row_index, message) in messages.iter().enumerate() {
        if message.seq <= boundary || emitted_rows[row_index] || used[row_index] {
            continue;
        }
        // Where the session was compacted is something only openAE keeps: it
        // stays behind what it followed.
        let compacted = message.tool_name.as_deref() == Some(COMPACTION);
        let followed = row_index
            .checked_sub(1)
            .filter(|_| compacted)
            .and_then(|before| {
                let before = messages[before].id;
                ordered.iter().position(
                    |item| matches!(item, OrderedMessage::Existing { id, .. } if *id == before),
                )
            });
        ordered.insert(
            followed.map_or(ordered.len(), |at| at + 1),
            OrderedMessage::Existing {
                id: message.id,
                provider_key: message.provider_key.clone(),
                refresh: None,
            },
        );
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

/// Whether one of two texts goes on where the other stops.
fn is_start_of_other(one: &str, other: &str) -> bool {
    let (one, other) = (one.trim(), other.trim());
    !one.is_empty() && !other.is_empty() && (one.starts_with(other) || other.starts_with(one))
}

pub(super) fn new_message_for_entry(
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
pub(super) fn row_matches_entry(row: &CanonicalMessage, entry: &TranscriptEntry) -> bool {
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
            said_at_ms: None,
            work: None,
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
    }

    #[test]
    fn what_was_said_since_the_history_was_read_stays_at_its_end() {
        let user = |text: &str| TranscriptEntry::User { text: text.into() };
        let mut live = LiveSession::blank("conv".to_owned(), HarnessKind::OpenCode, PathBuf::new());
        live.entries = vec![user("one"), user("two"), user("two")];
        live.persisted = vec![Some(1), Some(8), Some(3)];
        // Read when 5 was the newest id. Row 8 was stored by the read itself.
        let history = [
            row(1, 1, MessageKind::User, "one", None),
            row(8, 2, MessageKind::User, "two", None),
        ];
        show_history(&mut live, newest_page(&history, HISTORY_PAGE), 5);
        assert_eq!(live.persisted, [Some(1), Some(8)]);

        live.entries.push(user("two"));
        live.persisted.push(Some(9));
        show_history(&mut live, newest_page(&history, HISTORY_PAGE), 5);
        assert_eq!(live.persisted, [Some(1), Some(8), Some(9)]);
        assert_eq!(live.entries, [user("one"), user("two"), user("two")]);
    }
}
