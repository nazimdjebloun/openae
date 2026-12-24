//! The springs, one-shots and moving text every component shares.

use std::cell::Cell;
use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Div, ElementId, HighlightStyle, IntoElement,
    Rgba, SharedString, SpringAnimation, SpringConfig, SpringPlayback, StyledText, Window, div,
    ease_out_quint, px,
};

use crate::ui::runtime;

/// Lands fast with no overshoot: selection, heights, anything with an edge.
const SNAP: SpringConfig = SpringConfig::new(620., 50., 1.);

/// Lands before it is waited for, with no overshoot: the fill that follows
/// the pointer down a menu, and content dropping open.
const QUICK: SpringConfig = SpringConfig::new(1500., 78., 1.);

/// Lands fast with a small overshoot: icons and check marks.
const POP: SpringConfig = SpringConfig::new(520., 31., 1.);

/// How long after a view was turned to what comes up still belongs to it:
/// what is read in the background a moment later as well.
const ARRIVING: Duration = Duration::from_millis(600);

thread_local! {
    /// When a window last turned to another project or panel.
    static ARRIVED: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// A window turned to another project or panel. All of it is new to the
/// screen, but nothing in it just happened: it is there at once, without the
/// entrances that point out a change.
pub fn arrive() {
    ARRIVED.set(Some(Instant::now()));
}

fn arriving() -> bool {
    ARRIVED.get().is_some_and(|at| at.elapsed() < ARRIVING)
}

/// A one-shot that points out something new: `draw` over `slot` from 0 to 1.
/// What comes up with a whole view (see [`arrive`]) starts at its end.
#[derive(IntoElement)]
pub struct Entrance<F: Fn(Div, f32) -> Div + 'static> {
    id: ElementId,
    slot: Div,
    animation: Animation,
    draw: F,
}

/// See [`Entrance`]. It plays again when `id` changes.
pub fn entrance<F: Fn(Div, f32) -> Div + 'static>(
    id: impl Into<ElementId>,
    slot: Div,
    animation: Animation,
    draw: F,
) -> Entrance<F> {
    Entrance {
        id: id.into(),
        slot,
        animation,
        draw,
    }
}

impl<F: Fn(Div, f32) -> Div + 'static> RenderOnce for Entrance<F> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Decided once, or it would start as soon as the view has arrived.
        let settled = window.use_keyed_state(self.id.clone(), cx, |_, _| Settled(arriving()));
        if settled.read(cx).0 {
            return (self.draw)(self.slot, 1.).into_any_element();
        }
        self.slot
            .with_animation(self.id, self.animation, self.draw)
            .into_any_element()
    }
}

/// Whether an [`Entrance`] came up with its view.
struct Settled(bool);

/// Whether the settings ask for reduced motion.
pub fn still() -> bool {
    runtime::with(|runtime| runtime.reduced_motion)
}

/// A one-shot's length, collapsed when motion is off.
pub fn once(ms: u64) -> Animation {
    Animation::new(Duration::from_millis(if still() { 1 } else { ms }))
}

fn spring(config: SpringConfig, target: f32) -> SpringAnimation<f32> {
    SpringAnimation::new(config)
        .to(target)
        .playback(if still() {
            SpringPlayback::Completed
        } else {
            SpringPlayback::Running
        })
}

/// A spring to `target` with no overshoot. Interrupting it keeps its speed.
pub fn snap(target: f32) -> SpringAnimation<f32> {
    spring(SNAP, target)
}

/// A quicker [`snap`], for menus and for content that drops open.
pub fn quick(target: f32) -> SpringAnimation<f32> {
    spring(QUICK, target)
}

/// A spring to `target` that overshoots a little.
pub fn pop(target: f32) -> SpringAnimation<f32> {
    spring(POP, target)
}

/// 0 or 1, for a spring that follows a switch.
pub fn on(on: bool) -> f32 {
    if on { 1. } else { 0. }
}

/// A label with a soft light passing over its letters, then a rest. The
/// letters keep their place; only their color changes. `phase`, a share of
/// the loop, keeps labels in a list from all lighting up together.
pub fn shimmer(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    base: Rgba,
    bright: Rgba,
    phase: f32,
) -> AnyElement {
    const REACH: f32 = 5.;
    let label = label.into();
    let line = div().min_w_0().truncate().text_color(base);
    if still() {
        return line.child(label).into_any_element();
    }
    line.with_animation(
        id,
        Animation::new(Duration::from_millis(2000)).repeat_synced(),
        move |line, t| {
            let t = (t + phase).fract();
            let count = label.chars().count() as f32;
            let light = -REACH + (count + 2. * REACH) * ease_in_out(t / 0.7);
            let lit = label
                .char_indices()
                .enumerate()
                .filter_map(|(ix, (at, letter))| {
                    let glow = bump(ix as f32 - light, REACH);
                    (glow > 0.01).then(|| {
                        (
                            at..at + letter.len_utf8(),
                            HighlightStyle {
                                color: Some(runtime::mix(base, bright, glow).into()),
                                ..Default::default()
                            },
                        )
                    })
                })
                .collect::<Vec<_>>();
            line.child(StyledText::new(label.clone()).with_highlights(lit))
        },
    )
    .into_any_element()
}

/// Content that rises into place whenever `key` changes, for a label or a
/// number that was just replaced.
pub fn swap(key: String, content: impl IntoElement) -> AnyElement {
    entrance(
        SharedString::from(key),
        div().relative().min_w_0().child(content),
        once(220).with_easing(ease_out_quint()),
        |slot, t| slot.top(px(5. * (1. - t))).opacity(t),
    )
    .into_any_element()
}

pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    if t < 0.5 {
        4. * t * t * t
    } else {
        1. - (-2. * t + 2.).powi(3) / 2.
    }
}

pub fn ease_out(t: f32) -> f32 {
    1. - (1. - t.clamp(0., 1.)).powi(3)
}

/// 1 at `x == 0`, falling smoothly to 0 at `width` either side.
pub fn bump(x: f32, width: f32) -> f32 {
    let x = (x / width).clamp(-1., 1.);
    (1. - x * x).powi(2)
}

/// A shake that dies out over `t` from 0 to 1.
pub fn shake(t: f32) -> f32 {
    if (0. ..1.).contains(&t) {
        (t * 3. * TAU).sin() * (1. - t).powi(2)
    } else {
        0.
    }
}
