//! What keeps moving, as small pictures GPUI moves by itself.
//!
//! An animation that draws its next moment has its view drawn again for it,
//! and with that nearly the whole window: a chat at work kept a good part of
//! a core busy that way. A picture with a [`TimedTransformation`] is drawn
//! once. From then on it is turned, shifted or faded in the finished frame,
//! and no view is drawn for it. So anything that loops for as long as an
//! agent works, or waits for the user, belongs here.
//!
//! That leaves a few moves to build from: turn, shift, scale and fade, all by
//! one clock, there and back or starting over. Parts take turns by fading at
//! different places of the loop: a fade that runs past 0 and 1 is cut off
//! there, so it can start late and be over early.

use std::f32::consts::{FRAC_PI_4, TAU};
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{Div, Easing, Rgba, TimedTransformation, Transformation, div, point, px, svg};

use super::Glyph;
use super::board::{Board, PITCH};
use super::pen::STROKE;
use crate::ui::color;

/// How often a second a loop moves on. Each time costs the system a new
/// picture of the window, and motion this small looks no better with more.
const FPS: f32 = 20.;

/// The space between two dots of a glyph's matrix, in the 16-unit box.
const MATRIX: f32 = 4.7;

/// One picture of a glyph: SVG in the 16-unit box, and how it moves.
struct Layer {
    art: String,
    /// Its own color, where it isn't the glyph's.
    tint: Option<Rgba>,
    motion: Option<TimedTransformation>,
}

fn still(art: String) -> Layer {
    Layer {
        art,
        tint: None,
        motion: None,
    }
}

impl Layer {
    fn tint(mut self, tint: Rgba) -> Self {
        self.tint = Some(tint);
        self
    }
}

/// The clock the layers of one glyph share.
#[derive(Clone, Copy)]
struct Loop {
    period: Duration,
    fps: f32,
}

impl Loop {
    fn new(ms: u64) -> Self {
        Self {
            period: Duration::from_millis(ms),
            fps: FPS,
        }
    }

    fn timed(self, from: Transformation, to: Transformation) -> TimedTransformation {
        TimedTransformation::new(self.period)
            .from(from)
            .to(to)
            .with_max_fps(self.fps)
    }

    fn layer(self, art: String, motion: TimedTransformation) -> Layer {
        Layer {
            motion: Some(motion),
            ..still(art)
        }
    }

    /// Comes up `at` this share of the loop within `over` of it, and stays
    /// until the loop starts over.
    fn comes(self, art: String, at: f32, over: f32) -> Layer {
        self.layer(art, self.timed(shown(-at / over), shown((1. - at) / over)))
    }

    /// The other way around: there from the start, gone from `at`.
    fn goes(self, art: String, at: f32, over: f32) -> Layer {
        self.layer(
            art,
            self.timed(shown(1. + at / over), shown(1. - (1. - at) / over)),
        )
    }

    /// Comes up `at` this share of the way to the middle of the loop, and
    /// goes again as far from its end: what comes first goes last.
    fn blooms(self, art: String, at: f32, over: f32) -> Layer {
        self.layer(
            art,
            self.timed(shown(-at / over), shown((1. - at) / over))
                .alternate(),
        )
    }

    /// Between two strengths and back.
    fn breathes(self, art: String, low: f32, high: f32) -> Layer {
        self.layer(
            art,
            self.timed(shown(low), shown(high))
                .with_easing(Easing::EaseInOut)
                .alternate(),
        )
    }

    /// Turns by `turns` about the middle, clockwise.
    fn turns(self, art: String, turns: f32, easing: Easing) -> Layer {
        self.layer(
            art,
            self.timed(turned(0.), turned(turns * TAU))
                .with_easing(easing),
        )
    }
}

fn shown(alpha: f32) -> Transformation {
    Transformation::alpha(alpha)
}

fn turned(radians: f32) -> Transformation {
    Transformation::rotate(gpui_kit::radians(radians))
}

/// `kind` moving, `size` pixels square, or `None` for one that never does.
pub(super) fn glyph(kind: Glyph, size: f32, tint: Rgba) -> Option<Div> {
    layers(kind, size).map(|layers| stack(layers, size, tint))
}

/// The board of a state something is going on in, or `None` for the others.
pub(super) fn board(state: Board, size: f32, tint: Rgba) -> Option<Div> {
    board_layers(state).map(|layers| stack(layers, size, tint))
}

