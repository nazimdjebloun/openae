//! One picture with the room to itself, as a file tab shows it: fitted at
//! first, zoomed with the wheel or the buttons and moved with the mouse. A
//! diff tab shows two, and each follows how the other is moved.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, CursorStyle, Entity, EventEmitter, ImageSource, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, PinchEvent, Pixels, Point, Render,
    ScrollEvent, Size, Task, Window, canvas, checkerboard, div, img, point, px, size,
};

use super::load::{self, Loaded, Wanted};
use crate::ui::components::icon_button;
use crate::ui::tokens::picture as look;
use crate::ui::tokens::{color, space, text};

/// How long a size has to last before the picture is read for it. Until then
/// the graphics card stretches the one there is.
const SETTLE: Duration = Duration::from_millis(160);
/// The most a picture is enlarged, and how much of its fitted size it is
/// shrunk to.
const LARGEST: f32 = 32.;
const SMALLEST: f32 = 0.1;
/// One press of a zoom button, and how far a wheel has to turn for as much.
const STEP: f32 = 1.25;
const TURN: f32 = 90.;
/// The most pixels decoded, and the longest side: graphics cards take no
/// longer one.
const MOST_PIXELS: f32 = 24_000_000.;
const LONGEST: f32 = 8192.;
/// The most memory the frames of one that moves take. A longer one stands
/// still.
const MOST_MOVING: usize = 192 * 1024 * 1024;

/// Where a picture comes from.
enum Source {
    File(PathBuf),
    /// Read already, such as a version of it that git keeps.
    Bytes(Arc<Vec<u8>>),
}

/// The user zoomed or moved a picture. Another version of it beside it can
/// [`PictureStage::follow`].
#[derive(Clone, Copy)]
pub struct Moved {
    zoom: Zoomed,
    /// Its offset, as a part of the size it is drawn at.
    offset: Point<f32>,
    scale: f32,
}

#[derive(Clone, Copy)]
enum Zoomed {
    No,
    /// This many times larger than it was.
    By(f32),
    /// See [`PictureStage::zoom`].
    To(Option<f32>),
}

/// See the module's docs.
pub struct PictureStage {
    source: Source,
    shown: Option<Loaded>,
    /// It can't be read.
    missing: bool,
    /// The size it is read for, in the screen's pixels.
    asked: Option<(u32, u32)>,
    reading: Option<Task<()>>,
    /// How much larger than itself it is shown. `None` fits it in the room.
    zoom: Option<f32>,
    /// How far its middle is from the room's.
    offset: Point<Pixels>,
    room: Bounds<Pixels>,
    /// Where a drag started, and the offset it found.
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
}

impl EventEmitter<Moved> for PictureStage {}

