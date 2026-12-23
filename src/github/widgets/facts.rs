//! Small facts about a thing: who, where from, which commit.

use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, Div, ElementId, FontWeight, IntoElement, Rgba,
    Role, SharedString, Stateful, TestSupportExt as _, Window, div, px,
};

use crate::ui::runtime::mix;
use crate::ui::{color, dot_chip, fonts, icon_swap, radius, size, text, tight};

/// The color of something merged, the way code hosts show it.
pub(crate) fn merged_tint() -> Rgba {
    color::accent_choices()[2]
}

/// A person as a round initial. The color comes from the login, so the same
/// person looks the same everywhere; a bot gets a robot.
pub(crate) fn avatar(login: &str, size: f32) -> AnyElement {
    let bot = login.ends_with("[bot]") || login.ends_with("-bot");
    // The first choice is a plain grey: people take the others.
    let choices = color::accent_choices();
    let seed = login.bytes().fold(7usize, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(usize::from(byte))
    });
    let tint = if bot {
        color::text_secondary()
    } else {
        choices[1 + seed % (choices.len() - 1)]
    };
    let ink = mix(tint, color::text(), 0.3);
    let round = div()
        .flex_shrink_0()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(tint.opacity(0.2))
        .text_color(ink)
        .text_size(px((size * 0.5).round()))
        .line_height(px(size))
        .font_weight(FontWeight::MEDIUM);
    if bot {
        return round
            .child(
                Icon::new(Lucide::Bot)
                    .size(px((size * 0.62).round()))
                    .text_color(ink),
            )
            .into_any_element();
    }
    let initial: String = login
        .chars()
        .find(|letter| letter.is_alphanumeric())
        .map_or_else(
            || "?".to_owned(),
            |letter| letter.to_uppercase().collect::<String>(),
        );
    round.child(initial).into_any_element()
}

/// An [`avatar`] and the name beside it.
pub(crate) fn person(login: &str) -> Div {
    h_flex()
        .min_w_0()
        .gap(tight::LG)
        .items_center()
        .child(avatar(login, 18.))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(color::text())
                .child(login.to_owned()),
        )
}

/// A GitHub label's own color, sent as hex.
pub(crate) fn label_tint(hex: &str) -> Rgba {
    u32::from_str_radix(hex, 16)
        .map(gpui_kit::rgb)
        .unwrap_or_else(|_| color::text_secondary())
}

/// A GitHub label in the app's chip shape: its color in the dot, and a tint
/// of it, kept readable on this theme, in the words.
pub(crate) fn label_chip(name: &str, hex: &str) -> AnyElement {
    let tint = label_tint(hex);
    let name: SharedString = name.to_owned().into();
    div()
        .id(SharedString::from(format!("pr-label-{name}")))
        .child(dot_chip(name.clone(), tint, mix(tint, color::text(), 0.45)))
        .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
        .into_any_element()
}

/// One fact in a row of them: a quiet icon, then the words.
pub(crate) fn fact(icon: Lucide, words: impl Into<SharedString>) -> Div {
    h_flex()
        .min_w_0()
        .gap(tight::MD)
        .items_center()
        .text_color(color::text_secondary())
        .child(
            Icon::new(icon)
                .size(size::icon_xs())
                .flex_shrink_0()
                .text_color(color::text_tertiary()),
        )
        .child(div().min_w_0().truncate().child(words.into()))
}

/// The first seven characters of a commit's id.
pub(crate) fn short_sha(sha: &str) -> String {
    sha.chars().take(7).collect()
}

/// The shape of a name set in code: a branch, a commit.
fn pill() -> Div {
    h_flex()
        .h(size::label_pill())
        .min_w_0()
        .px(tight::LG)
        .gap(tight::MD)
        .items_center()
        .rounded(radius::MD)
        .bg(color::hover())
        .font_family(fonts::code())
        .text_size(text::xs())
        .text_color(color::text_secondary())
}

/// A name in code, not for clicking.
pub(crate) fn plain_pill(label: impl Into<SharedString>) -> Div {
    pill().child(div().min_w_0().truncate().child(label.into()))
}

/// A branch or a commit that copies itself: its icon turns into a check.
#[derive(IntoElement)]
pub(crate) struct CopyPill {
    id: SharedString,
    icon: Lucide,
    label: SharedString,
    text: String,
}

/// See [`CopyPill`]; `text` is what lands on the clipboard.
pub(crate) fn copy_pill(
    id: impl Into<SharedString>,
    icon: Lucide,
    label: impl Into<SharedString>,
    text: impl Into<String>,
) -> CopyPill {
    CopyPill {
        id: id.into(),
        icon,
        label: label.into(),
        text: text.into(),
    }
}

/// How long the check stays.
const COPIED: Duration = Duration::from_millis(1600);

impl RenderOnce for CopyPill {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Whether the check shows, and which press put it there.
        let state = window.use_keyed_state(
            SharedString::from(format!("copy-pill:{}", self.id)),
            cx,
            |_, _| (false, 0usize),
        );
        let copied = state.read(cx).0;
        let tooltip: SharedString = if copied {
            "Copied".into()
        } else {
            format!("Copy {}", self.text).into()
        };
        let text = self.text;
        pill()
            .id(self.id.clone())
            .test_support()
            .role(Role::Button)
            .aria_label(tooltip.clone())
            .cursor_pointer()
            .hover(|pill| pill.bg(color::pressed()).text_color(color::text()))
            .child(icon_swap(
                SharedString::from(format!("{}-icon", self.id)),
                (self.icon, color::text_tertiary()),
                (Lucide::Check, color::success()),
                copied,
                12.,
            ))
            .child(div().min_w_0().truncate().child(self.label))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                let turn = state.update(cx, |state, cx| {
                    *state = (true, state.1 + 1);
                    cx.notify();
                    state.1
                });
                let state = state.downgrade();
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor().timer(COPIED).await;
                        state
                            .update(cx, |state, cx| {
                                if state.1 == turn {
                                    state.0 = false;
                                    cx.notify();
                                }
                            })
                            .ok();
                    })
                    .detach();
            })
    }
}

/// Words that lead somewhere: an icon and a label that lights up.
pub(crate) fn link(
    id: impl Into<ElementId>,
    icon: Lucide,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .role(Role::Link)
        .min_w_0()
        .h(size::label_pill())
        .px(tight::SM)
        .gap(tight::MD)
        .items_center()
        .rounded(radius::SM)
        .cursor_pointer()
        .text_color(color::text_secondary())
        .hover(|link| link.bg(color::hover()).text_color(color::text()))
        .on_click(on_click)
        .child(Icon::new(icon).size(size::icon_xs()).flex_shrink_0())
        .child(div().min_w_0().truncate().child(label.into()))
}
