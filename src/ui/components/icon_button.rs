//! Icon-only buttons. Inline ones share one component - a compact 20 px
//! rounded square, ghost at rest, with a hover highlight, a pressed shade
//! and an accent-lit selected state - so headers, rows and toolbars read as
//! the same control. The rail's buttons are the larger variant of the same
//! idea.

use std::rc::Rc;

use gpui_kit::base::motion as ui_motion;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Hsla, IntoElement,
    MouseButton, RenderOnce, Rgba, Role, SharedString, Stateful, TestSupportExt as _, Window, div,
    px,
};

use settings::SidebarSide;

use super::interaction::pressed_fill;
use crate::ui::runtime;
use crate::ui::tokens::{color, motion, radius, size, tight};

type OnClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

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
    occlude: bool,
    action: Option<Box<dyn Action>>,
    on_click: Option<OnClick>,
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
            occlude: true,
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

    /// Lets the pointer remain in the hover group around the button. Needed
    /// when controls are revealed by a parent's `group_hover`: occluding the
    /// pointer would hide them just as it reaches them.
    pub fn no_occlude(mut self) -> Self {
        self.occlude = false;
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
        let base = div().id(id).test_support();
        // Own the pointer over the button: in a title bar's drag area the
        // platform would otherwise hit-test it as caption and start a window
        // move instead of a click. Rows that reveal controls on group hover
        // opt out so reaching the button keeps the row hovered.
        let base = if self.occlude { base.occlude() } else { base };
        let base = base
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
            // A press belongs to the button, not the window: inside a title
            // bar it must not turn into a window move on a one-pixel drift.
            .on_any_mouse_down(|event, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                if event.button == MouseButton::Left {
                    gpui_kit::component::GlobalState::suppress_text_selection(cx);
                }
            })
            .child(icon)
            .tooltip(move |window, cx| tooltip_for(&tooltip, action.as_deref()).build(window, cx));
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

/// How a square on the rail stands.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RailState {
    /// Quiet until the pointer is over it.
    Rest,
    /// What it shows is on show: filled.
    Open,
    /// Nothing to act on, such as a panel while no project is open.
    Off,
}

/// What a rail square says under the pointer: its name, and the keys that do
/// the same.
pub struct RailTip {
    label: SharedString,
    action: Option<Box<dyn Action>>,
    key: usize,
    shown: bool,
}

impl RailTip {
    /// `key` names the tooltip's state: changing it drops a tooltip on show.
    /// A button that opens a window over the pointer bumps it, or the
    /// tooltip stays up, since this window never sees the pointer leave.
    pub fn new(label: impl Into<SharedString>, key: usize) -> Self {
        Self {
            label: label.into(),
            action: None,
            key,
            shown: true,
        }
    }

    /// The command the square runs, for its keys.
    pub fn action(mut self, action: impl Action) -> Self {
        self.action = Some(Box::new(action));
        self
    }

    /// No tooltip, such as while the square's own menu is open.
    pub fn hidden(mut self, hidden: bool) -> Self {
        self.shown = !hidden;
        self
    }
}

/// A button on the icon rail: one of openAE's own thin-stroke icons
/// (`assets/icons/rail-*.svg`), muted at rest and filled while its panel is
/// open. The bar at the rail's edge is the open project's alone. Built from
/// plain elements: a ghost `Button` can't dim its icon at rest.
pub fn rail_button(
    id: impl Into<ElementId>,
    icon: &'static str,
    tip: RailTip,
    state: RailState,
) -> Stateful<Div> {
    rail_button_face(
        id,
        tip,
        state,
        Icon::empty().path(icon).size(size::rail_icon()),
        false,
    )
}

/// The rail's panel buttons stacked in one bordered capsule with short
/// dividers, an inverted toolbar tray. Open items light up on the accent.
pub fn rail_tray(id: impl Into<ElementId>, children: Vec<AnyElement>) -> Stateful<Div> {
    let mut parts = Vec::with_capacity(children.len() * 2);
    for (ix, child) in children.into_iter().enumerate() {
        if ix > 0 {
            parts.push(
                div()
                    .w(size::rail_tray_divider())
                    .h(size::hairline())
                    .flex_shrink_0()
                    .my(tight::XXS)
                    .bg(color::separator())
                    .into_any_element(),
            );
        }
        parts.push(child);
    }
    v_flex()
        .id(id)
        .flex_shrink_0()
        .items_center()
        .w(size::rail_tray())
        .p(tight::XXS)
        .rounded(radius::LG)
        .bg(color::panel())
        .border_1()
        .border_color(color::border())
        .children(parts)
}

