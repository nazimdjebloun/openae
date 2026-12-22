//! The banners above the composer: a staged switch, and a running handoff.

use super::*;

/// The provider handoff banner above the composer: preparing with a spinner
/// and cancel, failed with retry/dismiss (keeping the previous provider), or
/// ready with the summary waiting for the next message.
impl ChatPanel {
    /// The staged provider/model choice for the next message, shown above the
    /// composer with an Undo action that reverts it before anything runs.
    pub(super) fn staged_banner(
        &self,
        snapshot: &PanelSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let provider = snapshot.pending_provider;
        let model_name = snapshot
            .pending_model
            .as_ref()
            .map(|model| display_model_name(&model.name))
            .filter(|name| !name.is_empty());
        if provider.is_none() && model_name.is_none() {
            return None;
        }
        let harness = Harness::from(provider.unwrap_or(snapshot.harness));
        let title = match (provider, &model_name) {
            (Some(provider), Some(model)) => {
                format!("Next message switches to {} · {model}", provider.label())
            }
            (Some(provider), None) => format!("Next message switches to {}", provider.label()),
            (None, Some(model)) => format!("Next message uses {model}"),
            (None, None) => return None,
        };
        let undo = cx.listener(|this, _, _, cx| {
            let conversation_id = this.conversation_id.clone();
            this.store.update(cx, |store, cx| {
                store.clear_pending_switch(&conversation_id, cx);
            });
        });
        Some(
            v_flex()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .flex_shrink_0()
                .items_center()
                .px(space::s4())
                .pb(space::s2())
                .child(
                    h_flex()
                        .w_full()
                        .max_w(COLUMN_WIDTH)
                        .min_w_0()
                        .gap(space::s2())
                        .items_center()
                        .px(space::s3())
                        .py(space::s2())
                        .rounded(radius::LG)
                        .bg(Hsla::from(color::accent()).opacity(0.10))
                        .child(harness.logo(size::icon()))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(1.))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text::sm())
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(color::text())
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text::xs())
                                        .text_color(color::text_secondary())
                                        .child(
                                            "Applies when you send. Undo to keep the current setup.",
                                        ),
                                ),
                        )
                        .child(
                            flat_button("staged-switch-undo", "Undo", color::text_secondary())
                                .test_support()
                                .on_click(undo),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn handoff_banner(
        &self,
        snapshot: &PanelSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let handoff = snapshot.handoff.as_ref()?;
        let destination = destination_label(&handoff.to_provider);
        let content = match handoff.state {
            HandoffState::Preparing => {
                let cancel = cx.listener(|this, _, _, cx| {
                    let conversation_id = this.conversation_id.clone();
                    this.store
                        .update(cx, |store, cx| store.cancel_handoff(&conversation_id, cx));
                });
                h_flex()
                    .w_full()
                    .gap(space::s2())
                    .items_center()
                    .child(glyph(
                        "handoff-preparing",
                        Glyph::Compact,
                        18.,
                        color::accent(),
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(text::sm())
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(shimmer(
                                        "handoff-words",
                                        format!("Preparing conversation for {destination}"),
                                        color::text_secondary(),
                                        color::text(),
                                        0.,
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(text::xs())
                                    .text_color(color::text_secondary())
                                    .child("Compacting context. Sending is paused until the switch is ready."),
                            ),
                    )
                    .child(
                        flat_button("handoff-cancel", "Cancel", color::text_secondary())
                            .on_click(cancel),
                    )
            }
            HandoffState::Failed => {
                let retry = cx.listener(|this, _, _, cx| {
                    let conversation_id = this.conversation_id.clone();
                    this.store
                        .update(cx, |store, cx| store.retry_handoff(&conversation_id, cx));
                });
                let dismiss = cx.listener(|this, _, _, cx| {
                    let conversation_id = this.conversation_id.clone();
                    this.store
                        .update(cx, |store, cx| store.dismiss_handoff(&conversation_id, cx));
                });
                let toggle = cx.listener(|this, _, _, cx| {
                    this.handoff_error_expanded = !this.handoff_error_expanded;
                    cx.notify();
                });
                let raw_error = handoff.error.clone().unwrap_or_else(|| {
                    "The provider switch failed. The previous provider is still active.".to_owned()
                });
                let category = agent::events::classify_error(&raw_error, None);
                let (_, explanation) = chat_ui::transcript::error_copy(category);
                let has_detail = !raw_error.trim().is_empty();
                let expanded = self.handoff_error_expanded;
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(space::s2())
                    .child(
                        h_flex()
                            .id("handoff-error-toggle")
                            .w_full()
                            .gap(space::s2())
                            .items_start()
                            .when(has_detail, |row| {
                                row.role(::gpui_kit::Role::Button)
                                    .aria_label("Show error details")
                                    .cursor_pointer()
                                    .on_click(toggle)
                            })
                            .child(glyph("handoff-failed", Glyph::Error, 16., color::danger()))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(text::sm())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(color::danger())
                                            .child(format!("Couldn't switch to {destination}")),
                                    )
                                    .child(
                                        div()
                                            .text_size(text::sm())
                                            .line_height(relative(1.5))
                                            .text_color(color::text_secondary())
                                            .child(explanation),
                                    ),
                            )
                            .when(has_detail, |row| {
                                row.child(ui::chevron("handoff-chevron", expanded))
                            }),
                    )
                    .when(has_detail && expanded, |card| {
                        card.child(chat_ui::transcript::animated_error_detail(
                            "handoff-error-detail",
                            &raw_error,
                        ))
                    })
                    .child(
                        h_flex()
                            .gap(space::s2())
                            .child(
                                flat_button("handoff-retry", "Retry", color::accent())
                                    .on_click(retry),
                            )
                            .child(
                                flat_button("handoff-dismiss", "Dismiss", color::text_secondary())
                                    .on_click(dismiss),
                            ),
                    )
            }
            HandoffState::Completed if handoff.delivered_at.is_none() => h_flex()
                .w_full()
                .gap(space::s2())
                .items_center()
                .child(glyph("handoff-ready", Glyph::Done, 16., color::success()))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(1.))
                        .child(
                            div()
                                .text_size(text::sm())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color::text())
                                .child(format!("Ready for {destination}")),
                        )
                        .child(
                            div()
                                .text_size(text::xs())
                                .text_color(color::text_secondary())
                                .child("The handoff summary will be sent with your next message."),
                        ),
                ),
            _ => return None,
        };
        Some(
            v_flex()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .flex_shrink_0()
                .items_center()
                .px(space::s4())
                .pb(space::s2())
                .child(
                    v_flex()
                        .w_full()
                        .max_w(COLUMN_WIDTH)
                        .p(space::s3())
                        .rounded(radius::LG)
                        .bg(if matches!(handoff.state, HandoffState::Failed) {
                            color::danger().opacity(0.07)
                        } else {
                            color::panel()
                        })
                        .child(content),
                )
                .into_any_element(),
        )
    }
}

/// A compact tinted action for the banners.
fn flat_button(
    id: impl Into<gpui_kit::ElementId>,
    label: &'static str,
    tint: gpui_kit::Rgba,
) -> gpui_kit::Stateful<Div> {
    div()
        .id(id)
        .px(space::s3())
        .h(size::chat_action())
        .flex()
        .items_center()
        .rounded(radius::MD)
        .bg(tint.opacity(0.16))
        .text_color(tint)
        .text_size(text::sm())
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|row| row.bg(tint.opacity(0.26)))
        .active(|row| row.bg(tint.opacity(0.32)))
        .child(label)
}
