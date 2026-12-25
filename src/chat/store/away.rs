//! Catching up with what a provider did after openAE closed.
//!
//! openAE ends its agents when it closes, but not when it crashes or is
//! killed. `claude` then finishes what it is on: background work runs to its
//! end and gets its reply. When the chat is opened again, that is read from
//! the provider's history, put behind what is stored, and the work gets the
//! end it had. Nothing that is stored already is touched.

use agent::activity::ActivityStatus;
use agent::events::{Missed, TranscriptEntry, TranscriptItem};
use sessions::{MessageKind, SessionError};

use super::helpers::read_newest_page;
use super::sync::{new_message_for_entry, row_matches_entry, show_history};
use super::*;

/// How long to wait before looking again at a provider still at work.
const LOOK_AGAIN: Duration = Duration::from_secs(5);

/// How many of the newest messages are looked for in the history.
const KNOWN: usize = 50;

/// How far apart openAE and the provider may note the same message, seconds.
/// The same words further apart are said twice.
const SAME_SECONDS: i64 = 60;

/// What the looks so far found, while the provider is still at work.
#[derive(Default)]
struct Looked {
    /// The activities that show as running since.
    at_work: Vec<String>,
    /// When the newest reply was given, if that is what came last.
    replied_at: Option<i64>,
}

impl ChatStore {
    /// Adds what the conversation's provider did while openAE was closed, and
    /// keeps looking while it is still at it.
    pub(super) fn read_time_away(&mut self, conversation_id: &str, cx: &mut Context<Self>) {
        self.look_back(conversation_id, Looked::default(), cx);
    }

    fn look_back(&mut self, conversation_id: &str, before: Looked, cx: &mut Context<Self>) {
        let Some(target) = self.send_target(conversation_id) else {
            return;
        };
        let id = conversation_id.to_owned();
        let conversation = id.clone();
        self.with_database(
            move |db| {
                db.messages_tail(&conversation, 1)
                    .log_err("chat", "read the last message")
                    .and_then(|messages| messages.last().map(|message| message.created_at))
            },
            move |this, last, cx| {
                let Some(last) = last else {
                    return;
                };
                let session = target.session;
                let native = session.provider_session_id.clone();
                this.provider_call(
                    target.harness,
                    move |harness| harness.missed(&session, last * 1000),
                    move |this, missed, cx| {
                        let missed = missed
                            .log_err("chat", "read what the provider did meanwhile")
                            .flatten();
                        this.apply_time_away(&id, &native, missed, before, cx);
                    },
                    cx,
                );
            },
            cx,
        );
    }

