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

/// The tab's header: the session's name, its live state, the current
/// agent/model, usage and the two meaningful conversation actions.
impl ChatPanel {
    pub(super) fn header(&self, snapshot: &PanelSnapshot, cx: &mut Context<Self>) -> Div {
        let status = header_status(snapshot, when::unix_now());
        let harness = Harness::from(snapshot.harness);
        let needs_model = self.store.read(cx).needs_model(&self.conversation_id);
        let mode_label = self
            .store
            .read(cx)
            .mode_choice(&self.conversation_id)
            .filter(|choice| choice.provider == snapshot.harness)
            .map(|choice| choice.current.name)
            .or_else(|| snapshot.agent.clone());
        let model_label = snapshot
            .model
            .as_ref()
            .map(|model| display_model_name(&model.name))
            .filter(|name| !name.is_empty());
        let mut identity_parts = Vec::new();
        if let Some(agent) = mode_label {
            identity_parts.push(agent);
        }
        if let Some(model) = model_label {
            identity_parts.push(model);
        }
        let identity_tip = if identity_parts.is_empty() {
            harness.name().to_owned()
        } else {
            identity_parts.join(" · ")
        };
        let usage_text = format_usage(&snapshot.usage);
        let usage_tip = usage_tooltip(&snapshot.usage);

        let activity = self.activity_button(snapshot, cx);
        let copy_store = self.store.clone();
        let copy_conversation = self.conversation_id.clone();
        let new_store = self.store.clone();

        let mut right = h_flex()
            .id("chat-identity")
            .flex_shrink(1.)
            .min_w_0()
            .overflow_hidden()
            .max_w(tokens::chat::HEADER_TITLE)
            .gap(space::s1())
            .items_center()
            .child(harness.logo(size::icon()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(identity_tip.clone()),
            )
            .tooltip(move |window, cx| Tooltip::new(identity_tip.clone()).build(window, cx));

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
                                shimmer(
                                    "header-words",
                                    status.label,
                                    color::text_secondary(),
                                    color::text(),
                                    0.,
                                )
                            } else {
                                div()
                                    .text_color(status.tint)
                                    .child(status.label)
                                    .into_any_element()
                            }),
                    )
                    .when(!needs_model, |bar| bar.child(right))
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
            if active.peek().is_none() {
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
            let label = match oldest {
                Some(started) => format!("Waiting {}", when::elapsed(now - started / 1000)),
                None => "Waiting".to_owned(),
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
