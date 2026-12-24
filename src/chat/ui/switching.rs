//! A chat moving to another agent, or with its agent to another folder: what the composer's drawer says while it
//! happens, and the line it leaves in the conversation. They only draw; a
//! click comes back as a [`SwitchAction`].

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, FontWeight, Rgba, Role, SharedString, Stateful,
    TestSupportExt as _, Window, div, relative,
};
use sessions::{HandoffRecord, HandoffState};

use crate::chat::store::HarnessKind;
use crate::chat::ui::brand::{Harness, display_model_name};
use crate::chat::ui::steps::quiet_time;
use crate::chat::ui::transcript;
use crate::ui::glyph::{Glyph, glyph, shimmer};
use crate::ui::{self, Button, color, radius, size, space, text, tight};
use crate::when;

/// What the user can do about a switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchAction {
    /// Takes back a choice that hasn't been sent with a message yet.
    Undo,
    /// Goes on without waiting for the summary.
    Skip,
    /// Stays with the agent there is.
    Cancel,
    /// Tries a failed switch again.
    Retry,
    /// Puts a failed one away.
    Dismiss,
    /// Shows or hides the provider's own words about the failure.
    Details,
}

/// Where a click goes.
pub type OnSwitch = Rc<dyn Fn(SwitchAction, &mut App)>;

/// What the next message will change: the agent, its model, or both.
pub fn staged(
    active: HarnessKind,
    provider: Option<HarnessKind>,
    model: Option<&str>,
    on: &OnSwitch,
) -> Option<AnyElement> {
    let model = model
        .map(display_model_name)
        .filter(|name| !name.is_empty());
    let title = match (provider, &model) {
        (Some(provider), Some(model)) => {
            format!("Next message switches to {} · {model}", provider.label())
        }
        (Some(provider), None) => format!("Next message switches to {}", provider.label()),
        (None, Some(model)) => format!("Next message uses {model}"),
        (None, None) => return None,
    };
    let card = h_flex()
        .w_full()
        .min_w_0()
        .gap(space::s2())
        .items_center()
        .child(Harness::from(provider.unwrap_or(active)).logo(size::icon()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text::sm())
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child(title),
        )
        .child(action(
            "staged-switch-undo",
            "Undo",
            color::text_secondary(),
            SwitchAction::Undo,
            on,
        ));
    Some(card.into_any_element())
}

/// How a switch stands: being prepared, with `writer` at work on the summary
/// when there is one; failed; or ready for the next message. `None` once
/// there is nothing to say about it.
pub fn card(
    switch: &HandoffRecord,
    writer: Option<HarnessKind>,
    expanded: bool,
    on: &OnSwitch,
) -> Option<AnyElement> {
    let to = if same_agent(switch) {
        "its new folder".to_owned()
    } else {
        label(&switch.to_provider)
    };
    Some(match switch.state {
        HandoffState::Preparing => preparing(switch, writer, &to, on),
        HandoffState::Failed => failed(switch, expanded, &to, on),
        HandoffState::Completed if switch.delivered_at.is_none() => h_flex()
            .w_full()
            .gap(space::s2())
            .items_center()
            .child(glyph("handoff-ready", Glyph::Done, 16., color::success()))
            .child(two_lines(
                div()
                    .text_color(color::text())
                    .child(format!("Ready for {to}")),
                if same_agent(switch) {
                    "It gets what was said so far with your next message."
                } else {
                    "It gets what it missed with your next message."
                },
            ))
            .into_any_element(),
        _ => return None,
    })
}

fn preparing(
    switch: &HandoffRecord,
    writer: Option<HarnessKind>,
    to: &str,
    on: &OnSwitch,
) -> AnyElement {
    let (words, about) = match writer {
        Some(writer) => (
            format!("{} is writing a summary for {to}", writer.label()),
            "This chat is too long to pass on whole. Skip to pass on the newest messages only.",
        ),
        None => (
            format!("Preparing conversation for {to}"),
            "Sending is paused until it's ready.",
        ),
    };
    let waited = (when::unix_now() - switch.created_at).max(0);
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
        .child(two_lines(
            div().child(shimmer(
                "handoff-words",
                words,
                color::text_secondary(),
                color::text(),
                0.,
            )),
            about,
        ))
        .children(writer.map(|_| quiet_time(when::elapsed(waited))))
        .children(writer.map(|_| {
            action(
                "handoff-skip",
                "Skip",
                color::accent(),
                SwitchAction::Skip,
                on,
            )
        }))
        .child(action(
            "handoff-cancel",
            "Cancel",
            color::text_secondary(),
            SwitchAction::Cancel,
            on,
        ))
        .into_any_element()
}