fn stack(layers: Vec<Layer>, size: f32, tint: Rgba) -> Div {
    div()
        .relative()
        .flex_shrink_0()
        .size(px(size))
        .children(layers.into_iter().map(|layer| {
            let picture = svg()
                .absolute()
                .inset_0()
                .size(px(size))
                .data(document(16., 16., &layer.art).as_bytes())
                .text_color(layer.tint.unwrap_or(tint));
            match layer.motion {
                Some(motion) => picture.with_timed_transformation(motion),
                None => picture,
            }
        }))
}

fn layers(kind: Glyph, size: f32) -> Option<Vec<Layer>> {
    let unit = size / 16.;
    Some(match kind {
        Glyph::Think => {
            let run = Loop::new(1500);
            let mut layers = vec![still(grid())];
            layers.extend(rings(MATRIX, 1.65).map(|(at, art)| run.blooms(art, at, 0.3)));
            layers
        }
        Glyph::Search => {
            let run = Loop::new(1500);
            let column = dots([1, 4, 7], MATRIX, 1.65, 1.);
            let to = |x: f32| Transformation::translate(point(px(x * MATRIX * unit), px(0.)));
            let sweep = run
                .timed(to(-1.), to(1.))
                .with_easing(Easing::EaseInOut)
                .alternate();
            vec![still(grid()), run.layer(column, sweep)]
        }
        Glyph::Read => in_order([0, 1, 2, 3, 4, 5, 6, 7, 8], 1800),
        Glyph::Edit => in_order([0, 1, 2, 5, 4, 3, 6, 7, 8], 1800),
        Glyph::Run => {
            // The corners and the sides trade places, as on a quick turn.
            let run = Loop::new(900);
            vec![
                still(grid()),
                run.breathes(dots([0, 2, 6, 8], MATRIX, 1.65, 1.), 0., 1.),
                run.breathes(dots([1, 3, 5, 7], MATRIX, 1.65, 1.), 1., 0.),
            ]
        }
        Glyph::Test => {
            const RANK: [usize; 9] = [4, 0, 7, 2, 5, 6, 1, 8, 3];
            let run = Loop::new(1900);
            let mut layers = vec![still(grid())];
            layers.extend(RANK.into_iter().enumerate().map(|(place, ix)| {
                run.comes(
                    dots([ix], MATRIX, 1.65, 1.),
                    0.05 + place as f32 * 0.075,
                    0.05,
                )
            }));
            layers
        }
        Glyph::Compact => {
            let run = Loop::new(1800);
            let at = |scale: f32, alpha: f32| {
                Transformation::scale(gpui_kit::size(scale, scale)).with_alpha(alpha)
            };
            let draw_in = run
                .timed(at(1., 0.4), at(0.64, 0.8))
                .with_easing(Easing::EaseInOut)
                .alternate();
            vec![run.layer(dots(0..9, MATRIX, 1.35, 1.), draw_in)]
        }
        Glyph::Stream => {
            // Each line is written in pieces, a few words at a time.
            const PIECES: usize = 4;
            let run = Loop::new(1700);
            let mut layers = Vec::new();
            for (ix, length) in [10., 10., 6.].into_iter().enumerate() {
                let y = 4. + 4. * ix as f32;
                layers.push(still(faded(0.18, &line((3., y), (3. + length, y), STROKE))));
                layers.extend((0..PIECES).map(|piece| {
                    let from = 3. + length * piece as f32 / PIECES as f32;
                    let to = from + length / PIECES as f32;
                    let place = (ix * PIECES + piece) as f32;
                    run.comes(
                        faded(0.9, &line((from, y), (to, y), STROKE)),
                        0.03 + place * 0.06,
                        0.05,
                    )
                }));
            }
            layers
        }
        Glyph::Diff => {
            let run = Loop::new(2000);
            let (old, new) = (
                line((3., 5.4), (13., 5.4), 1.8),
                line((3., 10.6), (13., 10.6), 1.8),
            );
            vec![
                run.breathes(old, 0.9, 0.16).tint(color::danger()),
                run.breathes(new, 0.16, 0.9).tint(color::success()),
            ]
        }
        Glyph::Terminal => {
            let run = Loop::new(1900);
            let prompt = path("M2.8 4.2 6.6 8 2.8 11.8", STROKE);
            let mut layers = vec![
                still(faded(0.95, &prompt)),
                still(faded(0.18, &line((8.6, 11.8), (13.4, 11.8), STROKE))),
            ];
            // Typed in three goes, as a hand would.
            layers.extend([0.06, 0.2, 0.36].into_iter().enumerate().map(|(ix, at)| {
                let from = 8.6 + 1.6 * ix as f32;
                run.comes(
                    faded(0.95, &line((from, 11.8), (from + 1.6, 11.8), STROKE)),
                    at,
                    0.05,
                )
            }));
            layers
        }
        Glyph::Browser => {
            // A line from pole to pole goes around: seen from the front it
            // gets narrow, then wide again.
            let run = Loop::new(2600);
            let wide = |x: f32| Transformation::scale(gpui_kit::size(x, 1.));
            let globe = ring(5.9, STROKE) + &faded(0.4, &line((2.4, 8.), (13.6, 8.), 0.9));
            vec![
                still(faded(0.95, &globe)),
                run.layer(faded(0.75, &ring(5.9, 0.9)), run.timed(wide(1.), wide(-1.))),
            ]
        }
        Glyph::Agents(count) => {
            // One place on per beat: the ring of dots looks the same after it.
            let count = count.clamp(1, 5);
            let around: String = (0..count)
                .map(|ix| {
                    let (x, y) = spot(5.8, f32::from(ix) / f32::from(count));
                    dot(x, y, 1.55)
                })
                .collect();
            vec![
                still(faded(0.16, &ring(5.8, 0.8)) + &dot(8., 8., 1.8)),
                Loop::new(1100).turns(
                    faded(0.85, &around),
                    1. / f32::from(count),
                    Easing::EaseInOut,
                ),
            ]
        }
        Glyph::Spin => vec![
            still(faded(0.14, &ring(5.8, STROKE))),
            Loop::new(1100).turns(arc(5.8, 0., 0.3, STROKE), 1., Easing::Linear),
        ],
        Glyph::Halo => {
            vec![Loop::new(1800).turns(arc(7.4, 0., 0.4, 0.55), 1., Easing::Linear)]
        }
        Glyph::Waiting => {
            // Half a turn, then the two arcs have traded places.
            let arcs = arc(5.8, 0.09, 0.32, STROKE) + &arc(5.8, 0.59, 0.32, STROKE);
            vec![
                still(faded(0.6, &dot(8., 8., 1.4))),
                Loop::new(1700).turns(faded(0.8, &arcs), 0.5, Easing::EaseInOut),
            ]
        }
        Glyph::Ask => {
            let bubble = path(
                "M5 2.8H11a3 3 0 0 1 3 3V8.4a3 3 0 0 1-3 3H8.2L5.4 13.8V11.4H5a3 3 0 0 1-3-3V5.8a3 3 0 0 1 3-3Z",
                STROKE,
            );
            let caret = line((8., 5.6), (8., 8.6), STROKE);
            vec![
                still(faded(0.95, &bubble) + &faded(0.12, &caret)),
                Loop::new(1100).goes(caret, 0.55, 0.04),
            ]
        }
        Glyph::Permission => {
            // `along` the key from the middle of its bow, and `aside` of it.
            let at = |along: f32, aside: f32| {
                let (sin, cos) = (-FRAC_PI_4).sin_cos();
                (
                    5.3 + along * cos - aside * sin,
                    10.7 + along * sin + aside * cos,
                )
            };
            const BOW: f32 = 2.8;
            let (x, y) = at(0., 0.);
            let key = circle(x, y, BOW, STROKE)
                + &line(at(BOW, 0.), at(10.4, 0.), STROKE)
                + &line(at(10.2, 0.), at(10.2, 2.5), STROKE)
                + &line(at(7.2, 0.), at(7.2, 2.), STROKE);
            // It tries the lock twice, then rests.
            let run = Loop::new(2400);
            let tries = run
                .timed(turned(0.), turned(0.26))
                .with_easing(Easing::Heartbeat);
            vec![run.layer(faded(0.95, &key), tries)]
        }
        Glyph::Limit(left) => {
            // It can stand for hours, so its hand goes in small steps.
            let run = Loop {
                fps: 4.,
                ..Loop::new(12_000)
            };
            let left = (left.clamp(0.02, 1.) * 48.).ceil() / 48.;
            let left = if left >= 1. {
                ring(5.9, STROKE)
            } else {
                arc(5.9, 0., left, STROKE)
            };
            vec![
                still(faded(0.2, &ring(5.9, STROKE)) + &faded(0.95, &left)),
                run.turns(
                    faded(0.95, &line((8., 8.), (8., 5.), STROKE)),
                    1.,
                    Easing::Linear,
                ),
            ]
        }
        Glyph::Error => {
            let mark =
                ring(5.9, STROKE) + &line((8., 5.), (8., 8.5), STROKE) + &dot(8., 10.9, 0.85);
            let run = Loop::new(3000);
            let aside = |x: f32| Transformation::translate(point(px(x * unit), px(0.)));
            let shake = run
                .timed(aside(0.), aside(1.2))
                .with_easing(Easing::Heartbeat);
            vec![run.layer(faded(0.9, &mark), shake)]
        }
        Glyph::Queued => {
            let dash = |ix: usize| arc(5.8, ix as f32 / 8. - 0.025, 0.05, STROKE);
            let all: String = (0..8).map(dash).collect();
            let light: String = [0.65, 0.4, 0.2]
                .into_iter()
                .enumerate()
                .map(|(behind, alpha)| faded(alpha, &dash((8 - behind) % 8)))
                .collect();
            vec![
                still(faded(0.35, &all)),
                Loop::new(2000).turns(light, 1., Easing::Linear),
            ]
        }
        Glyph::Paused => {
            let bars = line((5.9, 4.8), (5.9, 11.2), 1.9) + &line((10.1, 4.8), (10.1, 11.2), 1.9);
            vec![Loop::new(3200).breathes(bars, 0.65, 1.)]
        }
        Glyph::Stopped => vec![
            still(faded(
                0.95,
                r##"<rect x="6.1" y="6.1" width="3.8" height="3.8" rx=".6" fill="#000" stroke="none"/>"##,
            )),
            Loop::new(3600).breathes(ring(5.8, STROKE), 0.6, 0.9),
        ],
        Glyph::Draft | Glyph::Done | Glyph::Ping => return None,
    })
}

