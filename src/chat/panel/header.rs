//! The tab's header, and the conversation as Markdown for its copy button.

use super::*;
use crate::ui::tokens;

/// The conversation as Markdown for the clipboard: user and assistant text
/// and tool outcomes. Reasoning text is intentionally left out.
pub(super) fn conversation_markdown(live: &LiveSession) -> String {
    let mut out = String::new();
    for entry in &live.entries {
        match entry {
            agent::events::TranscriptEntry::User { text } => {
                out.push_str("## User\n\n");
                out.push_str(text.trim());
                out.push_str("\n\n");
            }
            agent::events::TranscriptEntry::AssistantText { text } => {
                out.push_str("## Assistant\n\n");
                out.push_str(text.trim());
                out.push_str("\n\n");
            }
            agent::events::TranscriptEntry::Reasoning { .. } => {}
            agent::events::TranscriptEntry::Tool { name, .. }
                if name == host::steps::COMPACTION =>
            {
                out.push_str("- The agent's session was compacted here\n");
            }
            agent::events::TranscriptEntry::Tool {
                name, ok, summary, ..
            } => {
                // What it was about says it; the rest is what it printed.
                let (about, printed) = agent::asked::split_asked(summary);
                let summary = about.unwrap_or(printed);
                let state = match ok {
                    Some(true) => "done",
                    Some(false) => "failed",
                    None => "incomplete",
                };
                out.push_str(&format!("- `{name}` ({state})"));
                if !summary.trim().is_empty() {
                    out.push_str(": ");
                    out.push_str(&summary.split_whitespace().collect::<Vec<_>>().join(" "));
                }
                out.push('\n');
            }
        }
    }
    if !live.streaming_text.is_empty() {
        out.push_str("## Assistant\n\n");
        out.push_str(live.streaming_text.trim());
        out.push('\n');
    }
    out.trim().to_owned()
}

/// The tab's header: the session's name, its live state, the worktree it works
/// in, usage, and what is done with the conversation as a whole.
impl ChatPanel {
    pub(super) fn header(&self, snapshot: &PanelSnapshot, cx: &mut Context<Self>) -> Div {
        let status = header_status(snapshot, when::unix_now());
        let worktree = self.store.read(cx).worktree_of(&self.conversation_id);
        let usage_text = format_usage(&snapshot.usage);
        let usage_tip = usage_tooltip(&snapshot.usage);

        let activity = self.activity_button(snapshot, cx);
        let copy_store = self.store.clone();
        let copy_conversation = self.conversation_id.clone();
        let new_store = self.store.clone();

        // Its agent, mode and model are under the message box, where they are
        // picked. Where it works is said nowhere else.
        let place = worktree.map(|name| {
            let folder = self
                .store
                .read(cx)
                .folder_of(&self.conversation_id)
                .display()
                .to_string();
            h_flex()
                .id("chat-worktree")
                .flex_shrink(1.)
                .min_w_0()
                .max_w(tokens::chat::HEADER_TITLE)
                .gap(space::s1())
                .items_center()
                .text_size(text::xs())
                .text_color(color::text_secondary())
                .child(
                    Icon::new(Lucide::FolderGit2)
                        .size(size::icon_xs())
                        .flex_shrink_0(),
                )
                .child(div().min_w_0().truncate().child(name))
                .tooltip(move |window, cx| {
                    Tooltip::new(format!("Works in the worktree {folder}")).build(window, cx)
                })
        });
        let mut right = h_flex().flex_shrink_0().items_center();
        if let Some(usage) = usage_text {
            let tip = usage_tip;
            right = right.child(
                div()
                    .id("chat-usage")
                    .flex_shrink_0()
                    .pl(space::s2())
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(usage)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
            );
        }

        h_flex()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .h(size::chat_header())
            .flex_shrink_0()
            .justify_center()
            .border_b_1()
            .border_color(color::border_subtle())
            .child(
                h_flex()
                    .w_full()
                    .max_w(COLUMN_WIDTH)
                    .h_full()
                    .mx_auto()
                    .min_w_0()
                    .overflow_hidden()
                    .px(space::s4())
                    .gap(space::s2())
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(text::sm())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::text())
                            .child(snapshot.title.clone()),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap(space::s1())
                            .items_center()
                            .text_size(text::xs())
                            .child(glyph(
                                SharedString::from(format!("header-status-{}", status.mark.key())),
                                status.mark,
                                14.,
                                status.tint,
                            ))
                            .child(if status.moving {
                                ongoing(status.label, color::text_secondary())
                            } else {
                                div()
                                    .text_color(status.tint)
                                    .child(status.label)
                                    .into_any_element()
                            }),
                    )
                    .children(place)
                    .child(right)
                    .children(activity)
                    .when(snapshot.has_conversation, |bar| {
                        let store = copy_store.clone();
                        let conversation = copy_conversation.clone();
                        bar.child(ui::copy_button(
                            "chat-copy",
                            "Copy conversation",
                            move |cx| {
                                store
                                    .read(cx)
                                    .live(&conversation)
                                    .map(conversation_markdown)
                                    .unwrap_or_default()
                            },
                        ))
                    })
                    .children(self.done_button(snapshot, cx))
                    .child(
                        ui::icon_button("chat-new", Lucide::Plus, "New chat").on_click(
                            move |_, _, cx| {
                                new_store.update(cx, |store, cx| store.new_chat(cx));
                            },
                        ),
                    ),
            )
    }
}

