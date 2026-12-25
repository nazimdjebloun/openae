//! A chat's state as one board of nine dots. Every state lights the same
//! dots its own way, so a tab's mark always takes the same room and one state
//! turns into the next in place instead of being swapped for it.
//!
//! Each has a figure of its own (a cross, a bar, a tick, a frame), so it is
//! told apart without its color or its motion. Only a state something is
//! going on in keeps moving; the others come to rest and cost nothing.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, ElementId, IntoElement, Rgba, Window, div, px,
};

use super::motion::{bump, ease_in_out, ease_out, shake, still};
use super::paint::around;
use super::pen::drawing;
use crate::ui::runtime::mix;
use crate::ui::tokens::color;

/// What a chat is doing or needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Board {
    /// Nothing going on: a dim board, its middle a little brighter.
    Idle,
    /// Rings spreading from the middle, as while thinking.
    Working,
    /// The same rings in amber: it goes on, but something went wrong.
    Retrying,
    /// A cross that knocks twice, then waits.
    Asking,
    /// A bar turning over a quarter at a time: other work goes first.
    Waiting,
    /// Three grains falling from the top row to the bottom one.
    Limit,
    /// Three dots in the middle row, taking turns.
    Queued,
    /// A cross-out that shakes as it lands.
    Failed,
    /// A closed frame.
    Stopped,
    /// A tick, put down dot by dot.
    Done,
}

/// How long one state takes to turn into the next.
const TURN: f32 = 0.32;
/// How long the longest entrance lasts, with the turn before it.
const ENTRANCE: Duration = Duration::from_millis(720);
/// The space between two dots, in the 16-unit box.
const PITCH: f32 = 4.8;

impl Board {
    /// The length of its loop in seconds; `None` for one that rests.
    fn period(self) -> Option<f32> {
        match self {
            Self::Working | Self::Retrying => Some(1.4),
            Self::Asking => Some(2.),
            Self::Waiting => Some(2.8),
            Self::Limit => Some(2.8),
            Self::Queued => Some(1.6),
            Self::Idle | Self::Failed | Self::Stopped | Self::Done => None,
        }
    }

    fn tint(self) -> Rgba {
        match self {
            Self::Working => color::success(),
            Self::Asking => color::info(),
            Self::Waiting => color::success(),
            Self::Limit | Self::Retrying => color::warning(),
            Self::Failed => color::danger(),
            Self::Done => color::done(),
            Self::Idle | Self::Queued | Self::Stopped => color::text_tertiary(),
        }
    }

    /// How bright dot `ix` is, `t` through the loop and `since` seconds after
    /// the state began.
    fn light(self, ix: usize, t: f32, since: f32) -> f32 {
        let (column, row) = (ix % 3, ix / 3);
        let (x, y) = (column as f32 - 1., row as f32 - 1.);
        match self {
            Self::Idle => {
                if ix == 4 {
                    0.6
                } else {
                    0.16
                }
            }
            Self::Working | Self::Retrying => {
                0.35 + 0.65 * bump(around(t, 0.15 + x.hypot(y) * 0.3), 0.3)
            }
            Self::Asking => {
                let knock = bump(t - 0.1, 0.09) + bump(t - 0.27, 0.09);
                let cross = column == 1 || row == 1;
                if cross {
                    0.55 + 0.6 * knock
                } else {
                    0.25 * knock
                }
            }
            Self::Waiting => {
                if ix == 4 {
                    return 0.8;
                }
                let turned = ease_in_out(t / 0.36) + ease_in_out((t - 0.5) / 0.36);
                // In eighths of a turn: the bar starts on a diagonal, and is
                // the same again after half a turn.
                let dot = y.atan2(x) / std::f32::consts::FRAC_PI_4;
                let bar = 1. + 2. * turned;
                let apart = (dot - bar + 2.).rem_euclid(4.) - 2.;
                0.9 * bump(apart, 1.1)
            }
            Self::Limit => {
                const ORDER: [f32; 3] = [1., 0., 2.];
                let fall = ((t - 0.08 - ORDER[column] * 0.2) / 0.2).clamp(0., 1.);
                // The board is turned over once the last one has landed.
                let over = ease_in_out((t - 0.84) / 0.16);
                match row {
                    0 => (1. - fall / 0.4).max(over),
                    1 => bump(fall - 0.5, 0.45),
                    _ => ((fall - 0.6) / 0.4).max(0.) * (1. - over),
                }
            }
            Self::Queued => {
                if row != 1 {
                    return 0.;
                }
                0.4 + 0.75 * bump(around(t, 0.22 + 0.17 * column as f32), 0.2)
            }
            Self::Failed => {
                if x.abs() == y.abs() {
                    1.
                } else {
                    0.
                }
            }
            Self::Stopped => {
                if ix == 4 {
                    0.
                } else {
                    0.7
                }
            }
            Self::Done => {
                const TICK: [usize; 4] = [3, 7, 5, 2];
                let Some(place) = TICK.iter().position(|&dot| dot == ix) else {
                    return 0.;
                };
                let landed = (since - 0.1 - 0.09 * place as f32) / 0.16;
                ease_out(landed) + 0.5 * bump(landed - 1., 0.9)
            }
        }
    }