fn failed(switch: &HandoffRecord, expanded: bool, to: &str, on: &OnSwitch) -> AnyElement {
    let raw = switch.error.clone().unwrap_or_else(|| {
        if same_agent(switch) {
            "The chat couldn't move to the other folder.".to_owned()
        } else {
            "The provider switch failed. The previous provider is still active.".to_owned()
        }
    });
    let category = agent::events::classify_error(&raw, None);
    let (_, explanation) = transcript::error_copy(category);
    let has_detail = !raw.trim().is_empty();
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
                    row.role(Role::Button)
                        .aria_label("Show error details")
                        .cursor_pointer()
                        .on_click(click(SwitchAction::Details, on))
                })
                .child(glyph("handoff-failed", Glyph::Error, 16., color::danger()))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(tight::XXS)
                        .child(
                            div()
                                .text_size(text::sm())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color::danger())
                                .child(if same_agent(switch) {
                                    "Couldn't go on in the other folder".to_owned()
                                } else {
                                    format!("Couldn't switch to {to}")
                                }),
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
            card.child(transcript::animated_error_detail(
                "handoff-error-detail",
                &raw,
            ))
        })
        .child(
            h_flex()
                .w_full()
                .justify_center()
                .gap(space::s2())
                .child(
                    Button::new("handoff-retry")
                        .label("Retry")
                        .retry()
                        .primary()
                        .small()
                        .on_click(click(SwitchAction::Retry, on)),
                )
                .child(
                    Button::new("handoff-dismiss")
                        .label("Dismiss")
                        .secondary()
                        .small()
                        .on_click(click(SwitchAction::Dismiss, on)),
                ),
        )
        .into_any_element()
}

/// The line across the conversation where it moved to another agent. It
/// unfolds what that agent was given: it was sent for the user, so they can
/// read it.
pub fn line(
    switch: &HandoffRecord,
    open: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id = |part: &str| SharedString::from(format!("handoff-{part}-{}", switch.id));
    let (from, to) = (label(&switch.from_provider), label(&switch.to_provider));
    let given = given(switch, &from);
    let logo = |provider: &str| {
        HarnessKind::from_id(provider).map(|kind| Harness::from(kind).logo(size::icon_sm()))
    };
    let rule = || {
        div()
            .flex_1()
            .min_w(space::s4())
            .h(size::hairline())
            .bg(color::separator())
    };
    let has_text = !switch.summary.is_empty();
    let stays = same_agent(switch);
    let said = if stays {
        "Went on in another folder".to_owned()
    } else {
        format!("Switched to {to}")
    };
    let spoken = if stays {
        format!("{said}, {given}")
    } else {
        format!("Switched from {from} to {to}, {given}")
    };
    let words = h_flex()
        .id(id("row"))
        .min_w_0()
        .h(size::chat_tool_row())
        .px(space::s2())
        .gap(space::s2())
        .items_center()
        .rounded(radius::MD)
        .text_size(text::sm())
        .when(!stays, |row| {
            row.children(logo(&switch.from_provider)).child(
                Icon::new(IconName::ArrowRight)
                    .size(size::icon_xs())
                    .text_color(color::text_tertiary()),
            )
        })
        .children(logo(&switch.to_provider))
        .child(
            div()
                .flex_shrink_0()
                .text_color(color::text_secondary())
                .child(said),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(color::text_tertiary())
                .child(given.clone()),
        )
        .when(has_text, |row| {
            row.role(Role::Button)
                .aria_label(spoken)
                .aria_expanded(open)
                .cursor_pointer()
                .hover(|row| row.bg(color::hover()))
                .active(|row| row.bg(color::pressed()))
                .on_click(on_toggle)
                .child(ui::chevron(id("chevron"), open))
        });
    let body =
        has_text.then(|| ui::unfold(id("fold"), open, window, cx, |_, _| passed_on(switch, &to)));
    v_flex()
        .w_full()
        .min_w_0()
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(space::s2())
                .items_center()
                .child(rule())
                .child(words)
                .child(rule()),
        )
        .children(body)
        .into_any_element()
}

