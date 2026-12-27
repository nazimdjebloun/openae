//! A menu of actions that opens at a point: one compact column over a fill
//! that slides to the row under the pointer or the arrow keys.
//!
//! The owner keeps the [`ActionMenu`] while it is open, paints it with
//! [`menu_at`] and drops it on [`gpui_kit::DismissEvent`]. gpui-component's
//! `PopupMenu` serves the other menus; this one exists for the rows it can't
//! draw: several quick choices on one line, and a fill that moves.

use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Context, DismissEvent, Entity, EventEmitter,
    FocusHandle, Focusable, KeyDownEvent, Pixels, Point, Role, SharedString, TestSupportExt as _,
    Window, anchored, deferred, div, ease_out_quint, point, px,
};

use gpui_kit::base::ElementExt as _;

use crate::ui::glyph::{on, quick};
use crate::ui::tokens::{color, motion, radius, space, text};

/// One row's height, and the room a line between groups takes.
const ROW: f32 = 28.;
const RULE: f32 = 9.;
/// The room around the rows.
const PAD: f32 = 4.;

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

/// One quick choice on a row of several.
struct Choice {
    label: SharedString,
    /// What it means in words, for assistive technology.
    name: SharedString,
    run: Run,
}

enum Entry {
    Action {
        icon: Lucide,
        label: SharedString,
        danger: bool,
        run: Run,
    },
    /// A label with a few answers beside it.
    Choices {
        icon: Lucide,
        label: SharedString,
        choices: Vec<Choice>,
    },
    Rule,
}

impl Entry {
    fn height(&self) -> f32 {
        match self {
            Self::Rule => RULE,
            _ => ROW,
        }
    }
}

/// See the module's docs.
pub struct ActionMenu {
    entries: Vec<Entry>,
    /// The row under the pointer or the arrow keys.
    current: Option<usize>,
    /// The picked answer on a row of choices.
    choice: usize,
    focus: FocusHandle,
}

impl EventEmitter<DismissEvent> for ActionMenu {}

impl Focusable for ActionMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ActionMenu {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            entries: Vec::new(),
            current: None,
            choice: 0,
            focus: cx.focus_handle(),
        }
    }

    pub fn action(
        mut self,
        icon: Lucide,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.entries.push(Entry::Action {
            icon,
            label: label.into(),
            danger: false,
            run: Rc::new(run),
        });
        self
    }

    /// An [`action`](Self::action) that throws something away.
    pub fn danger(
        mut self,
        icon: Lucide,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.entries.push(Entry::Action {
            icon,
            label: label.into(),
            danger: true,
            run: Rc::new(run),
        });
        self
    }

    /// A row whose answers sit on it: each one's short label, its name in
    /// words, and what it picks.
    pub fn choices<T: Copy + 'static>(
        mut self,
        icon: Lucide,
        label: impl Into<SharedString>,
        choices: impl IntoIterator<Item = (&'static str, &'static str, T)>,
        run: impl Fn(T, &mut Window, &mut App) + 'static,
    ) -> Self {
        let run = Rc::new(run);
        self.entries.push(Entry::Choices {
            icon,
            label: label.into(),
            choices: choices
                .into_iter()
                .map(|(label, name, value)| {
                    let run = run.clone();
                    Choice {
                        label: label.into(),
                        name: name.into(),
                        run: Rc::new(move |window, cx| run(value, window, cx)),
                    }
                })
                .collect(),
        });
        self
    }

    /// A line between groups.
    pub fn rule(mut self) -> Self {
        self.entries.push(Entry::Rule);
        self
    }

    /// Closes the menu, then runs `run`: what it opens takes the focus.
    fn pick(&mut self, run: Run, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
        window.defer(cx, move |window, cx| run(window, cx));
    }

    /// Moves to the next row that can be picked, wrapping at the ends.
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.entries.len();
        let mut at = self.current;
        for _ in 0..count {
            let next = match (at, forward) {
                (None, true) => 0,
                (None, false) => count - 1,
                (Some(ix), true) => (ix + 1) % count,
                (Some(ix), false) => (ix + count - 1) % count,
            };
            at = Some(next);
            if !matches!(self.entries[next], Entry::Rule) {
                break;
            }
        }
        self.current = at;
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let choices = match self.current.and_then(|ix| self.entries.get(ix)) {
            Some(Entry::Choices { choices, .. }) => choices.len(),
            _ => 0,
        };
        match event.keystroke.key.as_str() {
            "escape" => cx.emit(DismissEvent),
            "down" => self.step(true, cx),
            "up" => self.step(false, cx),
            "right" if choices > 0 => {
                self.choice = (self.choice + 1) % choices;
                cx.notify();
            }
            "left" if choices > 0 => {
                self.choice = (self.choice + choices - 1) % choices;
                cx.notify();
            }
            "enter" | "space" => {
                let run = match self.current.and_then(|ix| self.entries.get(ix)) {
                    Some(Entry::Action { run, .. }) => run.clone(),
                    Some(Entry::Choices { choices, .. }) => {
                        choices[self.choice.min(choices.len() - 1)].run.clone()
                    }
                    _ => return,
                };
                self.pick(run, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn row(&self, ix: usize, entry: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let current = self.current == Some(ix);
        let base = h_flex()
            .id(("menu-row", ix))
            .relative()
            .h(px(ROW))
            .w_full()
            .flex_shrink_0()
            .px(px(8.))
            .gap(space::s2())
            .items_center()
            .rounded(radius::MD)
            .text_size(text::sm())
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over && this.current != Some(ix) {
                    this.current = Some(ix);
                    cx.notify();
                }
            }));
        let mark = |icon: Lucide, tint| {
            Icon::new(icon)
                .size(px(13.))
                .flex_shrink_0()
                .text_color(tint)
        };
        match entry {
            Entry::Rule => div()
                .h(px(RULE))
                .w_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                // A hairline can't be told from the menu's own fill.
                .child(div().h(px(1.)).w_full().bg(color::separator()))
                .into_any_element(),
            Entry::Action {
                icon,
                label,
                danger,
                run,
            } => {
                let run = run.clone();
                let ink = match (danger, current) {
                    (true, true) => color::danger(),
                    (false, true) => color::text(),
                    _ => color::text_secondary(),
                };
                base.role(Role::MenuItem)
                    .aria_label(label.clone())
                    .test_support()
                    .cursor_pointer()
                    .text_color(if *danger && current {
                        color::danger()
                    } else {
                        color::text()
                    })
                    .active(|row| row.bg(color::pressed()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pick(run.clone(), window, cx);
                    }))
                    .child(mark(*icon, ink))
                    .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                    .into_any_element()
            }
            Entry::Choices {
                icon,
                label,
                choices,
            } => base
                .pr(px(4.))
                .text_color(color::text())
                .child(mark(
                    *icon,
                    if current {
                        color::text()
                    } else {
                        color::text_secondary()
                    },
                ))
                .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .children(choices.iter().enumerate().map(|(at, choice)| {
                            let run = choice.run.clone();
                            let picked = current && self.choice == at;
                            div()
                                .id(("menu-choice", at))
                                .role(Role::MenuItem)
                                .aria_label(choice.name.clone())
                                .test_support()
                                .h(px(20.))
                                .min_w(px(24.))
                                .px(px(4.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .cursor_pointer()
                                .text_size(text::xs())
                                .text_color(if picked {
                                    color::text()
                                } else {
                                    color::text_secondary()
                                })
                                .when(picked, |choice| choice.bg(color::selected()))
                                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                                    if *over && this.choice != at {
                                        this.choice = at;
                                        cx.notify();
                                    }
                                }))
                                .active(|choice| choice.bg(color::pressed()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.pick(run.clone(), window, cx);
                                }))
                                .child(choice.label.clone())
                        })),
                )
                .into_any_element(),
        }
    }
}

