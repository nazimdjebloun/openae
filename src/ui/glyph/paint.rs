//! How each glyph looks at a moment of its loop.

use std::f32::consts::{FRAC_PI_2, PI, SQRT_2, TAU};

use super::Glyph;
use super::motion::{bump, ease_in_out, ease_out, shake};
use super::pen::{Pen, STROKE, check, ring_at};
use crate::ui::color;

pub(super) fn paint(kind: Glyph, t: f32, pen: &mut Pen) {
    match kind {
        Glyph::Think => pen.matrix(1., |ix| {
            let from_middle = ((ix % 3) as f32 - 1.).hypot((ix / 3) as f32 - 1.);
            bump(around(t, 0.15 + from_middle * 0.22), 0.27)
        }),
        Glyph::Search => {
            let there_and_back = 1. - (2. * t - 1.).abs();
            let head = -0.5 + 3. * ease_in_out(there_and_back);
            pen.matrix(1., |ix| bump((ix % 3) as f32 - head, 1.15));
        }
        Glyph::Read => {
            // Two steps longer than the grid, so the eye gets a rest.
            pen.matrix(1., |ix| tail((t * 11. - ix as f32).rem_euclid(11.), 3.6));
        }
        Glyph::Edit => {
            const ORDER: [f32; 9] = [0., 1., 2., 5., 4., 3., 6., 7., 8.];
            pen.matrix(1., |ix| {
                let written = (t / 0.5 * 9. - ORDER[ix]).clamp(0., 1.);
                let cleared = ((t - 0.62) / 0.28 * 9. - ORDER[ix]).clamp(0., 1.);
                written - cleared
            });
        }
        Glyph::Run => {
            const LAP: [usize; 8] = [0, 1, 2, 5, 8, 7, 6, 3];
            pen.matrix(1., |ix| match LAP.iter().position(|&dot| dot == ix) {
                Some(place) => tail((t * 8. - place as f32).rem_euclid(8.), 4.5),
                None => 0.35,
            });
        }
        Glyph::Test => {
            const RANK: [f32; 9] = [1., 6., 3., 8., 0., 4., 5., 2., 7.];
            let gone = ease_in_out((t - 0.82) / 0.14);
            pen.matrix(1., |ix| {
                let since = (t - RANK[ix] * 0.07) / 0.1;
                let landing = 0.35 * bump(since - 1., 0.9);
                (ease_out(since) + landing) * (1. - gone)
            });
        }
        Glyph::Compact => {
            let drawn_in = ease_in_out((t - 0.12) / 0.22) - ease_in_out((t - 0.6) / 0.22);
            pen.matrix(1. - 0.36 * drawn_in, |_| 0.15 + 0.5 * drawn_in);
        }
        Glyph::Stream => {
            let gone = ease_in_out((t - 0.86) / 0.12);
            for (ix, length) in [10., 10., 6.].into_iter().enumerate() {
                let y = 4. + 4. * ix as f32;
                let line = [(3., y), (3. + length, y)];
                pen.trace(&line, 1., STROKE, 0.18);
                pen.trace(
                    &line,
                    ease_out((t / 0.22) - ix as f32),
                    STROKE,
                    0.9 * (1. - gone),
                );
            }
        }
        Glyph::Diff => {
            let gone = ease_in_out((t - 0.86) / 0.12);
            let turn = ease_in_out((t - 0.12) / 0.3);
            let arrive = ease_in_out((t - 0.3) / 0.3);
            pen.tint = color::danger();
            pen.trace(&[(3., 5.4), (13., 5.4)], 1., 1.8, 0.16);
            pen.trace(&[(3., 5.4), (13., 5.4)], 1. - turn, 1.8, 0.9);
            // The old line comes back as the loop closes, not in a cut.
            pen.trace(&[(3., 5.4), (13., 5.4)], 1., 1.8, 0.9 * gone);
            pen.tint = color::success();
            pen.trace(&[(3., 10.6), (13., 10.6)], 1., 1.8, 0.16);
            pen.trace(&[(3., 10.6), (13., 10.6)], arrive, 1.8, 0.9 * (1. - gone));
        }
        Glyph::Terminal => {
            let gone = ease_in_out((t - 0.84) / 0.12);
            pen.trace(&[(2.8, 4.2), (6.6, 8.), (2.8, 11.8)], 1., STROKE, 0.95);
            pen.line((8.6, 11.8), (13.4, 11.8), STROKE, 0.18);
            // Typed in three goes, as a hand would.
            let typed: f32 = [0.06, 0.2, 0.36]
                .iter()
                .map(|from| ease_out((t - from) / 0.1) / 3.)
                .sum();
            let typed = [(8.6, 11.8), (8.6 + 4.8 * typed, 11.8)];
            pen.trace(&typed, 1., STROKE, 0.95 * (1. - gone));
        }
        Glyph::Browser => {
            pen.arc(5.9, 0., 1., STROKE, 0.95);
            pen.line((2.4, 8.), (13.6, 8.), 0.9, 0.4);
            // The lines from pole to pole, a sixth of a turn apart. Each takes
            // the place of the next, so the loop has no seam.
            for place in 0..3 {
                let around = (place as f32 + t) / 3. * PI - FRAC_PI_2;
                let line: Vec<_> = (0..=12)
                    .map(|step| {
                        let up = step as f32 / 12. * PI - FRAC_PI_2;
                        (8. + 5.9 * around.sin() * up.cos(), 8. + 5.9 * up.sin())
                    })
                    .collect();
                pen.trace(&line, 1., 0.9, 0.75 * around.cos());
            }
        }
        Glyph::Agents(count) => {
            let count = count.clamp(1, 5);
            // One place on per beat. The ring of dots looks the same after a
            // step, so the loop has no seam.
            let step = ease_in_out(t / 0.6) / f32::from(count);
            pen.arc(5.8, 0., 1., 0.8, 0.16);
            pen.dot(8., 8., 1.7 + 0.45 * bump(around(t, 0.6), 0.2), 1.);
            for ix in 0..count {
                let angle = (f32::from(ix) / f32::from(count) + step) * TAU - FRAC_PI_2;
                pen.dot(8. + 5.8 * angle.cos(), 8. + 5.8 * angle.sin(), 1.55, 0.85);
            }
        }
        Glyph::Spin => {
            pen.arc(5.8, 0., 1., STROKE, 0.14);
            running_arc(pen, t, 5.8, STROKE);
        }
        Glyph::Halo => running_arc(pen, t, 7.4, 0.55),
        Glyph::Ping => {
            let out = ease_out(t);
            pen.arc(
                5.2 + 2.4 * out,
                0.,
                1.,
                0.6 - 0.4 * out,
                0.7 * (1. - t).powi(2),
            );
        }
        Glyph::Waiting => {
            // Half a turn, then a rest: the two arcs trade places.
            let turned = 0.5 * ease_in_out(t / 0.42);
            for side in [0., 0.5] {
                pen.arc(5.8, turned + side + 0.09, 0.32, STROKE, 0.8);
            }
            pen.dot(8., 8., 1.4, 0.35 + 0.5 * bump(around(t, 0.42), 0.3));
        }
        Glyph::Ask => {
            let hop = |from: f32, height: f32| {
                let local = (t - from) / 0.13;
                -height * bump(local - 0.5, 0.5)
            };
            let dy = hop(0.02, 1.7) + hop(0.16, 0.8);
            pen.bubble(dy, STROKE, 0.95);
            let blink = (t * 3.).fract();
            let caret = if blink < 0.55 { 1. } else { 0.12 };
            pen.line((8., 5.6 + dy), (8., 8.6 + dy), STROKE, caret);
        }
        Glyph::Permission => {
            let turned = 0.3 * (bump(t - 0.1, 0.09) + bump(t - 0.27, 0.09));
            let (sin, cos) = (turned - TAU / 8.).sin_cos();
            // `along` the key from the middle of its bow, and `aside` of it.
            let at = |along: f32, aside: f32| {
                (
                    5.3 + along * cos - aside * sin,
                    10.7 + along * sin + aside * cos,
                )
            };
            const BOW: f32 = 2.8;
            let bow: Vec<_> = (0..=20)
                .map(|step| {
                    let (y, x) = (step as f32 / 20. * TAU).sin_cos();
                    at(BOW * x, BOW * y)
                })
                .collect();
            pen.trace(&bow, 1., STROKE, 0.95);
            pen.line(at(BOW, 0.), at(10.4, 0.), STROKE, 0.95);
            pen.line(at(10.2, 0.), at(10.2, 2.5), STROKE, 0.95);
            pen.line(at(7.2, 0.), at(7.2, 2.), STROKE, 0.95);
        }
        Glyph::Limit(left) => {
            pen.arc(5.9, 0., 1., STROKE, 0.2);
            pen.arc(5.9, 0., left.clamp(0.02, 1.), STROKE, 0.95);
            // The hand ticks once a second and settles.
            let tick = (t * 12.).floor();
            let settle = crate::ui::curves::ease_out_back((t * 12.).fract() / 0.25);
            let angle = (tick + settle) / 12. * TAU - FRAC_PI_2;
            let tip = (8. + 3. * angle.cos(), 8. + 3. * angle.sin());
            pen.line((8., 8.), tip, STROKE, 0.95);
        }
        Glyph::Error => {
            let dx = 1.5 * shake(t / 0.15);
            let calm = 0.8 + 0.2 * bump(t, 0.25);
            ring_at(pen, dx, calm);
            pen.line((8. + dx, 5.), (8. + dx, 8.5), STROKE, calm);
            pen.dot(8. + dx, 10.9, 0.85, calm);
        }
        Glyph::Queued => {
            for ix in 0..8 {
                let behind = (t * 8. - ix as f32).rem_euclid(8.);
                pen.arc(
                    5.8,
                    ix as f32 / 8. - 0.025,
                    0.05,
                    STROKE,
                    0.3 + 0.65 * tail(behind, 4.),
                );
            }
        }
        Glyph::Paused => {
            let breath = 0.65 + 0.35 * bump(around(t, 0.5), 0.5);
            pen.line((5.9, 4.8), (5.9, 11.2), 1.9, breath);
            pen.line((10.1, 4.8), (10.1, 11.2), 1.9, breath);
        }
        Glyph::Stopped => {
            let breath = 0.6 + 0.3 * bump(around(t, 0.5), 0.5);
            pen.arc(5.8, 0., 1., STROKE, breath);
            pen.square(1.9, 0.95);
        }
        Glyph::Draft => {
            // Lies on the box's diagonal. The tip is further from the middle
            // than the blunt end, whose corners reach out: that way it takes
            // the same room on every side.
            let at = |along: f32, aside: f32| {
                let (along, aside) = (along / SQRT_2, aside / SQRT_2);
                (8. + along + aside, 8. - along + aside)
            };
            const TIP: f32 = -7.4;
            const END: f32 = 6.;
            const WIDE: f32 = 2.1;
            const SOFT: f32 = 0.7;
            let body = [
                at(TIP, 0.),
                at(TIP + 3.4, -WIDE),
                at(END - SOFT, -WIDE),
                at(END, SOFT - WIDE),
                at(END, WIDE - SOFT),
                at(END - SOFT, WIDE),
                at(TIP + 3.4, WIDE),
                at(TIP, 0.),
            ];
            pen.trace(&body, 1., STROKE, 0.95);
            pen.line(at(END - 3., -WIDE), at(END - 3., WIDE), STROKE, 0.95);
        }
        Glyph::Done => {
            pen.arc(5.8, 0., ease_out(t / 0.65).max(0.01), STROKE, 0.95);
            check(pen, ease_out((t - 0.4) / 0.6));
        }
    }
}

/// The loader's arc: it reaches ahead, then its tail catches up.
fn running_arc(pen: &mut Pen, t: f32, radius: f32, width: f32) {
    // 1.3 turns of travel plus 0.7 of reach is two whole turns a loop.
    const REACH: f32 = 0.7;
    let reach = REACH * ease_in_out(t / 0.5);
    let catch_up = REACH * ease_in_out((t - 0.5) / 0.5);
    let start = t * 1.3 + catch_up;
    pen.arc(radius, start, 0.07 + reach - catch_up, width, 0.95);
}

/// The short way from `b` to `a` on a loop of length 1.
pub(super) fn around(a: f32, b: f32) -> f32 {
    (a - b + 0.5).rem_euclid(1.) - 0.5
}

/// A light `behind` steps past a dot: a fast rise, then a tail this long.
fn tail(behind: f32, length: f32) -> f32 {
    let rise = (behind / 0.5).min(1.);
    rise * (1. - behind / length).max(0.).powf(1.4)
}