    fn apply_time_away(
        &mut self,
        conversation_id: &str,
        native_session_id: &str,
        missed: Option<Missed>,
        before: Looked,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.chats.live_mut(conversation_id) else {
            return;
        };
        for activity in Arc::make_mut(&mut live.activities) {
            if before.at_work.contains(&activity.id) && activity.status.is_active() {
                activity.status = ActivityStatus::Interrupted;
            }
        }
        // Whoever goes on with the chat is told everything from here on.
        let resting = matches!(live.status, SessionLiveStatus::Idle)
            && live.native_session_id.as_deref() == Some(native_session_id);
        let Some(Missed {
            mut items,
            working_since_ms,
        }) = missed.filter(|_| resting)
        else {
            if !before.at_work.is_empty() {
                self.changed(cx);
                self.transcript_changed(conversation_id, cx);
            }
            return;
        };
        if working_since_ms.is_some() {
            // The rest comes in order once this is done.
            let done = items.iter().take_while(|item| item.complete).count();
            items.truncate(done);
        }
        let kind = live.harness;
        let page = live
            .persisted
            .iter()
            .filter(|id| id.is_some())
            .count()
            .max(HISTORY_PAGE);
        self.link_activities(conversation_id, &items);
        self.settle_activities(conversation_id, &items);
        let at_work = self.show_at_work(conversation_id, working_since_ms);
        self.changed(cx);
        self.transcript_changed(conversation_id, cx);

        let newest_id = self.db.new_id();
        let id = conversation_id.to_owned();
        let conversation = id.clone();
        self.with_database(
            move |db| {
                store_missed(db, &conversation, kind, &items, page)
                    .log_err("chat", "store what the provider did meanwhile")
                    .flatten()
            },
            move |this, messages, cx| {
                let mut replied_at = before.replied_at;
                if let (Some((messages, has_older)), Some(live)) =
                    (&messages, this.chats.live_mut(&id))
                {
                    show_history(live, messages, *has_older, newest_id);
                    replied_at = messages
                        .last()
                        .filter(|message| message.kind == MessageKind::Assistant)
                        .map(|message| message.created_at);
                }
                let finished = working_since_ms.is_none()
                    && replied_at.is_some_and(|at| this.finish_cut_off_turn(&id, at));
                if messages.is_some() || finished {
                    this.reload_row(&id, cx);
                    this.changed(cx);
                    this.transcript_changed(&id, cx);
                }
                if working_since_ms.is_some() {
                    let looked = Looked {
                        at_work,
                        replied_at,
                    };
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(LOOK_AGAIN).await;
                        this.update(cx, |this, cx| this.look_back(&id, looked, cx))
                            .ok();
                    })
                    .detach();
                }
            },
            cx,
        );
    }

    /// Shows the cut off work of a provider that is still at it as running.
    /// Only in memory: it ends out of openAE's reach. Returns which it is.
    fn show_at_work(&mut self, conversation_id: &str, since_ms: Option<i64>) -> Vec<String> {
        let (Some(live), Some(since_ms)) = (self.chats.live_mut(conversation_id), since_ms) else {
            return Vec::new();
        };
        let provider = live.harness.id();
        Arc::make_mut(&mut live.activities)
            .iter_mut()
            .filter(|activity| {
                activity.provider == provider
                    && activity.status == ActivityStatus::Interrupted
                    && activity
                        .started_at_ms
                        .is_some_and(|began| began >= since_ms)
            })
            .map(|activity| {
                activity.status = ActivityStatus::Running;
                activity.completed_at_ms = None;
                activity.id.clone()
            })
            .collect()
    }

    /// The turn openAE left in the middle was finished without it when a
    /// reply came last. Returns whether there was one.
    fn finish_cut_off_turn(&mut self, conversation_id: &str, replied_at: i64) -> bool {
        let Some(turn) = self
            .chats
            .live_mut(conversation_id)
            .and_then(|live| live.execution.as_mut())
            .filter(|turn| turn.state == ExecutionState::Interrupted)
            .filter(|turn| turn.error.as_deref() == Some(sessions::CLOSED_DURING_TURN))
        else {
            return false;
        };
        turn.state = ExecutionState::Completed;
        turn.error = None;
        turn.finished_at = Some(replied_at);
        let id = turn.id;
        self.db.write("store that a turn was finished", move |db| {
            db.finish_cut_off_execution(id, replied_at)
        });
        true
    }
}

/// Puts what the provider said and did since behind the stored history, and
/// gives calls that were still running their result. Returns the newest
/// `page` messages and whether older ones remain, when there was anything.
fn store_missed(
    db: &SessionStore,
    conversation_id: &str,
    kind: HarnessKind,
    items: &[TranscriptItem],
    page: usize,
) -> Result<Option<(Vec<CanonicalMessage>, bool)>, SessionError> {
    let known = db.messages_tail(conversation_id, KNOWN)?;
    let mut changed = false;
    // The history goes on behind the last thing that both have. Without one
    // there is no telling what is new.
    let mut last_known = None;
    for row in &known {
        let Some(at) = items.iter().rposition(|item| is_same(row, item)) else {
            continue;
        };
        last_known = last_known.max(Some(at));
        if let TranscriptEntry::Tool {
            ok: Some(ok),
            summary,
            ..
        } = &items[at].entry
            && row.tool_ok.is_none()
        {
            db.finish_tool_message(row.id, *ok, summary)?;
            changed = true;
        }
    }
    let Some(last_known) = last_known else {
        return Ok(None);
    };
    for item in &items[last_known + 1..] {
        if matches!(item.entry, TranscriptEntry::Reasoning { .. }) {
            continue;
        }
        let said_at = item
            .said_at_ms
            .map_or_else(when::unix_now, |ms| ms.div_euclid(1000));
        db.append_message(
            conversation_id,
            new_message_for_entry(&item.entry, kind.id(), None, said_at),
        )?;
        changed = true;
    }
    if !changed {
        return Ok(None);
    }
    read_newest_page(db, conversation_id, i64::MAX, page).map(Some)
}

/// Whether a stored message is this entry of the provider's history.
fn is_same(row: &CanonicalMessage, item: &TranscriptItem) -> bool {
    if let (MessageKind::Tool, TranscriptEntry::Tool { id, .. }) = (row.kind, &item.entry) {
        return row.tool_ref.as_ref() == Some(id);
    }
    row_matches_entry(row, &item.entry)
        && item
            .said_at_ms
            .is_none_or(|said| (said / 1000 - row.created_at).abs() <= SAME_SECONDS)
}
