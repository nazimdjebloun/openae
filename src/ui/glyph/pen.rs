//! A pen for a 16-unit box, whatever its size in pixels.

use std::f32::consts::{FRAC_PI_2, TAU};

use gpui_kit::prelude::*;
use gpui_kit::{
    Canvas, LineCap, LineJoin, PathBuilder, PathStyle, Pixels, Point, Rgba, StrokeOptions, Window,
    canvas, point, px,
};

/// The stroke the line glyphs share, in the 16-unit box.
pub(super) const STROKE: f32 = 1.4;

/// Draws in a 16-unit box stretched over the element.
pub struct Pen<'a> {
    origin: Point<Pixels>,
    unit: f32,
    pub tint: Rgba,
    window: &'a mut Window,
}

/// A canvas filling its parent, drawn with a [`Pen`].
pub fn drawing(tint: Rgba, draw: impl for<'a> FnOnce(&mut Pen<'a>) + 'static) -> Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            draw(&mut Pen {
                origin: bounds.origin,
                unit: f32::from(bounds.size.width) / 16.,
                tint,
                window,
            });
        },
    )
    .size_full()
}

impl Pen<'_> {
    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        self.origin + point(px(x * self.unit), px(y * self.unit))
    }

    fn stroke(&self, width: f32) -> PathBuilder {
        PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
            line_width: width * self.unit,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        }))
    }

    fn finish(&mut self, path: PathBuilder, alpha: f32) {
        if alpha <= 0.004 {
            return;
        }
        if let Ok(path) = path.build() {
            self.window.paint_path(path, self.tint.opacity(alpha));
        }
    }

    /// A filled circle.
    pub fn dot(&mut self, x: f32, y: f32, radius: f32, alpha: f32) {
        let r = px(radius.max(0.01) * self.unit);
        let mut path = PathBuilder::fill();
        path.move_to(self.at(x + radius, y));
        path.arc_to(point(r, r), px(0.), false, true, self.at(x - radius, y));
        path.arc_to(point(r, r), px(0.), false, true, self.at(x + radius, y));
        path.close();
        self.finish(path, alpha);
    }

    /// A filled bar from its upper left corner.
    pub fn bar(&mut self, x: f32, y: f32, width: f32, height: f32, alpha: f32) {
        let mut path = PathBuilder::fill();
        path.move_to(self.at(x, y));
        path.line_to(self.at(x + width, y));
        path.line_to(self.at(x + width, y + height));
        path.line_to(self.at(x, y + height));
        path.close();
        self.finish(path, alpha);
    }

    /// A filled square about the box's middle, `half` its side, with corners
    /// rounded to a third of that.
    pub fn square(&mut self, half: f32, alpha: f32) {
        let soft = half / 3.;
        let r = point(px(soft * self.unit), px(soft * self.unit));
        let (near, far) = (8. - half, 8. + half);
        let mut path = PathBuilder::fill();
        path.move_to(self.at(near + soft, near));
        path.line_to(self.at(far - soft, near));
        path.arc_to(r, px(0.), false, true, self.at(far, near + soft));
        path.line_to(self.at(far, far - soft));
        path.arc_to(r, px(0.), false, true, self.at(far - soft, far));
        path.line_to(self.at(near + soft, far));
        path.arc_to(r, px(0.), false, true, self.at(near, far - soft));
        path.line_to(self.at(near, near + soft));
        path.arc_to(r, px(0.), false, true, self.at(near + soft, near));
        path.close();
        self.finish(path, alpha);
    }

    /// The first `shown` (0 to 1) of a round-capped line through `points`.
    pub fn trace(&mut self, points: &[(f32, f32)], shown: f32, width: f32, alpha: f32) {
        let length = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0).hypot(b.1 - a.1);
        let total: f32 = points.windows(2).map(|ends| length(ends[0], ends[1])).sum();
        let mut left = total * shown.clamp(0., 1.);
        let Some(&first) = points.first() else {
            return;
        };
        if left <= 0.01 {
            return;
        }
        let mut path = self.stroke(width);
        path.move_to(self.at(first.0, first.1));
        for ends in points.windows(2) {
            let (from, to) = (ends[0], ends[1]);
            let span = length(from, to).max(0.001);
            let part = (left / span).min(1.);
            path.line_to(self.at(
                from.0 + (to.0 - from.0) * part,
                from.1 + (to.1 - from.1) * part,
            ));
            left -= span;
            if left <= 0. {
                break;
            }
        }
        self.finish(path, alpha);
    }

    pub fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, alpha: f32) {
        self.trace(&[from, to], 1., width, alpha);
    }

    /// Part of a circle about the box's middle. `start` and `sweep` are in
    /// turns, from the top, clockwise.
    pub fn arc(&mut self, radius: f32, start: f32, sweep: f32, width: f32, alpha: f32) {
        let steps = (sweep.abs() * 48.).ceil().max(2.) as usize;
        let spot = |step: usize| {
            let angle = (start + sweep * step as f32 / steps as f32) * TAU - FRAC_PI_2;
            (8. + radius * angle.cos(), 8. + radius * angle.sin())
        };
        let mut path = self.stroke(width);
        let (x, y) = spot(0);
        path.move_to(self.at(x, y));
        for step in 1..=steps {
            let (x, y) = spot(step);
            path.line_to(self.at(x, y));
        }
        self.finish(path, alpha);
    }

    /// A speech bubble with its tail at the lower left, moved by `dy`.
    pub(super) fn bubble(&mut self, dy: f32, width: f32, alpha: f32) {
        const R: f32 = 3.;
        let (left, top, right, bottom) = (2., 2.8 + dy, 14., 11.4 + dy);
        let r = point(px(R * self.unit), px(R * self.unit));
        let mut path = self.stroke(width);
        path.move_to(self.at(left + R, top));
        path.line_to(self.at(right - R, top));
        path.arc_to(r, px(0.), false, true, self.at(right, top + R));
        path.line_to(self.at(right, bottom - R));
        path.arc_to(r, px(0.), false, true, self.at(right - R, bottom));
        path.line_to(self.at(8.2, bottom));
        path.line_to(self.at(5.4, bottom + 2.4));
        path.line_to(self.at(5.4, bottom));
        path.line_to(self.at(left + R, bottom));
        path.arc_to(r, px(0.), false, true, self.at(left, bottom - R));
        path.line_to(self.at(left, top + R));
        path.arc_to(r, px(0.), false, true, self.at(left + R, top));
        path.close();
        self.finish(path, alpha);
    }

    /// The 3×3 grid; each value lights its dot, `spread` scales the grid.
    pub(super) fn matrix(&mut self, spread: f32, value: impl Fn(usize) -> f32) {
        for ix in 0..9 {
            let lit = value(ix).max(0.);
            let x = 8. + ((ix % 3) as f32 - 1.) * 4.7 * spread;
            let y = 8. + ((ix / 3) as f32 - 1.) * 4.7 * spread;
            self.dot(x, y, 1.05 + 0.6 * lit, 0.2 + 0.8 * lit.min(1.));
        }
    }
}

/// A full ring moved sideways by `dx`.
pub(super) fn ring_at(pen: &mut Pen, dx: f32, alpha: f32) {
    let origin = pen.origin;
    pen.origin.x += px(dx * pen.unit);
    pen.arc(5.9, 0., 1., STROKE, alpha);
    pen.origin = origin;
}

/// A check mark drawn as far as `shown`.
pub fn check(pen: &mut Pen, shown: f32) {
    pen.trace(
        &[(5.2, 8.3), (7.2, 10.2), (10.9, 6.1)],
        shown,
        STROKE + 0.1,
        1.,
    );
}
