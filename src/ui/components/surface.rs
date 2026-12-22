//! Glass surfaces the layout sits on. gpui-component has no plain surface
//! widget, so these are built from tokens.
//!
//! The shell is the see-through window with two cards on it, the sidebar
//! and the content, and both cards wear the same glass so they read as a
//! pair.
//!
//! The cards' corners are squircles (iOS-style continuous corners): each
//! corner eases into the edges it joins instead of meeting them at a
//! tangent, the way a circular corner does. GPUI's rounded corners are
//! circular, so a card paints itself through a canvas: a filled
//! superellipse, with the hairline edge as an even-odd ring just inside it.
//! Children still clip to a circular rounded rect, which sits inside the
//! squircle's fuller corners, so nothing a child draws can spill past the
//! shape.

use gpui_kit::prelude::*;
use gpui_kit::{Bounds, Div, Path, PathBuilder, Pixels, Point, Window, canvas, div, point, px};

use crate::ui::tokens::{color, radius};

/// How much the corners ease: the superellipse exponent. 2 is a circle, 4
/// the classic squircle, and 5 is close to iOS's continuous corners.
const SQUIRCLE_N: f32 = 5.;
/// Samples per corner arc. Twelve facets show in the arc over a solid
/// backdrop; forty is smooth at any size and still trivial to paint.
const SEGMENTS_PER_CORNER: usize = 40;
/// The hairline edge's width, in logical pixels.
const EDGE: Pixels = px(1.);

/// One of the shell's cards: a recessed glass surface with a hairline edge,
/// its corners squircles of [`radius::card`].
pub fn card() -> Div {
    let radius = radius::card();
    div()
        .relative()
        // Children clip to a circular corner inside the squircle's fuller
        // one, so nothing they draw can escape the shape.
        .rounded(radius)
        .overflow_hidden()
        .child(
            canvas(
                |bounds, _, _| bounds,
                move |bounds, _, window, _| paint_card(bounds, radius, window),
            )
            .absolute()
            .inset_0(),
        )
}

/// Paints the card's glass fill and hairline edge as one superellipse.
fn paint_card(bounds: Bounds<Pixels>, radius: Pixels, window: &mut Window) {
    if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
        return;
    }
    let radius = radius
        .min(bounds.size.width / 2.)
        .min(bounds.size.height / 2.);
    window.paint_path(squircle(bounds, radius), color::sunken());
    if radius >= EDGE {
        let inner = Bounds {
            origin: bounds.origin + point(EDGE, EDGE),
            size: bounds.size - gpui_kit::size(EDGE + EDGE, EDGE + EDGE),
        };
        window.paint_path(ring(bounds, radius, inner), color::border_subtle());
    }
}

/// The superellipse outline of `bounds` with `radius` corners. A zero
/// radius gives a plain rectangle.
fn squircle(bounds: Bounds<Pixels>, radius: Pixels) -> Path {
    let radius = radius.max(px(0.));
    let left = bounds.origin.x;
    let top = bounds.origin.y;
    let right = left + bounds.size.width;
    let bottom = top + bounds.size.height;
    let mut path = PathBuilder::fill();
    if radius <= px(0.) {
        path.move_to(point(left, top));
        path.line_to(point(right, top));
        path.line_to(point(right, bottom));
        path.line_to(point(left, bottom));
        path.close();
        return path.build().expect("card outline builds from four points");
    }
    let top_left = corner(left, top, radius, radius, -1., -1., false);
    let top_right = corner(right, top, -radius, radius, 1., -1., true);
    let bottom_right = corner(right, bottom, -radius, -radius, 1., 1., false);
    let bottom_left = corner(left, bottom, radius, -radius, -1., 1., true);
    path.move_to(top_left[0]);
    for corner in [top_left, top_right, bottom_right, bottom_left] {
        for point in corner {
            path.line_to(point);
        }
    }
    path.close();
    path.build().expect("card outline builds")
}

/// The ring between the outer superellipse and one inset by `inset`.
fn ring(outer: Bounds<Pixels>, radius: Pixels, inner: Bounds<Pixels>) -> Path {
    let mut path = PathBuilder::fill();
    for (bounds, radius) in [(outer, radius), (inner, (radius - EDGE).max(px(0.)))] {
        let left = bounds.origin.x;
        let top = bounds.origin.y;
        let right = left + bounds.size.width;
        let bottom = top + bounds.size.height;
        if radius <= px(0.) {
            path.move_to(point(left, top));
            path.line_to(point(right, top));
            path.line_to(point(right, bottom));
            path.line_to(point(left, bottom));
        } else {
            let top_left = corner(left, top, radius, radius, -1., -1., false);
            let top_right = corner(right, top, -radius, radius, 1., -1., true);
            let bottom_right = corner(right, bottom, -radius, -radius, 1., 1., false);
            let bottom_left = corner(left, bottom, radius, -radius, -1., 1., true);
            path.move_to(top_left[0]);
            for corner in [top_left, top_right, bottom_right, bottom_left] {
                for point in corner {
                    path.line_to(point);
                }
            }
        }
        path.close();
    }
    // Even-odd: the area inside both contours fills nothing, the ring
    // between them fills once.
    path.build().expect("card edge builds")
}

/// One corner's arc: the quarter superellipse `|x/r|^n + |y/r|^n = 1` in the
/// `radius`-square at `(x, y)`, bulging toward the corner. `near_x`/`near_y`
/// point from the arc's center toward the corner; `reversed` walks the arc
/// the other way, so the outline stays clockwise.
fn corner(
    x: Pixels,
    y: Pixels,
    center_dx: Pixels,
    center_dy: Pixels,
    near_x: f32,
    near_y: f32,
    reversed: bool,
) -> Vec<Point<Pixels>> {
    let center = point(x + center_dx, y + center_dy);
    let radius = center_dx.abs();
    let steps = (0..=SEGMENTS_PER_CORNER).map(move |step| {
        let t = std::f32::consts::FRAC_PI_2 * step as f32 / SEGMENTS_PER_CORNER as f32;
        // Bulge: past the circle of the same radius, eased into the edges.
        // The clamp keeps a half-pixel negative `cos` at the arc's end from
        // turning into a NaN point.
        point(
            center.x + near_x * f32::powf(f32::cos(t).max(0.), 2. / SQUIRCLE_N) * radius,
            center.y + near_y * f32::powf(f32::sin(t).max(0.), 2. / SQUIRCLE_N) * radius,
        )
    });
    if reversed {
        steps.rev().collect()
    } else {
        steps.collect()
    }
}