impl Render for ActionMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let top: f32 = self.entries[..self.current.unwrap_or(0)]
            .iter()
            .map(Entry::height)
            .sum();
        let rows = self
            .entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| self.row(ix, entry, cx))
            .collect::<Vec<_>>();
        v_flex()
            .id("action-menu")
            .role(Role::Menu)
            .track_focus(&self.focus)
            .occlude()
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .relative()
            .w(px(224.))
            .p(px(PAD))
            .rounded(radius::LG)
            .border_1()
            .border_color(color::border())
            .bg(color::overlay())
            .shadow_lg()
            .child(
                div()
                    .absolute()
                    .left(px(PAD))
                    .right(px(PAD))
                    .h(px(ROW))
                    .rounded(radius::MD)
                    .bg(color::hover())
                    // Nothing is lit until the pointer or a key picks a row.
                    .opacity(on(self.current.is_some()))
                    .with_spring(
                        "menu-fill",
                        quick(top + PAD).with_epsilon(0.05),
                        |fill, top| fill.top(px(top)),
                    ),
            )
            .children(rows)
            // Picking an item acts on a selection behind the menu; the press
            // must not clear it before the action runs.
            .keep_text_selection("action-menu-keep-selection")
            .with_animation(
                "menu-in",
                Animation::new(motion::menu()).with_easing(ease_out_quint()),
                |menu, t| menu.top(px(-6. * (1. - t))).opacity(t),
            )
    }
}

/// `menu` painted over everything at `at`, kept inside the window. Nothing
/// under it answers the pointer while it is open, so no tooltip opens beside
/// or over it; a click elsewhere only closes it.
pub fn menu_at(menu: &Entity<ActionMenu>, at: Point<Pixels>, window: &Window) -> AnyElement {
    let viewport = window.viewport_size();
    deferred(
        anchored().position(point(px(0.), px(0.))).child(
            div().w(viewport.width).h(viewport.height).occlude().child(
                anchored()
                    .position(at)
                    .snap_to_window_with_margin(px(8.))
                    .child(menu.clone()),
            ),
        ),
    )
    .with_priority(1)
    .into_any_element()
}
