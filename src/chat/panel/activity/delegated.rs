//! A delegated sub-agent in the activity panel: its own provider, model,
//! effort, task, live transcript and the requests it is waiting on. The
//! transcript is the ordinary chat transcript of the hidden child chat, so
//! thoughts, tool steps, streaming text and errors look and behave the same.

use agent::activity::ActivityInfo;
use agent::events::{HeldRequest, PermissionDecision};
use gpui_kit::Window;

use super::*;
use crate::chat::store::{DelegationPhase, access_word};
use crate::chat::ui::TranscriptView;
use crate::chat::ui::activity_monitor::{duration_text, state_glyph, status_tint};

/// How much of a long command, diff or plan shows before it scrolls.
const DETAIL_HEIGHT: Pixels = px(168.);

fn phase_status(phase: DelegationPhase) -> agent::activity::ActivityStatus {
    use agent::activity::ActivityStatus as Status;
    match phase {
        DelegationPhase::Queued => Status::Queued,
        DelegationPhase::Starting => Status::Starting,
        DelegationPhase::Running => Status::Running,
        DelegationPhase::WaitingUser => Status::Waiting,
        DelegationPhase::Completed => Status::Completed,
        DelegationPhase::Failed => Status::Failed,
        DelegationPhase::Cancelled => Status::Cancelled,
        DelegationPhase::Interrupted => Status::Interrupted,
    }
}

impl ChatPanel {
    fn delegated_transcript(
        &mut self,
        child: &str,
        cx: &mut Context<Self>,
    ) -> Entity<TranscriptView> {
        if let Some(view) = self.delegated_views.get(child) {
            return view.clone();
        }
        let store = self.store.clone();
        let child = child.to_owned();
        let view = cx.new(|cx| TranscriptView::new(store, child.clone(), cx));
        self.delegated_views.insert(child, view.clone());
        view
    }

    fn delegated_question(
        &mut self,
        child: &str,
        cx: &mut Context<Self>,
    ) -> Entity<DelegatedQuestion> {
        if let Some(view) = self.delegated_questions.get(child) {
            return view.clone();
        }
        let store = self.store.clone();
        let child = child.to_owned();
        let view = cx.new(|cx| DelegatedQuestion::new(store, child.clone(), cx));
        self.delegated_questions.insert(child, view.clone());
        view
    }

    fn answer_delegated(
        &mut self,
        child: String,
        request_id: String,
        decision: PermissionDecision,
        cx: &mut Context<Self>,
    ) {
        self.store.update(cx, |store, cx| {
            store.decide(&child, request_id, decision, cx);
        });
        cx.notify();
    }

