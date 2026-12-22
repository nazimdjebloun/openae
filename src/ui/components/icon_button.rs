//! Icon-only buttons. Inline ones share one component - a compact 20 px
//! rounded square, ghost at rest, with a hover highlight, a pressed shade
//! and an accent-lit selected state - so headers, rows and toolbars read as
//! the same control. The rail's buttons are the larger variant of the same
//! idea.

use std::rc::Rc;

use gpui_kit::base::motion as ui_motion;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Hsla, IntoElement, RenderOnce,
    Rgba, Role, SharedString, Stateful, TestSupportExt as _, Window, div, px,
};

use super::interaction::pressed_fill;
use crate::ui::tokens::{color, motion, radius, size};

/// A small inline icon action, the one icon-button component used across
/// openAE. Callers add `.on_click`; `.selected(true)` keeps it lit.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: Icon,
    tooltip: SharedString,
    selected: bool,
    danger: bool,
    compact: bool,
    action: Option<Box<dyn Action>>,
    on_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>>,
}

impl IconButton {
    fn new(
        id: impl Into<ElementId>,
        icon: impl Into<Icon>,
        tooltip: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon: icon.into(),
            tooltip: tooltip.into(),
            selected: false,
            danger: false,
            compact: false,
            action: None,
            on_click: None,
        }
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Tints the hover state with the danger color, for destructive actions
    /// such as a tab's close button.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// The command the button runs, for the keys in its tooltip.
    pub fn action(mut self, action: Box<dyn Action>) -> Self {
        self.action = Some(action);
        self
    }

    /// The size that fits inside another control, such as a tab.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id.clone();
        let rest_ink = if self.danger {
            color::text_secondary()
        } else if self.selected {
            // The lit state: an on toggle reads as the accent, not just a
            // brighter grey.
            color::accent()
        } else {
            color::text_secondary()
        };
        let hover_ink = if self.danger {
            color::danger()
        } else {
            color::text()
        };
        let hover_state = window.use_keyed_state(
            SharedString::from(format!("icon-button-hover:{id:?}")),
            cx,
            |_, _| false,
        );
        let hovered = *hover_state.read(cx);
        // Ghost at rest; only a selected button keeps a fill, so an active
        // tab or toggle stands out from its neighbours.
        let rest_fill = if self.selected {
            Hsla::from(color::accent()).opacity(0.16)
        } else {
            Hsla::from(color::transparent())
        };
        let hover_fill = if self.selected {
            Hsla::from(color::accent()).opacity(0.24)
        } else {
            Hsla::from(color::pressed())
        };
        let fill = ui_motion::transition(
            SharedString::from(format!("icon-button-fill:{id:?}")),
            if hovered { hover_fill } else { rest_fill },
            ui_motion::Transition::new(motion::fast()),
            window,
            cx,
        );
        let ink = ui_motion::transition(
            SharedString::from(format!("icon-button-ink:{id:?}")),
            Hsla::from(if hovered { hover_ink } else { rest_ink }),
            ui_motion::Transition::new(motion::fast()),
            window,
            cx,
        );
        let pressed = Hsla::from(pressed_fill());
        let (side, glyph, corner) = if self.compact {
            (px(18.), px(12.), radius::MD)
        } else {
            (size::icon_button(), px(14.), radius::MENU)
        };
        let icon = self.icon.size(glyph).text_color(ink);
        let tooltip = self.tooltip.clone();
        let action = self.action;
        let base = div()
            .id(id)
            .test_support()
            .role(Role::Button)
            .aria_label(tooltip.clone())
            .tab_index(0)
            .focus_visible(|button| button.border_2().border_color(color::accent()))
            .flex_shrink_0()
            .size(side)
            .flex()
            .items_center()
            .justify_center()
            .rounded(corner)
            .bg(fill)
            .text_color(ink)
            .cursor_pointer()
            .active(move |button| button.bg(pressed))
            .on_hover(move |is_hovered: &bool, _, cx| {
                hover_state.update(cx, |hovered, cx| {
                    if *hovered != *is_hovered {
                        *hovered = *is_hovered;
                        cx.notify();
                    }
                });
            })
            .child(icon)
            .tooltip(move |window, cx| {
                tooltip_for(&tooltip, action.as_deref()).build(window, cx)
            });
        match self.on_click {
            Some(handler) => base.on_click(move |event, window, cx| handler(event, window, cx)),
            None => base,
        }
    }
}

/// A small inline action, such as closing a tab or collapsing a tree.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tooltip: impl Into<SharedString>,
) -> IconButton {
    IconButton::new(id, icon, tooltip)
}

/// An icon button that stays lit while its setting is `on`, such as a tab
/// view toggle. Takes any icon, including the full Lucide set.
pub fn toggle_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tooltip: impl Into<SharedString>,
    on: bool,
) -> IconButton {
    IconButton::new(id, icon, tooltip).selected(on)
}

