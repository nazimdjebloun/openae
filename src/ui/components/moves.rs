//! Small controls that answer a click by moving: the chevron that turns, the
//! copy button that becomes a check, the button that fills while it is held.
//!
//! Each follows its state through a spring, so a second click part way
//! through turns the motion around from where it is.

use std::f32::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt as _, AnyElement, App, ClipboardItem, ElementId, Entity, FontWeight, IntoElement,
    MouseButton, Pixels, Rgba, Role, SharedString, SpringAnimation, SpringConfig, SpringPlayback,
    TestSupportExt as _, Transformation, Window, canvas, div, px, radians, relative,
    size as size_of,
};

use crate::ui::glyph::{on, pop, quick, still, swap};
use crate::ui::tokens::{color, radius, text};

/// How long a finished action says so before it goes back.
const SETTLE: Duration = Duration::from_millis(1600);
/// How long a [`HoldButton`] must be held.
const HOLD: Duration = Duration::from_millis(700);
/// Fills in about [`HOLD`], and drains as fast when let go.
const HOLD_SPRING: SpringConfig = SpringConfig::new(70., 16.7, 1.);

/// The mark of something that folds: a chevron that turns a quarter as it
/// opens.
pub fn chevron(id: impl Into<ElementId>, open: bool) -> AnyElement {
    div()
        .flex_shrink_0()
        .size(px(12.))
        .with_spring(id, pop(on(open)), |slot, v| {
            slot.child(
                Icon::new(Lucide::ChevronRight)
                    .size(px(12.))
                    .text_color(color::text_tertiary())
                    .transform(Transformation::rotate(radians(v * FRAC_PI_2))),
            )
        })
        .into_any_element()
}

/// How long content that folds away stays drawn: until the fold has settled.
const FOLDED: Duration = Duration::from_millis(300);

/// What an [`unfold`] remembers between frames.
#[derive(Default)]
struct Fold {
    open: bool,
    /// When it last turned.
    turned: Option<Instant>,
    /// The content's own height, as last laid out.
    height: Pixels,
}

/// Content that unfolds to its own height and folds back over itself.
/// `child` is only built while there is something of it to see.
pub fn unfold(
    id: impl Into<SharedString>,
    open: bool,
    window: &mut Window,
    cx: &mut App,
    child: impl FnOnce(&mut Window, &mut App) -> AnyElement,
) -> AnyElement {
    let id = id.into();
    let state = window.use_keyed_state(SharedString::from(format!("fold:{id}")), cx, |_, _| Fold {
        open,
        ..Fold::default()
    });
    let (height, leaving) = state.update(cx, |fold, _| {
        if fold.open != open {
            fold.open = open;
            fold.turned = Some(Instant::now());
        }
        let leaving = !open && fold.turned.is_some_and(|at| at.elapsed() < FOLDED);
        (fold.height, leaving)
    });
    let content = (open || leaving).then(|| {
        div()
            .relative()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .child(child(window, cx))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        state.update(cx, |fold, _| fold.height = bounds.size.height);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
    });
    v_flex()
        .w_full()
        .min_w_0()
        .children(content)
        .with_spring(id, quick(on(open)).with_epsilon(0.002), move |fold, v| {
            let v = v.clamp(0., 1.);
            // Open, it is as tall as what it holds, which may still grow.
            if v > 0.995 {
                fold
            } else {
                fold.overflow_hidden().h(height * v).opacity(v)
            }
        })
        .into_any_element()
}

/// A retry arrow that has turned once for each of `turns`.
pub fn retry_icon(id: impl Into<ElementId>, turns: usize, size: f32, tint: Rgba) -> AnyElement {
    div()
        .flex_shrink_0()
        .size(px(size))
        .with_spring(id, pop(turns as f32), move |slot, turns| {
            slot.child(
                Icon::new(Lucide::RotateCw)
                    .size(px(size))
                    .text_color(tint)
                    .transform(Transformation::rotate(radians(turns * TAU))),
            )
        })
        .into_any_element()
}

/// Two icons in one place, the second springing in as the first shrinks.
pub fn icon_swap(
    id: impl Into<ElementId>,
    off: (Lucide, Rgba),
    lit: (Lucide, Rgba),
    showing: bool,
    size: f32,
) -> AnyElement {
    let face = move |(icon, tint): (Lucide, Rgba), v: f32| {
        let scale = 0.4 + 0.6 * v;
        (v > 0.02).then(|| {
            Icon::new(icon)
                .absolute()
                .top_0()
                .left_0()
                .size(px(size))
                .text_color(tint.opacity(v.min(1.)))
                .transform(Transformation::scale(size_of(scale, scale)))
        })
    };
    div()
        .relative()
        .flex_shrink_0()
        .size(px(size))
        .with_spring(id, pop(on(showing)), move |slot, v| {
            slot.children(face(off, 1. - v)).children(face(lit, v))
        })
        .into_any_element()
}

/// Runs `then` on `state` after `wait`.
fn after<T: 'static>(
    state: &Entity<T>,
    wait: Duration,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(&mut T) + 'static,
) {
    let state = state.downgrade();
    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(wait).await;
            state
                .update(cx, |state, cx| {
                    then(state);
                    cx.notify();
                })
                .ok();
        })
        .detach();
}

/// A button that copies `text` and shows a check for a moment.
#[derive(IntoElement)]
pub struct CopyButton {
    id: ElementId,
    text: Rc<dyn Fn(&App) -> String>,
    tooltip: SharedString,
    icon: Lucide,
}

impl CopyButton {
    /// For what isn't the thing's own text, such as a link to it.
    pub fn icon(mut self, icon: Lucide) -> Self {
        self.icon = icon;
        self
    }
}

