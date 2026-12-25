//! Animated status glyphs and text, and the springs and one-shots every
//! component moves with.
//!
//! A glyph that holds still or plays once is painted as vector paths on one
//! canvas instead of being built from moving `div`s: GPUI snaps a `div` to
//! whole pixels, so a dot that travels three pixels steps through three
//! positions and reads as jitter. One that loops is a stack of pictures that
//! move without a view being drawn again (`loops.rs`).
//!
//! The glyphs share a 16-unit box, one stroke weight and one timing idea: a
//! quick move, then a rest. What an agent *does* is a 3×3 dot matrix whose
//! dots never move, only light up in a different order, so changing activity
//! never swaps the shape. What a thread *is* (waiting, failed, done) gets its
//! own silhouette, readable without the motion.

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{Animation, AnyElement, Div, ElementId, Rgba, div, px};

mod board;
mod loops;
mod motion;
mod paint;
mod pen;

pub use board::{Board, board};
pub use loops::{breathing_bar, glow};
pub use motion::{
    arrive, bump, entrance, on, once, ongoing, pop, quick, shake, short_loop, snap, still, swap,
};
pub use pen::{check, drawing};

use paint::paint;

/// One animated glyph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Glyph {
    // What the agent is doing: the dot matrix.
    /// Rings spreading from the middle.
    Think,
    /// A column sweeping side to side.
    Search,
    /// Dots lit in reading order.
    Read,
    /// A line snaking through, then clearing behind itself.
    Edit,
    /// A quick lap around the edge.
    Run,
    /// Results popping in one by one.
    Test,
    /// The grid drawing itself in.
    Compact,

    // Work with its own shape.
    /// Lines of a reply being written.
    Stream,
    /// A removed line giving way to an added one.
    Diff,
    /// A prompt with a command being typed after it.
    Terminal,
    /// A globe, turning.
    Browser,
    /// Sub-agents stepping around their parent, one satellite each.
    Agents(u8),
    /// The plain loader.
    Spin,

    // What the thread is.
    /// Turned over like an hourglass: waiting on other work.
    Waiting,
    /// A speech bubble with a blinking caret: your turn to type.
    Ask,
    /// A key that tries the lock twice, then rests: your yes is needed.
    Permission,
    /// A clock, with this share of the wait still to go.
    Limit(f32),
    /// A mark that gives a short shake now and then.
    Error,
    /// Dashes passing a light around.
    Queued,
    /// Two bars, breathing.
    Paused,
    /// A ring around a stop square.
    Stopped,
    /// A pencil: written, not sent.
    Draft,
    /// A ring that closes, then a check. Plays once.
    Done,

    // Around a button.
    /// A thin running ring.
    Halo,
    /// One ring leaving a press. Plays once.
    Ping,
}

impl Glyph {
    /// How long one that plays once takes; `None` for the others.
    fn length(self) -> Option<Duration> {
        match self {
            Self::Done => Some(Duration::from_millis(620)),
            Self::Ping => Some(Duration::from_millis(420)),
            _ => None,
        }
    }

    /// A number that tells glyphs apart, so a slot that changes glyph starts
    /// the new one from its beginning.
    pub fn key(self) -> usize {
        match self {
            Self::Think => 0,
            Self::Search => 1,
            Self::Read => 2,
            Self::Edit => 3,
            Self::Run => 4,
            Self::Test => 5,
            Self::Compact => 6,
            Self::Stream => 7,
            Self::Diff => 8,
            Self::Agents(_) => 9,
            Self::Spin => 10,
            Self::Waiting => 11,
            Self::Ask => 12,
            Self::Limit(_) => 13,
            Self::Error => 14,
            Self::Queued => 15,
            Self::Paused => 16,
            Self::Stopped => 17,
            Self::Done => 18,
            Self::Halo => 19,
            Self::Ping => 20,
            Self::Terminal => 21,
            Self::Browser => 22,
            Self::Permission => 23,
            Self::Draft => 24,
        }
    }

    /// The moment that stands for the glyph when motion is off.
    fn still(self) -> f32 {
        match self {
            Self::Done | Self::Ping => 1.,
            Self::Ask => 0.4,
            Self::Limit(_) => 0.,
            Self::Edit | Self::Test => 0.6,
            Self::Compact => 0.,
            _ => 0.5,
        }
    }
}

/// `kind` at `size` pixels square. A one-shot glyph replays when its id
/// changes.
pub fn glyph(id: impl Into<ElementId>, kind: Glyph, size: f32, tint: Rgba) -> AnyElement {
    if still() {
        return resting(kind, size, tint).into_any_element();
    }
    if let Some(length) = kind.length() {
        let slot = div().flex_shrink_0().size(px(size));
        let draw = move |slot: Div, t| slot.child(drawing(tint, move |pen| paint(kind, t, pen)));
        return entrance(id, slot, Animation::new(length), draw).into_any_element();
    }
    loops::glyph(kind, size, tint)
        .unwrap_or_else(|| resting(kind, size, tint))
        .into_any_element()
}

/// `kind` drawn once and left alone, for a state nobody has to watch.
pub fn resting(kind: Glyph, size: f32, tint: Rgba) -> Div {
    div()
        .flex_shrink_0()
        .size(px(size))
        .child(drawing(tint, move |pen| paint(kind, kind.still(), pen)))
}
