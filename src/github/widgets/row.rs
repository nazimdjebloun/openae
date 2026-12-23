//! A row in the GitHub sidebar: a state glyph, then two lines. The first
//! holds the title and the time, the second what stands out about it. Under
//! the pointer the time gives way to what can be done with the row.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::ObservedElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, Div, FontWeight, Role, SharedString, Stateful,
    TestSupportExt as _, div, ease_out_quint,
};

use crate::ui::glyph::{on, once, snap};
use crate::ui::tokens;
use crate::ui::{color, motion, radius, size, space, text, tight};

pub(crate) struct Row {
    id: SharedString,
    mark: AnyElement,
    title: SharedString,
    time: String,
    /// When, in full, for the time's tooltip.
    when: String,
    details: Vec<AnyElement>,
    ends: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    selected: bool,
    dimmed: bool,
}

impl Row {
    pub(crate) fn new(
        id: impl Into<SharedString>,
        mark: AnyElement,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            mark,
            title: title.into(),
            time: String::new(),
            when: String::new(),
            details: Vec::new(),
            ends: Vec::new(),
            actions: Vec::new(),
            selected: false,
            dimmed: false,
        }
    }

    /// The time at the right edge, short, and in full on hover.
    pub(crate) fn time(mut self, short: String, full: String) -> Self {
        self.time = short;
        self.when = full;
        self
    }

    /// Adds to the second line.
    pub(crate) fn detail(mut self, detail: impl IntoElement) -> Self {
        self.details.push(detail.into_any_element());
        self
    }

    /// Adds to the second line's right end.
    pub(crate) fn end(mut self, end: Option<AnyElement>) -> Self {
        self.ends.extend(end);
        self
    }

    /// Buttons that take the time's place; none when the pointer is
    /// elsewhere.
    pub(crate) fn actions(mut self, actions: Vec<AnyElement>) -> Self {
        self.actions = actions;
        self
    }

    /// The item is open in a tab.
    pub(crate) fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Over and done with: the title steps back.
    pub(crate) fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }

    pub(crate) fn build(self) -> ObservedElement<Stateful<Div>> {
        let Self {
            id,
            mark,
            title,
            time,
            when,
            details,
            ends,
            actions,
            selected,
            dimmed,
        } = self;
        let part = |name: &str| SharedString::from(format!("{id}-{name}"));
        let tip = title.clone();
        let corner = if actions.is_empty() {
            div()
                .id(part("time"))
                .flex_shrink_0()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(time)
                .tooltip(move |window, cx| Tooltip::new(when.clone()).build(window, cx))
                .into_any_element()
        } else {
            h_flex()
                .relative()
                .flex_shrink_0()
                .gap(tight::XXS)
                .children(actions)
                .with_animation(
                    part("actions"),
                    once(140).with_easing(ease_out_quint()),
                    |actions, t| actions.left(motion::SLIDE * (1. - t)).opacity(t),
                )
                .into_any_element()
        };
        let first = h_flex()
            .w_full()
            .min_w_0()
            .h(text::sm() * 1.45)
            .gap(space::s2())
            .items_center()
            .child(
                div()
                    .id(part("title"))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::sm())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if dimmed {
                        color::text_secondary()
                    } else {
                        color::text()
                    })
                    .child(title.clone())
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
            )
            .child(corner);
        let second = h_flex()
            .w_full()
            .min_w_0()
            .h(text::xs() * 1.5)
            .gap(space::s2())
            .items_center()
            .text_size(text::xs())
            .text_color(color::text_tertiary())
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(space::s2())
                    .items_center()
                    .children(details),
            )
            .children(ends);
        h_flex()
            .id(id.clone())
            .role(Role::Button)
            .aria_label(title)
            .test_support()
            .relative()
            .w_full()
            .min_w_0()
            .items_start()
            .px(space::s2() + space::s1())
            .py(space::s1() * 1.5)
            .gap(space::s2())
            .rounded(radius::LG)
            .cursor_pointer()
            .hover(|row| row.bg(color::hover()))
            .active(|row| row.bg(color::pressed()))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(radius::LG)
                    .bg(color::raised())
                    .with_spring(part("selected"), snap(on(selected)), |fill, v| {
                        fill.opacity(v.clamp(0., 1.))
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .mt(tokens::github::ROW_ICON_DROP)
                    .size(tokens::github::ROW_ICON)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(mark),
            )
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(first)
                    .child(second),
            )
    }
}

/// A small button inside a row; its click never opens the row.
pub(crate) fn row_button(
    id: impl Into<SharedString>,
    name: &'static str,
    icon: Lucide,
) -> ObservedElement<Stateful<Div>> {
    div()
        .id(id.into())
        .role(Role::Button)
        .aria_label(name)
        .test_support()
        .flex_shrink_0()
        .size(size::row_button())
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius::SM)
        .text_color(color::text_secondary())
        .hover(|button| button.bg(color::selected()).text_color(color::text()))
        .active(|button| button.bg(color::pressed()))
        .tooltip(move |window, cx| Tooltip::new(name).build(window, cx))
        .child(Icon::new(icon).size(size::icon_xs()))
}
