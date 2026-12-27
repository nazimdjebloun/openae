//! Middle-button auto-scroll: click the wheel on a scrollable area and move
//! the pointer up or down to keep scrolling, faster the farther it sits from
//! where the wheel went down. It keeps going after the wheel is released,
//! like a browser's middle-click autoscroll; clicking again stops it. The
//! gesture is tracked at the workspace root so the pointer can leave the area.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::base::ScrollbarHandle;
use gpui_kit::prelude::*;
use gpui_kit::{
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Window, canvas, point, px,
};

/// How far the pointer can move before scrolling starts.
const DEAD_ZONE: f32 = 12.;
/// Pixels per second gained for every pixel past the dead zone.
const RAMP: f32 = 5.5;
/// The fastest the area scrolls, in pixels per second.
const MAX_SPEED: f32 = 1500.;

thread_local! {
    static PANS: RefCell<HashMap<gpui_kit::WindowId, Pan>> = RefCell::new(HashMap::new());
}

struct Pan {
    handle: Rc<dyn ScrollbarHandle>,
    /// Where the wheel went down: the scrolling stays centered here.
    anchor: Point<Pixels>,
    /// Where the pointer is now.
    pointer: Point<Pixels>,
    /// When the last frame was applied.
    last: Instant,
}

/// Starts auto-scrolling `handle` from a middle-button press at `event`.
/// Pressing the wheel again while it runs turns it off.
pub fn begin<H: ScrollbarHandle + Clone + 'static>(
    event: &MouseDownEvent,
    handle: &H,
    window: &mut Window,
) {
    if active(window) {
        end(window);
        return;
    }
    let id = window.window_handle().window_id();
    PANS.with(|pans| {
        pans.borrow_mut().insert(
            id,
            Pan {
                handle: Rc::new(handle.clone()),
                anchor: event.position,
                pointer: event.position,
                last: Instant::now(),
            },
        );
    });
    window.refresh();
    schedule(window);
}

/// Window-wide mouse listeners for the gesture, painted by the workspace
/// root so pointer moves reach the scroll even over occluding elements.
pub fn listener() -> impl gpui_kit::IntoElement {
    canvas(
        |_, _, _| {},
        |_, (), window, _| {
            window.on_mouse_event(|event: &MouseMoveEvent, _, window, _| {
                if active(window) {
                    moved(window, event.position);
                }
            });
            window.on_mouse_event(|event: &MouseDownEvent, _, window, _| {
                if event.button == MouseButton::Left || event.button == MouseButton::Right {
                    end(window);
                }
            });
        },
    )
    .absolute()
    .w(px(1.))
    .h(px(1.))
}

/// Schedules the next auto-scroll step after the coming frame.
fn schedule(window: &mut Window) {
    window.on_next_frame(|window, _| {
        if frame(window) {
            schedule(window);
        }
    });
}

/// Whether auto-scrolling is in progress in this window.
pub fn active(window: &Window) -> bool {
    PANS.with(|pans| {
        pans.borrow()
            .contains_key(&window.window_handle().window_id())
    })
}

/// Where the wheel went down, while auto-scrolling in this window.
pub fn anchor(window: &Window) -> Option<Point<Pixels>> {
    PANS.with(|pans| {
        pans.borrow()
            .get(&window.window_handle().window_id())
            .map(|pan| pan.anchor)
    })
}

/// Tells the scroll loop where the pointer has moved.
pub fn moved(window: &Window, position: Point<Pixels>) {
    PANS.with(|pans| {
        if let Some(pan) = pans
            .borrow_mut()
            .get_mut(&window.window_handle().window_id())
        {
            pan.pointer = position;
        }
    });
}

/// Ends auto-scrolling in this window.
pub fn end(window: &mut Window) {
    let removed = PANS.with(|pans| {
        pans.borrow_mut()
            .remove(&window.window_handle().window_id())
            .is_some()
    });
    if removed {
        window.refresh();
    }
}

/// Applies one frame of auto-scrolling. Returns whether the gesture is still
/// active and the loop should keep going.
fn frame(window: &mut Window) -> bool {
    let id = window.window_handle().window_id();
    let now = Instant::now();
    let step = PANS.with(|pans| {
        let mut pans = pans.borrow_mut();
        let pan = pans.get_mut(&id)?;
        let dt = now
            .saturating_duration_since(pan.last)
            .as_secs_f32()
            .min(0.05);
        pan.last = now;
        let dx = f32::from(pan.pointer.x - pan.anchor.x);
        let dy = f32::from(pan.pointer.y - pan.anchor.y);
        Some((
            pan.handle.clone(),
            point(px(-speed(dx) * dt), px(-speed(dy) * dt)),
        ))
    });
    let Some((handle, delta)) = step else {
        return false;
    };
    if delta.x != px(0.) || delta.y != px(0.) {
        let viewport = handle.viewport_bounds();
        let content = handle.content_size();
        let offset = clamped_offset(
            handle.offset(),
            delta,
            content.width - viewport.size.width,
            content.height - viewport.size.height,
        );
        if offset != handle.offset() {
            handle.set_offset(offset);
            window.refresh();
        }
    }
    true
}

/// Signed scrolling speed for a pointer this far from the anchor.
fn speed(distance: f32) -> f32 {
    let beyond = (distance.abs() - DEAD_ZONE).max(0.);
    let speed = (beyond * RAMP).min(MAX_SPEED);
    if distance < 0. { -speed } else { speed }
}

/// Scroll offset after moving by `delta` from `start`, kept inside the
/// content.
fn clamped_offset(
    start: Point<Pixels>,
    delta: Point<Pixels>,
    max_x: Pixels,
    max_y: Pixels,
) -> Point<Pixels> {
    let max_x = max_x.max(px(0.));
    let max_y = max_y.max(px(0.));
    let next = |value: Pixels, delta: Pixels, max: Pixels| (-max).max((value + delta).min(px(0.)));
    point(next(start.x, delta.x, max_x), next(start.y, delta.y, max_y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_keeps_the_offset_inside_the_content() {
        let start = point(px(0.), px(-40.));
        assert_eq!(
            clamped_offset(start, point(px(0.), px(-20.)), px(0.), px(100.)),
            point(px(0.), px(-60.))
        );
        assert_eq!(
            clamped_offset(start, point(px(0.), px(-500.)), px(0.), px(100.)),
            point(px(0.), px(-100.))
        );
        assert_eq!(
            clamped_offset(start, point(px(0.), px(200.)), px(0.), px(100.)),
            point(px(0.), px(0.))
        );
    }

    #[test]
    fn speed_grows_past_the_dead_zone_and_reverses_with_the_pointer() {
        assert_eq!(speed(0.), 0.);
        assert_eq!(speed(DEAD_ZONE), 0.);
        assert!(speed(100.) > speed(30.));
        assert_eq!(speed(-100.), -speed(100.));
        assert_eq!(speed(100_000.), MAX_SPEED);
    }
}