/// The same icon button when it opens a dropdown menu, built on
/// gpui-component's `Button` so the menu can anchor to it. Ghost at rest,
/// like [`icon_button`]: no fill until the pointer is over it.
pub fn icon_menu_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tooltip: impl Into<SharedString>,
    cx: &App,
) -> Button {
    let variant = ButtonCustomVariant::new(cx)
        .foreground(color::text_secondary().into())
        .hover_foreground(color::text().into())
        .hover(color::pressed().into())
        .active(pressed_fill().into());
    Button::new(id)
        .icon(icon)
        .xsmall()
        .w(size::icon_button())
        .h(size::icon_button())
        .p_0()
        .custom(variant)
        .rounded(radius::MD)
        .tooltip(tooltip)
}

/// Two or more icon buttons grouped in one pill, as on a toolbar: a
/// hairline-edged track on the panel surface instead of loose buttons.
/// Give it the buttons (`ui::icon_button`s, already converted) and it
/// groups them; a lone action stays a plain button, not a tray.
pub fn icon_tray(id: impl Into<ElementId>, children: Vec<AnyElement>) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_shrink_0()
        .gap(px(2.))
        .p(px(2.))
        .items_center()
        .rounded(radius::LG)
        .bg(color::panel())
        .border_1()
        .border_color(color::border_subtle())
        .children(children)
}

/// `label`, with the keys of the command that does the same.
fn tooltip_for(label: &SharedString, action: Option<&dyn Action>) -> Tooltip {
    let tooltip = Tooltip::new(label.clone());
    match action {
        Some(action) => tooltip.action(action, Some(crate::commands::CONTEXT)),
        None => tooltip,
    }
}

/// A button on the icon rail: one of openAE's own thin-stroke icons
/// (`assets/icons/rail-*.svg`), muted at rest and lit while `selected`, with
/// a short bar at the rail's edge marking the panel that is showing. Built
/// from plain elements: a ghost `Button` can't dim its icon at rest or carry
/// the bar.
///
/// `tooltip_key` names the tooltip's state: changing it drops a tooltip on
/// show. A button that opens a window over the pointer bumps it, or the
/// tooltip stays up, since this window never sees the pointer leave.
pub fn rail_button(
    id: impl Into<ElementId>,
    icon: &'static str,
    tooltip: impl Into<SharedString>,
    selected: bool,
    tooltip_key: usize,
    show_tooltip: bool,
) -> Stateful<Div> {
    rail_slot(
        id,
        tooltip,
        selected,
        tooltip_key,
        show_tooltip,
        Icon::empty().path(icon).size(size::rail_icon()),
    )
    .when(selected, |button| button.child(rail_mark()))
}

/// The short bar at the window's edge beside what is open: a child of its
/// [`rail_slot`].
pub fn rail_mark() -> Div {
    div()
        .absolute()
        .left(-(size::rail() - size::rail_button()) / 2.)
        .top(size::rail_button() / 2. - size::rail_mark() / 2.)
        .w(size::rail_mark_width())
        .h(size::rail_mark())
        .rounded_r(size::rail_mark_width())
        .bg(color::accent())
}

/// The dot in the corner of a rail button whose panel has something to show,
/// such as changes to commit. Its tooltip says what.
pub fn rail_dot(tint: Rgba) -> Div {
    div()
        .absolute()
        .top(px(5.))
        .right(px(5.))
        .size(size::rail_dot())
        .rounded_full()
        .bg(tint)
}

/// How many, in the corner of a rail button.
pub fn rail_count(count: usize) -> Div {
    div()
        .absolute()
        .top(px(2.))
        .right(px(2.))
        .size(size::rail_count())
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(color::accent())
        .text_size(px(10.))
        .line_height(size::rail_count())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color::on_accent())
        .child(count.to_string())
}

/// The rail's square: `content` centered, the hover and selected fills, and a
/// tooltip. Rail buttons and project tiles share it so they read as one
/// column.
pub fn rail_slot(
    id: impl Into<ElementId>,
    tooltip: impl Into<SharedString>,
    selected: bool,
    tooltip_key: usize,
    show_tooltip: bool,
    content: impl IntoElement,
) -> Stateful<Div> {
    let tooltip: SharedString = tooltip.into();
    let icon_color = if selected {
        color::text()
    } else {
        // Secondary, not tertiary: at rail size the tertiary grey
        // nearly vanished into the panel in both appearances.
        color::text_secondary()
    };
    div()
        .id(id)
        .group("rail-slot")
        .role(Role::Button)
        .aria_label(tooltip.clone())
        .tab_index(0)
        .focus_visible(|button| button.border_2().border_color(color::accent()))
        .relative()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(size::rail_button())
        .rounded(radius::MD)
        .cursor_pointer()
        .text_color(icon_color)
        .map(|button| {
            if selected {
                button.bg(color::selected())
            } else {
                button.hover(|button| button.bg(color::hover()).text_color(color::text()))
            }
        })
        .active(|button| button.bg(color::pressed()))
        .child(
            div()
                .id(("rail-tip", tooltip_key))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(content)
                .when(show_tooltip, |target| {
                    target
                        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                }),
        )
}