/// See [`CopyButton`]. `text` is asked for at the click.
pub fn copy_button(
    id: impl Into<ElementId>,
    tooltip: impl Into<SharedString>,
    text: impl Fn(&App) -> String + 'static,
) -> CopyButton {
    CopyButton {
        id: id.into(),
        text: Rc::new(text),
        tooltip: tooltip.into(),
        icon: Lucide::Copy,
    }
}

/// Whether the button is showing its check, and which press put it there.
#[derive(Default)]
struct Copied {
    showing: bool,
    turn: usize,
}

impl RenderOnce for CopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(
            SharedString::from(format!("copied:{:?}", self.id)),
            cx,
            |_, _| Copied::default(),
        );
        let showing = state.read(cx).showing;
        let tooltip = if showing {
            "Copied".into()
        } else {
            self.tooltip.clone()
        };
        let text = self.text;
        div()
            .id(self.id)
            .test_support()
            .role(Role::Button)
            .aria_label(self.tooltip)
            .tab_index(0)
            .flex_shrink_0()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius::MD)
            .cursor_pointer()
            .focus_visible(|button| button.bg(color::selected()))
            .hover(|button| button.bg(color::hover()))
            .active(|button| button.bg(color::pressed()))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                cx.write_to_clipboard(ClipboardItem::new_string(text(cx)));
                let turn = state.update(cx, |state, cx| {
                    state.showing = true;
                    state.turn += 1;
                    cx.notify();
                    state.turn
                });
                after(&state, SETTLE, window, cx, move |state| {
                    if state.turn == turn {
                        state.showing = false;
                    }
                });
            })
            .child(icon_swap(
                "copy-icon",
                (self.icon, color::text_secondary()),
                (Lucide::Check, color::success()),
                showing,
                13.,
            ))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
    }
}

type OnDone = Rc<dyn Fn(&mut Window, &mut App)>;

/// A destructive button that has to be held: it fills while it is, and
/// drains when let go early. Nothing is asked afterwards.
#[derive(IntoElement)]
pub struct HoldButton {
    id: ElementId,
    label: SharedString,
    icon: Lucide,
    on_done: OnDone,
}

impl HoldButton {
    /// What it shows instead of the discard arrow.
    pub fn icon(mut self, icon: Lucide) -> Self {
        self.icon = icon;
        self
    }
}

/// See [`HoldButton`].
pub fn hold_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_done: impl Fn(&mut Window, &mut App) + 'static,
) -> HoldButton {
    HoldButton {
        id: id.into(),
        label: label.into(),
        icon: Lucide::Undo2,
        on_done: Rc::new(on_done),
    }
}

/// How far a [`HoldButton`] is, and which press got it there.
#[derive(Default)]
struct Hold {
    holding: bool,
    done: bool,
    turn: usize,
}

impl RenderOnce for HoldButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(
            SharedString::from(format!("hold:{:?}", self.id)),
            cx,
            |_, _| Hold::default(),
        );
        let (holding, done) = {
            let state = state.read(cx);
            (state.holding, state.done)
        };
        let danger = color::danger();
        let label: SharedString = if done {
            "Done".into()
        } else {
            self.label.clone()
        };
        let let_go = {
            let state = state.clone();
            move |_: &gpui_kit::MouseUpEvent, _: &mut Window, cx: &mut App| {
                state.update(cx, |state, cx| {
                    if state.holding {
                        state.holding = false;
                        state.turn += 1;
                        cx.notify();
                    }
                });
            }
        };
        let on_done = self.on_done;
        h_flex()
            .id(self.id)
            .test_support()
            .role(Role::Button)
            .aria_label(self.label)
            .relative()
            .overflow_hidden()
            .flex_shrink_0()
            .h(px(24.))
            .px(px(8.))
            .gap(px(5.))
            .items_center()
            .rounded(radius::MD)
            .bg(danger.opacity(0.1))
            .text_size(text::xs())
            .font_weight(FontWeight::MEDIUM)
            .text_color(danger)
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|button| button.bg(danger.opacity(0.16)))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                if state.read(cx).done {
                    return;
                }
                let turn = state.update(cx, |state, cx| {
                    state.holding = true;
                    state.turn += 1;
                    cx.notify();
                    state.turn
                });
                let (state, on_done) = (state.downgrade(), on_done.clone());
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor().timer(HOLD).await;
                        let finished = state
                            .update(cx, |state, cx| {
                                if !state.holding || state.turn != turn {
                                    return false;
                                }
                                state.holding = false;
                                state.done = true;
                                cx.notify();
                                true
                            })
                            .unwrap_or(false);
                        if !finished {
                            return;
                        }
                        cx.update(|window, cx| on_done(window, cx)).ok();
                        cx.background_executor().timer(SETTLE).await;
                        state
                            .update(cx, |state, cx| {
                                state.done = false;
                                cx.notify();
                            })
                            .ok();
                    })
                    .detach();
            })
            .on_mouse_up(MouseButton::Left, let_go.clone())
            .on_mouse_up_out(MouseButton::Left, let_go)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .rounded(radius::MD)
                    .bg(danger.opacity(0.3))
                    .with_spring(
                        "hold-fill",
                        SpringAnimation::new(HOLD_SPRING)
                            .to(on(holding || done))
                            .playback(if still() {
                                SpringPlayback::Completed
                            } else {
                                SpringPlayback::Running
                            }),
                        |fill, v| fill.w(relative(v.clamp(0., 1.))),
                    ),
            )
            .child(icon_swap(
                "hold-icon",
                (self.icon, danger),
                (Lucide::Check, danger),
                done,
                12.,
            ))
            .child(swap(format!("hold-label-{label}"), label))
    }
}
