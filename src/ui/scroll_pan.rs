//! Middle-button drag scrolling: press the wheel and drag a scrollable area,
//! like dragging a map. The gesture is tracked at the workspace root so the
//! pointer can leave the area before the button comes up.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::base::ScrollbarHandle;
use gpui_kit::{MouseDownEvent, Pixels, Point, Window, px};

thread_local! {
    static PANS: RefCell<HashMap<gpui_kit::WindowId, Pan>> = RefCell::new(HashMap::new());
}

struct Pan {
    handle: Rc<dyn ScrollbarHandle>,
    origin: Point<Pixels>,
    start: Point<Pixels>,
}

/// Starts panning `handle` from a middle-button press at `event`.
pub fn begin<H: ScrollbarHandle + Clone + 'static>(
    event: &MouseDownEvent,
    handle: &H,
    window: &Window,
) {
    let pan = Pan {
        handle: Rc::new(handle.clone()),
        origin: event.position,
        start: handle.offset(),
    };
    PANS.with(|pans| {
        pans.borrow_mut()
            .insert(window.window_handle().window_id(), pan);
    });
}

/// Whether a pan is in progress in this window.
pub fn active(window: &Window) -> bool {
    PANS.with(|pans| {
        pans.borrow()
            .contains_key(&window.window_handle().window_id())
    })
}

/// Moves the panning area to follow the pointer at `position`.
/// Returns whether anything changed.
pub fn drag(window: &mut Window, position: Point<Pixels>) -> bool {
    let mut changed = false;
    PANS.with(|pans| {
        let pans = pans.borrow();
        let Some(pan) = pans.get(&window.window_handle().window_id()) else {
            return;
        };
        let handle = &pan.handle;
        let viewport = handle.viewport_bounds();
        let content = handle.content_size();
        let delta = position - pan.origin;
        let offset = clamped_offset(
            pan.start,
            delta,
            content.width - viewport.size.width,
            content.height - viewport.size.height,
        );
        if offset != handle.offset() {
            handle.set_offset(offset);
            changed = true;
        }
    });
    changed
}

/// Ends the pan in this window.
pub fn end(window: &Window) {
    PANS.with(|pans| {
        pans.borrow_mut()
            .remove(&window.window_handle().window_id());
    });
}

/// Scroll offset after dragging by `delta` from `start`, kept inside the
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
    gpui_kit::point(next(start.x, delta.x, max_x), next(start.y, delta.y, max_y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_keeps_the_offset_inside_the_content() {
        let start = gpui_kit::point(px(0.), px(-40.));
        assert_eq!(
            clamped_offset(start, gpui_kit::point(px(0.), px(-20.)), px(0.), px(100.)),
            gpui_kit::point(px(0.), px(-60.))
        );
        assert_eq!(
            clamped_offset(start, gpui_kit::point(px(0.), px(-500.)), px(0.), px(100.)),
            gpui_kit::point(px(0.), px(-100.))
        );
        assert_eq!(
            clamped_offset(start, gpui_kit::point(px(0.), px(200.)), px(0.), px(100.)),
            gpui_kit::point(px(0.), px(0.))
        );
    }
}
