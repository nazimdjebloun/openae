//! The permission chooser: how much the agent may do without asking.
//!
//! Each provider names and defines its own modes, so the list is always the
//! one of the provider the next message goes to, and changes along with it.
//! The icon and its color say how far a mode reaches, the same way for every
//! provider: the closer to red, the less you are asked.

use agent::ModeAccess;
use agent::events::AgentKindRef;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{Icon, Selectable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, Context, Div, Entity, FocusHandle,
    FontWeight, Hsla, IntoElement, KeyDownEvent, Pixels, Render, RenderOnce, Rgba, Role,
    SharedString, Stateful, WeakEntity, Window, div, ease_out_quint, px,
};

use crate::chat::store::{ChatStore, HarnessKind, ModeChoice};
use crate::chat::ui::composer;
use crate::ui::components::InteractionExt as _;
use crate::ui::glyph::quick;
use crate::ui::tokens;
use crate::ui::tokens::{color, motion, radius, size, space, text};

const WIDTH: Pixels = px(196.);
/// One mode's line, and the room around them.
const ROW: f32 = 28.;
const PAD: f32 = 4.;

/// How a mode of this reach looks.
fn face(access: Option<ModeAccess>) -> (IconName, Rgba) {
    match access {
        Some(ModeAccess::ReadOnly) => (IconName::Eye, color::info()),
        Some(ModeAccess::Ask) => (IconName::ShieldCheck, color::success()),
        Some(ModeAccess::Edits) => (IconName::SquarePen, color::accent()),
        Some(ModeAccess::Auto) => (IconName::Zap, color::warning()),
        Some(ModeAccess::Full) => (IconName::ShieldAlert, color::danger()),
        None => (IconName::Bot, color::text_secondary()),
    }
}

/// Agents are often named in lowercase ("build"); a label is not.
pub(crate) fn mode_name(mode: &AgentKindRef) -> SharedString {
    let mut chars = mode.name.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect::<String>())
        .unwrap_or_default()
        .into()
}

/// Which of a provider's two independent controls this picker changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeAxis {
    /// The agent/session mode (Agent, Plan, Ask, ...).
    Agent,
    /// The separate permission mode (Ask, Auto, Always-approve), when the
    /// provider has one.
    Permission,
}

/// The composer's permission pill and its popup, bound to one conversation.
pub struct ModePicker {
    axis: ModeAxis,
    open: bool,
    store: Entity<ChatStore>,
    conversation_id: String,
    /// The popup's own focus, and its list's, which takes the keys.
    focus: FocusHandle,
    list_focus: FocusHandle,
    /// The row the arrow keys are on.
    cursor: usize,
    composer_input: Entity<TextareaState>,
}

impl ModePicker {
    /// A chooser for the agent/session mode of `conversation_id`, opened from
    /// the composer around `composer_input`.
    pub fn new(
        store: Entity<ChatStore>,
        conversation_id: String,
        composer_input: Entity<TextareaState>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::for_axis(ModeAxis::Agent, store, conversation_id, composer_input, cx)
    }

    /// A chooser for the separate permission mode of `conversation_id`.
    pub fn permission(
        store: Entity<ChatStore>,
        conversation_id: String,
        composer_input: Entity<TextareaState>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::for_axis(
            ModeAxis::Permission,
            store,
            conversation_id,
            composer_input,
            cx,
        )
    }