impl ChatPanel {
    /// Marks the chat done, or takes that back. It is there once there is
    /// something to be done with and nothing is going on.
    fn done_button(
        &self,
        snapshot: &PanelSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let done = snapshot.filed == Some(FiledAs::Done);
        let over = snapshot
            .execution
            .as_ref()
            .is_some_and(|execution| !execution.state.is_active());
        if !done && !over {
            return None;
        }
        let tip = if done { "Mark not done" } else { "Mark done" };
        Some(
            ui::icon_button("chat-done", Lucide::CircleCheck, tip)
                .selected(done)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |store, cx| {
                        store.set_done_conversation(&this.conversation_id, !done, cx);
                    });
                })),
        )
    }
}

pub(super) struct HeaderStatus {
    pub(super) label: String,
    pub(super) tint: Rgba,
    pub(super) mark: Glyph,
    /// Whether it is something going on, whose words move.
    pub(super) moving: bool,
}

impl HeaderStatus {
    fn new(label: impl Into<String>, mark: Glyph, tint: Rgba) -> Self {
        Self {
            label: label.into(),
            tint,
            mark,
            moving: false,
        }
    }

    fn moving(self) -> Self {
        Self {
            moving: true,
            ..self
        }
    }
}

pub(super) fn header_status(snapshot: &PanelSnapshot, now: i64) -> HeaderStatus {
    let status = |label: &str, mark, tint| HeaderStatus::new(label, mark, tint);
    let asking = || match &snapshot.held {
        Some(request @ HeldRequest::Permission(_)) => {
            status("Needs permission", Glyph::Permission, held::tint(request))
        }
        _ => status("Needs input", Glyph::Ask, color::info()),
    };
    // A delegated child waiting for the user comes before everything else:
    // the parent cannot move until the child is answered.
    if let Some(run) = &snapshot.delegated.needs_user {
        let count = snapshot
            .delegated
            .runs
            .iter()
            .filter(|run| run.phase == crate::chat::store::DelegationPhase::WaitingUser)
            .count();
        let extra = (count > 1)
            .then(|| format!(" +{}", count - 1))
            .unwrap_or_default();
        return match run.held.as_ref() {
            Some(agent::events::HeldRequest::Question(_)) => status(
                &format!("{} has a question{extra}", run.provider_label()),
                Glyph::Ask,
                color::info(),
            ),
            _ => status(
                &format!("{} needs permission{extra}", run.provider_label()),
                Glyph::Permission,
                color::permission(),
            ),
        };
    }
    if let Some(wait) = &snapshot.delegated.wait {
        let who = if wait.labels.len() == 1 {
            wait.labels[0].clone()
        } else {
            format!(
                "{} +{} more",
                wait.labels.first().cloned().unwrap_or_default(),
                wait.labels.len() - 1
            )
        };
        return HeaderStatus::new(
            format!("Waiting on {who}"),
            Glyph::Waiting,
            color::text_secondary(),
        )
        .moving();
    }
    // A chat with no model picked cannot send yet: say that instead of
    // calling a draft "Ready".
    if snapshot.needs_model && snapshot.execution.is_none() && snapshot.held.is_none() {
        return status("No model", Glyph::Draft, color::draft());
    }
    let retrying = || match &snapshot.status {
        limit if limited(limit) => status("Limit hit", Glyph::Limit(1.), color::warning()),
        SessionLiveStatus::Retrying { attempt, .. } => status(
            &format!("Retrying · attempt {attempt}"),
            Glyph::Spin,
            color::warning(),
        ),
        _ => status("Working", Glyph::Spin, color::accent()),
    };
    if let Some(execution) = &snapshot.execution {
        match execution.state {
            // The turn is open, but nothing happens in it until the retry.
            ExecutionState::Running
                if matches!(snapshot.status, SessionLiveStatus::Retrying { .. }) =>
            {
                return retrying();
            }
            ExecutionState::Running => {
                let started = execution.started_at.unwrap_or(execution.created_at);
                let label = format!("Working {}", when::elapsed(now - started));
                return HeaderStatus::new(label, Glyph::Spin, color::accent()).moving();
            }
            ExecutionState::Queued => {
                return status("Queued", Glyph::Queued, color::text_tertiary());
            }
            ExecutionState::WaitingForInput => return asking(),
            ExecutionState::Failed => return status("Failed", Glyph::Error, color::danger()),
            ExecutionState::Interrupted => {
                return status("Interrupted", Glyph::Stopped, color::text_tertiary());
            }
            ExecutionState::Completed => {}
        }
    }
    match &snapshot.status {
        SessionLiveStatus::Idle => {
            let mut active = snapshot
                .activities
                .iter()
                .filter(|activity| activity.status.is_active())
                .peekable();
            // The delegated summary is used by the caller; keeping this
            // branch for provider activities preserves their existing words.
            if active.peek().is_none() {
                if snapshot.going_out {
                    return HeaderStatus::new("Sending", Glyph::Spin, color::accent()).moving();
                }
                // How the user put it away says more than that it is ready.
                match snapshot.filed {
                    Some(FiledAs::Done) => {
                        return status("Done", Glyph::Done, color::success());
                    }
                    Some(FiledAs::Archived) => {
                        return status("Archived", Glyph::Paused, color::text_tertiary());
                    }
                    Some(FiledAs::Paused) => {
                        return status("Paused", Glyph::Paused, color::text_tertiary());
                    }
                    None => {}
                }
                return status("Ready", Glyph::Done, color::text_tertiary());
            }
            let oldest = active.filter_map(|activity| activity.started_at_ms).min();
            let delegated = snapshot
                .delegated
                .runs
                .iter()
                .find(|run| run.phase.is_active());
            let queued = snapshot.delegated.active > 0
                && snapshot.delegated.queued == snapshot.delegated.active;
            let label = match (delegated, oldest) {
                (Some(run), _) if queued => {
                    format!("Waiting on {} · queued", run.provider_label())
                }
                (Some(run), Some(started)) => format!(
                    "Waiting on {} · {}",
                    run.provider_label(),
                    when::elapsed(now - started / 1000)
                ),
                (Some(run), None) => format!("Waiting on {}", run.provider_label()),
                (None, Some(started)) => format!("Waiting {}", when::elapsed(now - started / 1000)),
                (None, None) => "Waiting".to_owned(),
            };
            HeaderStatus::new(label, Glyph::Waiting, color::text_secondary()).moving()
        }
        SessionLiveStatus::Running => {
            HeaderStatus::new("Working", Glyph::Spin, color::accent()).moving()
        }
        SessionLiveStatus::Retrying { .. } => retrying(),
        SessionLiveStatus::WaitingPermission(_) | SessionLiveStatus::WaitingAnswer(_) => asking(),
    }
}