/// The matrix with its dots lit one after the other in `order`, and put out
/// again the way they came.
fn in_order(order: [usize; 9], ms: u64) -> Vec<Layer> {
    let run = Loop::new(ms);
    let mut layers = vec![still(grid())];
    layers.extend(
        order
            .into_iter()
            .enumerate()
            .map(|(place, ix)| run.blooms(dots([ix], MATRIX, 1.65, 1.), place as f32 * 0.09, 0.14)),
    );
    layers
}

fn board_layers(state: Board) -> Option<Vec<Layer>> {
    let dim = || dots(0..9, PITCH, 1.18, 0.29);
    Some(match state {
        Board::Working | Board::Retrying => {
            let run = Loop::new(1400);
            let mut layers = vec![still(dots(0..9, PITCH, 1.31, 0.45))];
            layers.extend(rings(PITCH, 1.8).map(|(at, art)| run.blooms(art, at, 0.3)));
            layers
        }
        Board::Asking => {
            // A cross that knocks twice, then waits.
            let run = Loop::new(2000);
            let cross = dots([1, 3, 4, 5, 7], PITCH, 1.65, 1.);
            let knock = run
                .timed(shown(0.6), shown(1.))
                .with_easing(Easing::Heartbeat);
            vec![
                still(dots([0, 2, 6, 8], PITCH, 1.05, 0.16)),
                run.layer(cross, knock),
            ]
        }
        Board::Waiting => vec![
            still(
                dots([0, 1, 2, 3, 5, 6, 7, 8], PITCH, 1.05, 0.16) + &dots([4], PITCH, 1.65, 0.83),
            ),
            // The bar is the same again after half a turn.
            Loop::new(2800).turns(dots([3, 5], PITCH, 1.7, 0.92), 0.5, Easing::EaseInOut),
        ],
        Board::Limit => {
            // One grain after the other leaves the top row and lands in the
            // bottom one. Then the board is turned over.
            const ORDER: [usize; 3] = [1, 0, 2];
            let run = Loop::new(2800);
            let mut layers = vec![still(dim())];
            for (place, column) in ORDER.into_iter().enumerate() {
                let at = 0.14 + place as f32 * 0.22;
                layers.push(run.goes(dots([column], PITCH, 1.75, 1.), at, 0.06));
                layers.push(run.comes(dots([column + 6], PITCH, 1.75, 1.), at + 0.12, 0.06));
            }
            layers
        }
        Board::Queued => {
            let run = Loop::new(1600);
            let mut layers = vec![still(
                dots([0, 1, 2, 6, 7, 8], PITCH, 1.05, 0.16) + &dots([3, 4, 5], PITCH, 1.35, 0.5),
            )];
            layers.extend([3, 4, 5].into_iter().enumerate().map(|(place, ix)| {
                run.blooms(dots([ix], PITCH, 1.75, 1.), place as f32 * 0.3, 0.3)
            }));
            layers
        }
        Board::Idle | Board::Failed | Board::Stopped | Board::Done => return None,
    })
}