    fn for_axis(
        axis: ModeAxis,
        store: Entity<ChatStore>,
        conversation_id: String,
        composer_input: Entity<TextareaState>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            axis,
            open: false,
            store,
            conversation_id,
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle(),
            cursor: 0,
            composer_input,
        }
    }

    /// Whether this picker's popup is open right now.
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    fn choice(&self, cx: &App) -> Option<ModeChoice> {
        // They are an agent's own, and none is picked yet.
        let store = self.store.read(cx);
        if store.needs_model(&self.conversation_id) {
            return None;
        }
        let choice = match self.axis {
            ModeAxis::Agent => store.mode_choice(&self.conversation_id),
            ModeAxis::Permission => store.permission_choice(&self.conversation_id),
        };
        choice.filter(|choice| !choice.modes.is_empty())
    }

    /// What the mode in use lets the agent do, for the line under the
    /// composer, in its color once it stops asking for some things. While
    /// the popup is open it speaks of the mode being looked at.
    pub(crate) fn note(&self, cx: &App) -> Option<(SharedString, Rgba)> {
        let choice = self.choice(cx)?;
        let mode = if self.open {
            choice.modes.get(self.cursor)?
        } else {
            &choice.current
        };
        let description = mode.description.trim();
        let words = if description.is_empty() {
            mode_name(mode)
        } else {
            description.to_owned().into()
        };
        let tint = match mode.access {
            Some(access) if access >= ModeAccess::Auto => face(mode.access).1,
            _ => color::text_tertiary(),
        };
        Some((words, tint))
    }

    pub(crate) fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open;
        if open {
            self.cursor = self
                .choice(cx)
                .and_then(|choice| {
                    choice
                        .modes
                        .iter()
                        .position(|mode| mode.id == choice.current.id)
                })
                .unwrap_or(0);
            window.focus(&self.list_focus, cx);
        } else {
            use gpui_kit::Focusable as _;
            let composer = self.composer_input.read(cx).focus_handle(cx);
            window.focus(&composer, cx);
        }
        cx.notify();
    }

    fn pick(&mut self, mode: AgentKindRef, window: &mut Window, cx: &mut Context<Self>) {
        let conversation_id = self.conversation_id.clone();
        let axis = self.axis;
        self.store.update(cx, |store, cx| match axis {
            ModeAxis::Agent => store.set_mode(&conversation_id, mode, cx),
            ModeAxis::Permission => store.set_permission(&conversation_id, mode, cx),
        });
        self.set_open(false, window, cx);
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(choice) = self.choice(cx) else {
            return;
        };
        let count = choice.modes.len();
        match event.keystroke.key.as_str() {
            "down" => self.cursor = (self.cursor + 1) % count,
            "up" => self.cursor = (self.cursor + count - 1) % count,
            "home" => self.cursor = 0,
            "end" => self.cursor = count - 1,
            "enter" | "space" => {
                if let Some(mode) = choice.modes.get(self.cursor) {
                    self.pick(mode.clone(), window, cx);
                }
            }
            "escape" => self.set_open(false, window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// When a mode picked now takes effect, unless that is right away.
    fn timing(&self, choice: &ModeChoice, cx: &App) -> Option<SharedString> {
        let store = self.store.read(cx);
        if store.staged_provider(&self.conversation_id).is_some() {
            return Some(
                format!(
                    "Applies when the conversation moves to {}.",
                    choice.provider.label()
                )
                .into(),
            );
        }
        let working = store.live(&self.conversation_id).is_some_and(|live| {
            live.execution
                .as_ref()
                .is_some_and(|execution| execution.state.is_active())
        });
        (working && choice.provider != HarnessKind::Claude)
            .then(|| "Applies from your next message.".into())
    }
}

impl Render for ModePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(choice) = self.choice(cx) else {
            return div().into_any_element();
        };
        let this = cx.weak_entity();
        let list_focus = self.list_focus.clone();
        let cursor = self.cursor;
        let timing = self.timing(&choice, cx);
        let offset = composer::popup_offset(Some(&self.composer_input), cx);
        let axis = self.axis;
        Popover::new(match axis {
            ModeAxis::Agent => "mode-picker",
            ModeAxis::Permission => "permission-picker",
        })
        .anchor(Anchor::BottomLeft)
        .offset(offset)
        .p_0()
        .rounded(radius::LG)
        .open(self.open)
        .track_focus(&self.focus)
        .on_open_change({
            let this = this.clone();
            move |open, window, cx| {
                this.update(cx, |picker, cx| picker.set_open(*open, window, cx))
                    .ok();
            }
        })
        .trigger(ModePill {
            axis,
            open: self.open,
            mode: choice.current.clone(),
        })
        .content(move |_, _, _| popup(&this, &list_focus, &choice, cursor, timing.clone(), axis))
        .into_any_element()
    }
}

/// The popup: one line per mode, over a fill that slides to the one under
/// the pointer or the arrow keys. What that mode means is under the composer.
fn popup(
    this: &WeakEntity<ModePicker>,
    focus: &FocusHandle,
    choice: &ModeChoice,
    cursor: usize,
    timing: Option<SharedString>,
    axis: ModeAxis,
) -> AnyElement {
    let keys = this.clone();
    v_flex()
        .relative()
        .w(WIDTH)
        .overflow_hidden()
        .track_focus(focus)
        .on_key_down(move |event, window, cx| {
            keys.update(cx, |picker, cx| picker.on_key(event, window, cx))
                .ok();
        })
        .child(
            div()
                .id("mode-list")
                .role(Role::ListBox)
                .max_h(px(ROW * 10. + PAD * 2.))
                .overflow_y_scroll()
                .p(px(PAD))
                .child(
                    v_flex()
                        .relative()
                        .w_full()
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .h(px(ROW))
                                .rounded(radius::MD)
                                .bg(color::hover())
                                .with_spring(
                                    "mode-fill",
                                    quick(cursor as f32 * ROW).with_epsilon(0.05),
                                    |fill, top| fill.top(px(top)),
                                ),
                        )
                        .children(choice.modes.iter().enumerate().map(|(index, mode)| {
                            mode_row(
                                this.clone(),
                                index,
                                mode,
                                mode.id == choice.current.id,
                                axis,
                            )
                        })),
                ),
        )
        .when_some(timing, |popup, timing| {
            popup.child(
                div()
                    .px(space::s3())
                    .pb(space::s2())
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(timing),
            )
        })
        .with_animation(
            "mode-picker-enter",
            Animation::new(motion::menu()).with_easing(ease_out_quint()),
            |popup, delta| popup.opacity(delta).top(motion::SLIDE * (1. - delta)),
        )
        .into_any_element()
}