    /// The light that stands for the state when motion is off.
    fn resting_light(self, ix: usize) -> f32 {
        let t = match self {
            Self::Working | Self::Retrying => 0.28,
            Self::Limit => 0.45,
            _ => 0.,
        };
        self.light(ix, t, f32::MAX)
    }

    /// How far apart the dots are: a stopped board draws in to a frame.
    fn spread(self) -> f32 {
        if self == Self::Stopped { 0.8 } else { 1. }
    }
}

/// What a board remembers: the state it shows and the one it turns from.
struct Shown {
    now: Board,
    before: Board,
    /// When it turned; `None` for the state it was first seen in.
    turned: Option<Instant>,
    turns: usize,
}

/// `state` on a board `size` pixels square. Give one place one id, whatever
/// it shows: the id is what lets a state turn into the next.
pub fn board(id: impl Into<ElementId>, state: Board, size: f32) -> BoardMark {
    BoardMark {
        id: id.into(),
        state,
        size,
    }
}

/// See [`board`].
#[derive(IntoElement)]
pub struct BoardMark {
    id: ElementId,
    state: Board,
    size: f32,
}

impl RenderOnce for BoardMark {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        draw(self.id, self.state, self.size, window, cx)
    }
}

fn draw(id: ElementId, state: Board, size: f32, window: &mut Window, cx: &mut App) -> AnyElement {
    let shown = window.use_keyed_state(id.clone(), cx, |_, _| Shown {
        now: state,
        before: state,
        turned: None,
        turns: 0,
    });
    let (before, turned, turns) = shown.update(cx, |shown, _| {
        if shown.now != state {
            shown.before = shown.now;
            shown.now = state;
            shown.turned = Some(Instant::now());
            shown.turns += 1;
        }
        (shown.before, shown.turned, shown.turns)
    });
    let slot = div().flex_shrink_0().size(px(size));
    let entering = turned.is_some_and(|at| at.elapsed() < ENTRANCE);
    if still() || (state.period().is_none() && !entering) {
        return slot
            .child(drawing(state.tint(), move |pen| {
                for ix in 0..9 {
                    dot(pen, ix, state.resting_light(ix), state.spread(), 0.);
                }
            }))
            .into_any_element();
    }
    let animation = match state.period() {
        Some(period) => Animation::new(Duration::from_secs_f32(period)).repeat_synced(),
        None => Animation::new(ENTRANCE),
    };
    slot.with_animation(
        ElementId::from((id, format!("{turns}"))),
        animation,
        move |slot, _| slot.child(turning(before, state, turned)),
    )
    .into_any_element()
}

/// The board at this moment, on its way from `before` to `now`.
fn turning(before: Board, now: Board, turned: Option<Instant>) -> impl IntoElement {
    let since = turned.map_or(f32::MAX, |at| at.elapsed().as_secs_f32());
    let along = ease_out(since / TURN);
    drawing(mix(before.tint(), now.tint(), along), move |pen| {
        let spread = before.spread() + (now.spread() - before.spread()) * along;
        let dx = if now == Board::Failed {
            1.4 * shake((since - 0.12) / 0.45)
        } else {
            0.
        };
        for ix in 0..9 {
            // The change spreads from the middle, like everything else here.
            let from_middle = ((ix % 3) as f32 - 1.).hypot((ix / 3) as f32 - 1.);
            let along = ease_out((since - from_middle * 0.05) / (TURN - 0.08));
            let old = before.light(ix, phase(before), f32::MAX);
            let new = now.light(ix, phase(now), since);
            dot(pen, ix, old + (new - old) * along, spread, dx);
        }
    })
}

fn dot(pen: &mut super::pen::Pen, ix: usize, light: f32, spread: f32, dx: f32) {
    let light = light.max(0.);
    let x = 8. + ((ix % 3) as f32 - 1.) * PITCH * spread + dx;
    let y = 8. + ((ix / 3) as f32 - 1.) * PITCH * spread;
    pen.dot(x, y, 1.05 + 0.75 * light, 0.16 + 0.84 * light.min(1.));
}

/// How far a state's loop is, by one clock for every board: two chats at work
/// move together, and a state left behind goes on from where it was.
fn phase(state: Board) -> f32 {
    static START: OnceLock<Instant> = OnceLock::new();
    let Some(period) = state.period() else {
        return 0.;
    };
    let run = START.get_or_init(Instant::now).elapsed().as_secs_f64();
    (run / f64::from(period)).fract() as f32
}