impl PictureStage {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        Self::of(Source::File(path), cx)
    }

    /// One whose file is read already.
    pub fn of_bytes(bytes: Arc<Vec<u8>>, cx: &mut Context<Self>) -> Self {
        Self::of(Source::Bytes(bytes), cx)
    }

    fn of(source: Source, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            if let Some(old) = this.shown.take() {
                cx.drop_image(old.image, None);
            }
        })
        .detach();
        Self {
            source,
            shown: None,
            missing: false,
            asked: None,
            reading: None,
            zoom: None,
            offset: Point::default(),
            room: Bounds::default(),
            drag: None,
        }
    }

    /// The file changed. The picture there was stays until the new one is
    /// read.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.asked = None;
        self.reading = None;
        cx.notify();
    }

    /// Shows another version in place of the one there is, as
    /// [`Self::reload`] does.
    pub fn set_bytes(&mut self, bytes: Arc<Vec<u8>>, cx: &mut Context<Self>) {
        self.source = Source::Bytes(bytes);
        self.reload(cx);
    }

    /// `1280 × 720 · 240 KB`, once it is read.
    pub fn about(&self) -> Option<String> {
        self.shown.as_ref().map(Loaded::about)
    }

    /// Reads it for the size it is shown at, unless that is what there is.
    fn read(&mut self, scale: f32, cx: &mut Context<Self>) {
        if self.room.size.width < px(1.) || self.room.size.height < px(1.) {
            return;
        }
        let wanted = match &self.shown {
            // Its frames are read once: they take long, and all of them would
            // stop while they are.
            Some(shown) if shown.moves() && self.asked.is_some() => return,
            Some(shown) => {
                let at = self.drawn(shown, scale);
                let (mut width, mut height) =
                    (f32::from(at.width) * scale, f32::from(at.height) * scale);
                // Pixels it doesn't have are not made up.
                let own = if shown.vector {
                    1.
                } else {
                    (shown.width / width).min(1.)
                };
                let least = own
                    .min(LONGEST / width.max(height))
                    .min((MOST_PIXELS / (width * height)).sqrt());
                (width, height) = (width * least, height * least);
                let there = shown.image.size(0);
                let close = |there: i32, wanted: f32| (there as f32 - wanted).abs() < 1.5;
                if self.asked.is_some()
                    && close(there.width.0, width)
                    && close(there.height.0, height)
                {
                    return;
                }
                (width.round().max(1.) as u32, height.round().max(1.) as u32)
            }
            None => {
                let room = fitting(self.room.size);
                let side = |side: Pixels| (f32::from(side) * scale).round().max(1.) as u32;
                (side(room.width), side(room.height))
            }
        };
        if self.asked == Some(wanted) {
            return;
        }
        let first = self.asked.replace(wanted).is_none();
        let (path, bytes) = match &self.source {
            Source::File(path) => (path.clone(), None),
            Source::Bytes(bytes) => (PathBuf::new(), Some(bytes.clone())),
        };
        let wanted = Wanted {
            path,
            instead: None,
            width: wanted.0,
            height: wanted.1,
            fills: false,
        };
        self.reading = Some(cx.spawn(async move |this, cx| {
            if !first {
                cx.background_executor().timer(SETTLE).await;
            }
            let read = cx.background_spawn(async move {
                let bytes = match bytes {
                    Some(bytes) => bytes,
                    None => Arc::new(load::read(&wanted.path)?),
                };
                load::decode_moving(&bytes, &wanted, MOST_MOVING)
                    .or_else(|| load::decode(&bytes, &wanted))
            });
            let read = read.await;
            this.update(cx, |this, cx| {
                this.missing = read.is_none();
                if let Some(old) = std::mem::replace(&mut this.shown, read) {
                    cx.drop_image(old.image, None);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Its size at a zoom of one: pixel for pixel, or for a drawing as large
    /// as it says.
    fn own(shown: &Loaded, scale: f32) -> Size<Pixels> {
        let unit = if shown.vector { 1. } else { 1. / scale };
        size(px(shown.width * unit), px(shown.height * unit))
    }

    /// The zoom that fits it in the room. Only a small drawing is enlarged.
    fn fit(&self, shown: &Loaded, scale: f32) -> f32 {
        let own = Self::own(shown, scale);
        let room = fitting(self.room.size);
        let larger = look::small_drawing() / own.width.max(own.height);
        // Not by a little: that would only look like a wrong size.
        let most = if shown.vector && larger > 2. {
            larger
        } else {
            1.
        };
        (room.width / own.width)
            .min(room.height / own.height)
            .min(most)
    }

    /// The size it is drawn at.
    fn drawn(&self, shown: &Loaded, scale: f32) -> Size<Pixels> {
        let zoom = self.zoom.unwrap_or_else(|| self.fit(shown, scale));
        Self::own(shown, scale)
            .map(|side| px((f32::from(side) * zoom * scale).round().max(1.) / scale))
    }

    /// A zoom within what is allowed for a picture that fits at `fit`.
    fn allowed(zoom: f32, fit: f32) -> f32 {
        zoom.clamp((fit * SMALLEST).min(SMALLEST), LARGEST.max(fit))
    }

    /// Shows it at `zoom`, with what is at `about` staying there. Returns how
    /// many times larger that made it.
    fn zoom_to(
        &mut self,
        zoom: Option<f32>,
        about: Option<Point<Pixels>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> f32 {
        let Some(shown) = self.shown.clone() else {
            return 1.;
        };
        let scale = window.scale_factor();
        let fit = self.fit(&shown, scale);
        let before = self.zoom.unwrap_or(fit);
        self.zoom = zoom.map(|zoom| Self::allowed(zoom, fit));
        let grown = self.zoom.unwrap_or(fit) / before;
        let from = about.map_or(Point::default(), |about| about - self.room.center());
        self.offset = from - (from - self.offset) * grown;
        self.hold(scale);
        cx.notify();
        grown
    }

    /// Tells those that follow it how it was moved.
    fn moved(&self, zoom: Zoomed, window: &Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else {
            return;
        };
        let scale = window.scale_factor();
        let drawn = self.drawn(shown, scale);
        cx.emit(Moved {
            zoom,
            offset: point(self.offset.x / drawn.width, self.offset.y / drawn.height),
            scale,
        });
    }

    /// Moves it as another version of it was, so that both show the same
    /// part, also when one is larger than the other.
    pub fn follow(&mut self, moved: Moved, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.clone() else {
            return;
        };
        let fit = self.fit(&shown, moved.scale);
        match moved.zoom {
            Zoomed::No => {}
            Zoomed::By(times) => {
                self.zoom = Some(Self::allowed(self.zoom.unwrap_or(fit) * times, fit));
            }
            Zoomed::To(zoom) => self.zoom = zoom.map(|zoom| Self::allowed(zoom, fit)),
        }
        let drawn = self.drawn(&shown, moved.scale);
        self.offset = point(drawn.width * moved.offset.x, drawn.height * moved.offset.y);
        self.hold(moved.scale);
        cx.notify();
    }

    fn zoom_by(
        &mut self,
        times: f32,
        about: Option<Point<Pixels>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(shown) = &self.shown {
            let now = self
                .zoom
                .unwrap_or_else(|| self.fit(shown, window.scale_factor()));
            let grown = self.zoom_to(Some(now * times), about, window, cx);
            self.moved(Zoomed::By(grown), window, cx);
        }
    }

    /// Turns between fitted and its own size.
    fn turn(&mut self, about: Option<Point<Pixels>>, window: &Window, cx: &mut Context<Self>) {
        let zoom = if self.zoom.is_none() { Some(1.) } else { None };
        self.zoom_to(zoom, about, window, cx);
        self.moved(Zoomed::To(zoom), window, cx);
    }

    /// Keeps it from leaving the room.
    fn hold(&mut self, scale: f32) {
        let Some(shown) = &self.shown else {
            return;
        };
        let drawn = self.drawn(shown, scale);
        let held = |offset: Pixels, drawn: Pixels, room: Pixels| {
            let most = ((drawn - room) / 2.).max(px(0.));
            offset.clamp(-most, most)
        };
        self.offset = point(
            held(self.offset.x, drawn.width, self.room.size.width),
            held(self.offset.y, drawn.height, self.room.size.height),
        );
    }

    fn wheel(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let turned = event.delta.pixel_delta(look::wheel_line());
        if event.modifiers.secondary(cx) {
            let times = STEP.powf(f32::from(turned.y) / TURN);
            self.zoom_by(times, Some(event.position), window, cx);
        } else {
            self.offset += turned;
            self.hold(window.scale_factor());
            self.moved(Zoomed::No, window, cx);
            cx.notify();
        }
        cx.stop_propagation();
    }

    /// The buttons over it, for the bar of its tab.
    pub fn controls(this: &Entity<Self>, window: &Window, cx: &App) -> Vec<AnyElement> {
        let stage = this.read(cx);
        let Some(shown) = &stage.shown else {
            return Vec::new();
        };
        let zoom = stage
            .zoom
            .unwrap_or_else(|| stage.fit(shown, window.scale_factor()));
        let zoomed = |times: f32| {
            let this = this.clone();
            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.zoom_by(times, None, window, cx));
            }
        };
        let fitted = stage.zoom.is_none();
        let turned = this.clone();
        vec![
            icon_button("picture-smaller", IconName::ZoomOut, "Zoom out")
                .on_click(zoomed(1. / STEP))
                .into_any_element(),
            div()
                .w(look::percent())
                .flex_shrink_0()
                .text_center()
                .text_size(text::xs())
                .text_color(color::text_secondary())
                .child(format!("{:.0}%", zoom * 100.))
                .into_any_element(),
            icon_button("picture-larger", IconName::ZoomIn, "Zoom in")
                .on_click(zoomed(STEP))
                .into_any_element(),
            if fitted {
                icon_button("picture-fit", IconName::Scan, "Show at its own size")
            } else {
                icon_button("picture-fit", IconName::Maximize, "Fit in the tab")
            }
            .on_click(move |_, window, cx| {
                turned.update(cx, |this, cx| this.turn(None, window, cx));
            })
            .into_any_element(),
        ]
    }

    fn picture(&self, shown: &Loaded, scale: f32) -> AnyElement {
        let drawn = self.drawn(shown, scale);
        // On whole pixels, or half a one would blur it.
        let whole = |at: Pixels| px((f32::from(at) * scale).round() / scale);
        let at = point(
            whole((self.room.size.width - drawn.width) / 2. + self.offset.x),
            whole((self.room.size.height - drawn.height) / 2. + self.offset.y),
        );
        div()
            .absolute()
            .left(at.x)
            .top(at.y)
            .w(drawn.width)
            .h(drawn.height)
            .when(shown.clear, |ground| {
                ground.bg(checkerboard(color::pressed(), look::check()))
            })
            .child(
                img(ImageSource::Render(shown.image.clone()))
                    .id("picture-stage-face")
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
            .into_any_element()
    }
}

/// The room a picture is fitted in.
fn fitting(room: Size<Pixels>) -> Size<Pixels> {
    room.map(|side| (side - look::margin() * 2.).max(px(1.)))
}

impl Render for PictureStage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = window.scale_factor();
        self.hold(scale);
        self.read(scale, cx);
        let measured = cx.entity();
        let measure = canvas(
            move |room, _, cx| {
                if measured.read(cx).room != room {
                    // Once this frame is drawn: a view can't ask for the next
                    // one while it is.
                    cx.defer(move |cx| {
                        measured.update(cx, |this, cx| {
                            this.room = room;
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .size_full();
        let face = match &self.shown {
            Some(shown) => Some(self.picture(shown, scale)),
            None if self.missing => Some(
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(space::s2())
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(
                        Icon::new(IconName::ImageOff)
                            .size(look::missing())
                            .text_color(color::text_tertiary()),
                    )
                    .child("This picture can't be read.")
                    .into_any_element(),
            ),
            None => None,
        };
        let moves = self.shown.as_ref().is_some_and(|shown| {
            let drawn = self.drawn(shown, scale);
            drawn.width > self.room.size.width || drawn.height > self.room.size.height
        });
        h_flex()
            .id("picture-stage")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(color::sunken())
            .when(moves, |stage| {
                stage.cursor(if self.drag.is_some() {
                    CursorStyle::ClosedHand
                } else {
                    CursorStyle::OpenHand
                })
            })
            .child(measure)
            .children(face)
            .on_scroll(cx.listener(Self::wheel))
            .on_pinch(cx.listener(|this, event: &PinchEvent, window, cx| {
                this.zoom_by(1. + event.delta, Some(event.position), window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if event.click_count == 2 {
                        this.turn(Some(event.position), window, cx);
                    }
                    this.drag = Some((event.position, this.offset));
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                let Some((from, offset)) = this.drag else {
                    return;
                };
                if event.pressed_button == Some(MouseButton::Left) {
                    this.offset = offset + (event.position - from);
                    this.hold(window.scale_factor());
                    this.moved(Zoomed::No, window, cx);
                } else {
                    this.drag = None;
                }
                cx.notify();
            }))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| {
                if this.drag.take().is_some() {
                    cx.notify();
                }
            }))
    }
}