fn mode_row(
    this: WeakEntity<ModePicker>,
    index: usize,
    mode: &AgentKindRef,
    selected: bool,
    axis: ModeAxis,
) -> Stateful<Div> {
    let (icon, tint) = face(mode.access);
    let name = mode_name(mode);
    let picked = mode.clone();
    let hovered = this.clone();
    h_flex()
        .id((
            match axis {
                ModeAxis::Agent => "mode-row",
                ModeAxis::Permission => "permission-row",
            },
            index,
        ))
        .role(Role::ListBoxOption)
        .aria_label(name.clone())
        .aria_selected(selected)
        .flex_shrink_0()
        .w_full()
        .min_w_0()
        .h(px(ROW))
        .px(space::s2())
        .gap(space::s2())
        .items_center()
        .rounded(radius::MD)
        .cursor_pointer()
        .active(|row| row.bg(color::pressed()))
        .on_hover(move |over, _, cx| {
            if *over {
                hovered
                    .update(cx, |picker, cx| {
                        if picker.cursor != index {
                            picker.cursor = index;
                            cx.notify();
                        }
                    })
                    .ok();
            }
        })
        .on_click(move |_, window, cx| {
            this.update(cx, |picker, cx| picker.pick(picked.clone(), window, cx))
                .ok();
        })
        .child(
            Icon::new(icon)
                .size(size::icon_md())
                .flex_shrink_0()
                .text_color(tint),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text::sm())
                // The one that never asks says so in its name too.
                .text_color(if mode.access == Some(ModeAccess::Full) {
                    color::danger()
                } else {
                    color::text()
                })
                .child(name),
        )
        .when(selected, |row| {
            row.child(
                Icon::new(IconName::Check)
                    .size(size::icon_sm())
                    .flex_shrink_0()
                    .text_color(color::accent()),
            )
        })
}

/// The pill in the composer: the mode in use, in its color once it stops
/// asking for some things.
#[derive(IntoElement)]
struct ModePill {
    axis: ModeAxis,
    open: bool,
    mode: AgentKindRef,
}

impl Selectable for ModePill {
    fn selected(self, _: bool) -> Self {
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }

    fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    fn is_open(&self) -> bool {
        self.open
    }
}

impl RenderOnce for ModePill {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (icon, tint) = face(self.mode.access);
        let loud = self
            .mode
            .access
            .is_some_and(|access| access >= ModeAccess::Auto);
        let name = mode_name(&self.mode);
        let (id, aria) = match self.axis {
            ModeAxis::Agent => ("mode-pill", format!("Mode: {name}")),
            ModeAxis::Permission => ("permission-pill", format!("Permission mode: {name}")),
        };
        h_flex()
            .id(id)
            .role(Role::Button)
            .aria_label(aria)
            .flex_shrink_0()
            .max_w(tokens::chat::MODE_PILL)
            .h(size::chat_action())
            .px(space::s2())
            .gap(space::s1())
            .items_center()
            .rounded(radius::LG)
            .bg(match (self.open, loud) {
                (true, _) => Hsla::from(color::accent()).opacity(0.12),
                (false, true) => Hsla::from(tint).opacity(0.10),
                (false, false) => Hsla::from(color::transparent()),
            })
            .when(!self.open, |pill| pill.hover_row())
            .cursor_pointer()
            .child(
                Icon::new(icon)
                    .size(size::icon_sm())
                    .flex_shrink_0()
                    .text_color(tint),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(text::sm())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if loud { tint } else { color::text_secondary() })
                    .child(name),
            )
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(size::chat_icon_xs())
                    .flex_shrink_0()
                    .text_color(color::text_tertiary()),
            )
    }
}