/// Whether the agent stays and only the chat's folder changes.
fn same_agent(switch: &HandoffRecord) -> bool {
    switch.from_provider == switch.to_provider
}

/// What the next agent got, in a few words.
fn given(switch: &HandoffRecord, from: &str) -> String {
    if switch.summary.is_empty() {
        "it had missed nothing".to_owned()
    } else if sessions::has_written_summary(&switch.summary) {
        format!("with a summary by {from}")
    } else if switch.context_from_seq > 0 {
        "with what it had missed".to_owned()
    } else {
        "with the messages so far".to_owned()
    }
}

/// Exactly what was passed on, in a box of its own that scrolls.
fn passed_on(switch: &HandoffRecord, to: &str) -> AnyElement {
    let copied = switch.summary.clone();
    v_flex()
        .w_full()
        .mt(space::s1())
        .mb(space::s2())
        .min_w_0()
        .rounded(radius::MD)
        .bg(color::sunken())
        .border_1()
        .border_color(color::border_subtle())
        .child(
            h_flex()
                .relative()
                .w_full()
                .min_w_0()
                .h(size::control())
                // As much room left as the button takes right, so the title
                // is in the middle of the box.
                .px(size::control())
                .items_center()
                .justify_center()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text::sm())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::accent())
                        .child(format!("What {to} was given, along with your message")),
                )
                .child(
                    h_flex()
                        .absolute()
                        .right(tight::XXS)
                        .top_0()
                        .h_full()
                        .items_center()
                        .child(ui::copy_button(
                            SharedString::from(format!("handoff-copy-{}", switch.id)),
                            "Copy",
                            move |_| copied.clone(),
                        )),
                ),
        )
        .child(
            div()
                .id(SharedString::from(format!("handoff-text-{}", switch.id)))
                .min_w_0()
                .max_h(size::chat_code_height())
                .overflow_y_scroll()
                .px(space::s3())
                .pb(space::s3())
                .text_size(text::sm())
                .line_height(relative(1.6))
                .text_color(color::text_secondary())
                .child(switch.summary.clone()),
        )
        .into_any_element()
}

/// What a provider is called; its id when openAE doesn't know it any more.
fn label(provider: &str) -> String {
    HarnessKind::from_id(provider)
        .map_or_else(|| provider.to_owned(), |kind| kind.label().to_owned())
}

/// A headline and the quiet line under it.
fn two_lines(headline: Div, about: &'static str) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(tight::HAIR)
        .child(
            headline
                .text_size(text::sm())
                .font_weight(FontWeight::MEDIUM),
        )
        .child(
            div()
                .text_size(text::xs())
                .text_color(color::text_secondary())
                .child(about),
        )
}

fn click(
    action: SwitchAction,
    on: &OnSwitch,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let on = on.clone();
    move |_, _, cx| on(action, cx)
}

/// A compact tinted button.
fn action(
    id: &'static str,
    label: &'static str,
    tint: Rgba,
    does: SwitchAction,
    on: &OnSwitch,
) -> impl IntoElement + use<> {
    button(id, label, tint)
        .test_support()
        .on_click(click(does, on))
}

fn button(id: &'static str, label: &'static str, tint: Rgba) -> Stateful<Div> {
    div()
        .id(id)
        .px(space::s3())
        .h(size::chat_action())
        .flex()
        .flex_shrink_0()
        .items_center()
        .rounded(radius::MD)
        .role(Role::Button)
        .aria_label(label)
        .bg(tint.opacity(0.16))
        .text_color(tint)
        .text_size(text::sm())
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|row| row.bg(tint.opacity(0.26)))
        .active(|row| row.bg(tint.opacity(0.32)))
        .child(label)
}