/// A [`rail_button`] for the panel capsule: a rounded row that fills the
/// capsule's inside, with an accent-tinted fill and icon while open.
pub fn rail_tray_button(
    id: impl Into<ElementId>,
    icon: &'static str,
    tip: RailTip,
    state: RailState,
) -> Stateful<Div> {
    rail_button_face(
        id,
        tip,
        state,
        Icon::empty().path(icon).size(size::rail_icon()),
        true,
    )
}

/// The short bar at the window's edge beside the open project: a child of
/// its [`rail_slot`].
pub fn rail_mark() -> Div {
    let inset = -(size::rail() - size::rail_button()) / 2.;
    let on_right = runtime::with(|runtime| runtime.rail_side == SidebarSide::Right);
    div()
        .absolute()
        .top(size::rail_button() / 2. - size::rail_mark() / 2.)
        .w(size::rail_mark_width())
        .h(size::rail_mark())
        .map(|mark| {
            if on_right {
                mark.right(inset).rounded_l(size::rail_mark_width())
            } else {
                mark.left(inset).rounded_r(size::rail_mark_width())
            }
        })
        .bg(color::accent())
}

/// The dot in the corner of a rail button whose panel has something to show,
/// such as a failed CI run. Its tooltip says what.
pub fn rail_dot(tint: Rgba) -> Div {
    div()
        .absolute()
        .top(px(5.))
        .right(px(5.))
        .size(size::rail_dot())
        .rounded_full()
        .bg(tint)
}

/// How many, in the corner of a rail button, on `fill`. Past 99 it only says
/// so.
pub fn rail_count(count: usize, fill: Rgba) -> Div {
    let words = if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    };
    div()
        .absolute()
        .top(px(1.))
        .right(px(1.))
        .h(size::rail_count())
        .min_w(size::rail_count())
        .px(size::rail_count_padding())
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(fill)
        .text_size(size::rail_count_text())
        .line_height(size::rail_count())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color::on_fill(fill))
        .child(words)
}

/// The rail's square: `content` centered, the hover and open fills, and a
/// tooltip. Rail buttons and project tiles share it so they read as one
/// column.
pub fn rail_slot(
    id: impl Into<ElementId>,
    tip: RailTip,
    state: RailState,
    content: impl IntoElement,
) -> Stateful<Div> {
    rail_button_face(id, tip, state, content, false)
}

fn rail_button_face(
    id: impl Into<ElementId>,
    tip: RailTip,
    state: RailState,
    content: impl IntoElement,
    in_tray: bool,
) -> Stateful<Div> {
    let RailTip {
        label,
        action,
        key,
        shown,
    } = tip;
    let icon_color = match state {
        RailState::Open if in_tray => color::accent(),
        RailState::Open => color::text(),
        // Secondary, not tertiary: at rail size the tertiary grey
        // nearly vanished into the panel in both appearances.
        RailState::Rest => color::text_secondary(),
        RailState::Off => color::text_disabled(),
    };
    div()
        .id(id)
        .group("rail-slot")
        .role(Role::Button)
        .aria_label(label.clone())
        .relative()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(size::rail_button())
        .rounded(if in_tray { radius::MENU } else { radius::MD })
        .text_color(icon_color)
        .when(state != RailState::Off, |button| {
            button
                .tab_index(0)
                .focus_visible(|button| button.border_2().border_color(color::accent()))
                .cursor_pointer()
                .active(|button| button.bg(color::pressed()))
        })
        .map(|button| match state {
            RailState::Open if in_tray => button.bg(Hsla::from(color::accent()).opacity(0.16)),
            RailState::Open => button.bg(color::selected()),
            RailState::Rest => {
                button.hover(|button| button.bg(color::hover()).text_color(color::text()))
            }
            RailState::Off => button,
        })
        .child(
            div()
                .id(("rail-tip", key))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(content)
                .when(shown, |target| {
                    target.tooltip(move |window, cx| {
                        tooltip_for(&label, action.as_deref()).build(window, cx)
                    })
                }),
        )
}