/// The unlit matrix.
fn grid() -> String {
    dots(0..9, MATRIX, 1.05, 0.2)
}

/// The middle dot, the four beside it and the four corners, lit, with when
/// each comes up: a ring spreading outwards.
fn rings(pitch: f32, radius: f32) -> impl Iterator<Item = (f32, String)> {
    [
        (0.05, dots([4], pitch, radius, 1.)),
        (0.3, dots([1, 3, 5, 7], pitch, radius, 1.)),
        (0.58, dots([0, 2, 6, 8], pitch, radius, 1.)),
    ]
    .into_iter()
}

/// The dots at these places of a 3×3 grid, counted in reading order.
fn dots(places: impl IntoIterator<Item = usize>, pitch: f32, radius: f32, alpha: f32) -> String {
    let art: String = places
        .into_iter()
        .map(|ix| {
            dot(
                8. + ((ix % 3) as f32 - 1.) * pitch,
                8. + ((ix / 3) as f32 - 1.) * pitch,
                radius,
            )
        })
        .collect();
    faded(alpha, &art)
}

fn document(width: f32, height: f32, art: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}" fill="none" stroke="#000" stroke-linecap="round" stroke-linejoin="round">{art}</svg>"##
    )
}

fn faded(alpha: f32, art: &str) -> String {
    format!(r#"<g opacity="{alpha}">{art}</g>"#)
}

fn dot(x: f32, y: f32, radius: f32) -> String {
    format!(r##"<circle cx="{x}" cy="{y}" r="{radius}" fill="#000" stroke="none"/>"##)
}

fn circle(x: f32, y: f32, radius: f32, width: f32) -> String {
    format!(r#"<circle cx="{x}" cy="{y}" r="{radius}" stroke-width="{width}"/>"#)
}

fn ring(radius: f32, width: f32) -> String {
    circle(8., 8., radius, width)
}

fn path(d: &str, width: f32) -> String {
    format!(r#"<path d="{d}" stroke-width="{width}"/>"#)
}

fn line(from: (f32, f32), to: (f32, f32), width: f32) -> String {
    path(&format!("M{} {}L{} {}", from.0, from.1, to.0, to.1), width)
}

/// Part of a circle about the middle. `start` and `sweep` are in turns, from
/// the top, clockwise.
fn arc(radius: f32, start: f32, sweep: f32, width: f32) -> String {
    let (from, to) = (spot(radius, start), spot(radius, start + sweep));
    let long = u8::from(sweep > 0.5);
    path(
        &format!(
            "M{} {}A{radius} {radius} 0 {long} 1 {} {}",
            from.0, from.1, to.0, to.1
        ),
        width,
    )
}

/// The place on a circle about the middle, `turns` from the top.
fn spot(radius: f32, turns: f32) -> (f32, f32) {
    let (sin, cos) = (turns * TAU).sin_cos();
    (8. + radius * sin, 8. - radius * cos)
}

/// A small bar with round ends that fades and comes back.
pub fn breathing_bar(width: f32, height: f32, tint: Rgba) -> impl IntoElement {
    let art = format!(
        r##"<rect width="{width}" height="{height}" rx="{}" fill="#000" stroke="none"/>"##,
        width.min(height) / 2.
    );
    let run = Loop::new(1400);
    svg()
        .flex_shrink_0()
        .w(px(width))
        .h(px(height))
        .data(document(width, height, &art).as_bytes())
        .text_color(tint)
        .with_timed_transformation(
            run.timed(shown(0.35), shown(1.))
                .with_easing(Easing::EaseInOut)
                .alternate(),
        )
}

/// A light that swells and fades behind a row, from its left edge. It is
/// gone before it reaches the row's corners, so it needs no shape of its own.
pub fn glow(tint: Rgba) -> impl IntoElement {
    const WIDTH: f32 = 240.;
    const HEIGHT: f32 = 48.;
    let art = r##"<radialGradient id="g" cx=".5" cy=".5" r=".5"><stop stop-color="#000"/><stop offset=".45" stop-color="#000" stop-opacity=".6"/><stop offset="1" stop-color="#000" stop-opacity="0"/></radialGradient><rect width="240" height="48" fill="url(#g)" stroke="none"/>"##;
    let run = Loop::new(2400);
    svg()
        .absolute()
        .top_0()
        .left_0()
        .w(px(WIDTH))
        .h(px(HEIGHT))
        .data(document(WIDTH, HEIGHT, art).as_bytes())
        .text_color(tint)
        .with_timed_transformation(
            run.timed(shown(0.), shown(1.))
                .with_easing(Easing::EaseInOut)
                .alternate(),
        )
}