    /// The body of one delegated run in the side panel.
    pub(super) fn delegated_detail(
        &mut self,
        info: &ActivityInfo,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let record_id = info
            .native_id
            .clone()
            .or_else(|| info.id.strip_prefix("delegation:").map(str::to_owned));
        let Some(record) = record_id
            .as_deref()
            .and_then(|id| self.store.read(cx).delegation_record_by_id(id))
        else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .child(ui::note("This delegated sub-agent is gone."))
                .into_any_element();
        };
        let child = record.child_chat_id.clone();
        let store = self.store.clone();
        let run = store.read(cx).delegation_run(&record);
        let phase = run.phase;
        let active = phase.is_active();
        let model = record
            .model
            .as_ref()
            .map(|model| {
                if model.name.trim().is_empty() {
                    model.model_id.clone()
                } else {
                    model.name.clone()
                }
            })
            .unwrap_or_else(|| "default model".to_owned());
        let state_label = phase.word();
        let identity = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .gap(space::s3())
            .items_center()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(space::s2())
                    .items_center()
                    .child(crate::chat::ui::activity_monitor::provider_mark(
                        info,
                        size::icon_sm(),
                    ))
                    .child(
                        div()
                            .text_size(text::xs())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::text())
                            .child(run.provider_label().to_owned()),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(text::xs())
                    .text_color(color::text_secondary())
                    .child(model.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(text::xs())
                    .text_color(color::text_secondary())
                    .child(record.effort.as_deref().unwrap_or("default").to_owned()),
            );
        let access = record
            .access
            .clone()
            .unwrap_or_else(|| access_word(agent::events::ModeAccess::Ask).to_owned());
        let status = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .gap(space::s2())
            .items_center()
            .child(ui::state_chip(
                SharedString::from(format!("delegated-state-{}", record.id)),
                state_label,
                state_glyph(phase_status(phase)),
                status_tint(phase_status(phase)),
            ))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(text::xs())
                    .text_color(color::text_secondary())
                    .child(access),
            )
            .children(record.worktree.then(|| {
                div()
                    .flex_shrink_0()
                    .text_size(text::xs())
                    .text_color(color::text_secondary())
                    .child("separate worktree")
            }));
        let duration = duration_text(info, when::unix_now() * 1000);
        let head = v_flex()
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .px(space::s3())
            .pt(space::s4())
            .pb(space::s2())
            .gap(space::s2())
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(space::s2())
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(text::base())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::text())
                            .line_clamp(2)
                            .child(record.title.clone()),
                    )
                    .children((!duration.is_empty()).then(|| {
                        div()
                            .flex_shrink_0()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(duration)
                    })),
            )
            .child(identity)
            .child(status)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .pl(space::s3())
                    .border_l_2()
                    .border_color(color::border())
                    .text_size(text::xs())
                    .line_height(relative(1.5))
                    .text_color(color::text_secondary())
                    .line_clamp(4)
                    .child(record.task.clone()),
            );

        let view = self.delegated_transcript(&child, cx);
        let transcript = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .min_w_0()
            .relative()
            .child(view);

        let mut parts: Vec<AnyElement> =
            vec![head.into_any_element(), transcript.into_any_element()];
        if let Some(held) = run.held.as_ref() {
            parts.push(self.delegated_held_card(&child, &record.title, held, cx));
        }
        if active {
            let store_stop = self.store.clone();
            let parent_stop = self.conversation_id.clone();
            let activity_stop = info.id.clone();
            parts.push(
                h_flex()
                    .flex_shrink_0()
                    .w_full()
                    .h(tokens::chat::STOP_BAR)
                    .pl(space::s3() + space::s2())
                    .pr(space::s3())
                    .gap(space::s2())
                    .items_center()
                    .border_t_1()
                    .border_color(color::border_subtle())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(format!(
                                "Works in {}",
                                store.read(cx).folder_of(&parent_stop).display()
                            )),
                    )
                    .child(
                        ui::hold_button("delegated-stop", "Hold to stop", move |_, cx| {
                            store_stop.update(cx, |store, cx| {
                                store.stop_activity(&parent_stop, &activity_stop, cx);
                            });
                        })
                        .icon(Lucide::CircleStop),
                    )
                    .into_any_element(),
            );
        }
        v_flex()
            .size_full()
            .min_h_0()
            .w_full()
            .min_w_0()
            .children(parts)
            .into_any_element()
    }

    pub(in crate::chat::panel) fn delegated_held_card(
        &mut self,
        child: &str,
        title: &str,
        held: &HeldRequest,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match held {
            HeldRequest::Permission(request) => {
                let can_remember = agent::tools::can_remember(&request.action);
                let child_deny = child.to_owned();
                let child_always = child.to_owned();
                let child_once = child.to_owned();
                let id_deny = request.id.clone();
                let id_always = request.id.clone();
                let id_once = request.id.clone();
                let mut buttons = vec![
                    Button::new(SharedString::from(format!(
                        "delegated-permission-deny-{}",
                        request.id
                    )))
                    .label("Deny")
                    .small()
                    .ghost()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.answer_delegated(
                            child_deny.clone(),
                            id_deny.clone(),
                            PermissionDecision::Deny,
                            cx,
                        );
                    }))
                    .into_any_element(),
                ];
                if can_remember {
                    buttons.push(
                        Button::new(SharedString::from(format!(
                            "delegated-permission-always-{}",
                            request.id
                        )))
                        .label("Allow for this session")
                        .small()
                        .secondary()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.answer_delegated(
                                child_always.clone(),
                                id_always.clone(),
                                PermissionDecision::AllowAlways,
                                cx,
                            );
                        }))
                        .into_any_element(),
                    );
                }
                buttons.push(
                    Button::new(SharedString::from(format!(
                        "delegated-permission-once-{}",
                        request.id
                    )))
                    .label("Allow")
                    .small()
                    .primary()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.answer_delegated(
                            child_once.clone(),
                            id_once.clone(),
                            PermissionDecision::AllowOnce,
                            cx,
                        );
                    }))
                    .into_any_element(),
                );
                v_flex()
                    .flex_shrink_0()
                    .w_full()
                    .min_w_0()
                    .gap(space::s2())
                    .p(space::s3())
                    .border_t_1()
                    .border_color(color::border_subtle())
                    .bg(color::block_surface())
                    .child(
                        h_flex()
                            .gap(space::s2())
                            .items_center()
                            .child(glyph(
                                "delegated-held-mark",
                                Glyph::Permission,
                                16.,
                                color::permission(),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(text::sm())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(color::text())
                                    .line_clamp(2)
                                    .child(format!("{title} wants to {}", request.title)),
                            ),
                    )
                    .children((!request.resources.is_empty()).then(|| {
                        div()
                            .id(SharedString::from(format!(
                                "delegated-permission-detail-{}",
                                request.id
                            )))
                            .w_full()
                            .min_w_0()
                            .max_h(DETAIL_HEIGHT)
                            .overflow_y_scroll()
                            .px(space::s3())
                            .py(space::s2())
                            .rounded(radius::MD)
                            .bg(color::sunken())
                            .font_family(ui::fonts::code())
                            .text_size(text::xs())
                            .text_color(color::text_secondary())
                            .child(request.resources.join("\n"))
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .justify_end()
                            .gap(space::s2())
                            .children(buttons),
                    )
                    .into_any_element()
            }
            HeldRequest::Question(_) => self.delegated_question(child, cx).into_any_element(),
        }
    }
}
