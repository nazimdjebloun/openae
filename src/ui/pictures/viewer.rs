//! The picture viewer: one picture as large as the window lets it, the ones
//! before and after it a key away, and a strip of them along the bottom.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, CursorStyle, FocusHandle, FontWeight, ImageSource,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels, Point, Render,
    Role, ScrollHandle, SharedString, Size, Window, div, img, point, px, size,
};

use super::load::{self, Loaded, Look, Wanted};
use super::{Picture, face};
use crate::ui::components::{icon_button, styled_dialog};
use crate::ui::tokens::{color, radius, space, text};

/// The longest side of a picture shown pixel for pixel.
const FULL: u32 = 4096;
/// The bar over the picture, and the strip under it.
const BAR: f32 = 44.;
const STRIP: f32 = 64.;
/// A thumbnail in the strip, with the gap after it.
const THUMB: f32 = 58.;
const THUMB_GAP: f32 = 6.;
const THUMB_HEIGHT: f32 = 42.;
/// Room kept between the picture and the edges around it.
const MARGIN: f32 = 20.;
/// The size a drawing smaller than this is shown at.
const VECTOR: f32 = 420.;
/// How far the mouse may move and still have clicked.
const STILL: Pixels = px(4.);

/// Opens the viewer over the window at one of `pictures`.
pub fn open(pictures: Vec<Picture>, at: usize, window: &mut Window, cx: &mut App) {
    if pictures.is_empty() {
        return;
    }
    let viewer = cx.new(|cx| Viewer::new(pictures, at, cx));
    let focus = viewer.read(cx).focus.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let room = room(window);
        styled_dialog(dialog, f32::from(room.width))
            .h(room.height)
            .child(viewer.clone())
    });
    // The keys that step go to the viewer, not to the dialog around it.
    window.focus(&focus, cx);
}

/// The viewer's size: the window less a margin around it.
fn room(window: &Window) -> Size<Pixels> {
    let view = window.viewport_size();
    size(
        (view.width - px(64.)).clamp(px(280.), px(1600.)),
        (view.height - px(80.)).max(px(240.)),
    )
}

struct Viewer {
    pictures: Vec<Picture>,
    at: usize,
    /// Shown pixel for pixel rather than fitted into the room.
    whole: bool,
    /// Where the whole picture is scrolled to.
    scroll: ScrollHandle,
    /// Where a drag of the whole picture started, and the scroll it found.
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    /// The mouse went too far since it was pressed to have clicked.
    dragged: bool,
    focus: FocusHandle,
    /// The large pictures in memory: this one and its neighbours.
    held: Vec<Wanted>,
    /// What was drawn last, and of which picture. It stands in while the same
    /// picture is read at another size.
    drawn: Option<(usize, Wanted)>,
}

impl Viewer {
    fn new(pictures: Vec<Picture>, at: usize, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            for wanted in this.held.drain(..) {
                load::forget(&wanted, None, cx);
            }
        })
        .detach();
        Self {
            at: at.min(pictures.len() - 1),
            pictures,
            whole: false,
            scroll: ScrollHandle::default(),
            drag: None,
            dragged: false,
            focus: cx.focus_handle(),
            held: Vec::new(),
            drawn: None,
        }
    }

    fn go(&mut self, to: usize, cx: &mut Context<Self>) {
        if to < self.pictures.len() && to != self.at {
            self.at = to;
            self.whole = false;
            cx.notify();
        }
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let to = if forward {
            Some(self.at + 1)
        } else {
            self.at.checked_sub(1)
        };
        if let Some(to) = to {
            self.go(to, cx);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "left" | "pageup" => self.step(false, cx),
            "right" | "pagedown" => self.step(true, cx),
            "home" => self.go(0, cx),
            "end" => self.go(self.pictures.len() - 1, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The picture on show, with the ones a step away read ahead and the ones
    /// further off let go of.
    fn current(
        &mut self,
        stage: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Look {
        let room = stage.map(|side| (side - px(MARGIN * 2.)).max(px(1.)));
        let near: Vec<Wanted> = [Some(self.at), Some(self.at + 1), self.at.checked_sub(1)]
            .into_iter()
            .flatten()
            .filter_map(|at| Some((at, self.pictures.get(at)?)))
            .map(|(at, picture)| {
                let mut wanted = picture.within(room, false, window);
                if self.whole && at == self.at {
                    (wanted.width, wanted.height) = (FULL, FULL);
                }
                wanted
            })
            .collect();
        let look = load::peek(&near[0], window, cx);
        let before = if matches!(look, Look::Loading) {
            self.drawn.take().filter(|(at, _)| *at == self.at)
        } else {
            None
        };
        self.drawn = before
            .clone()
            .or_else(|| (!matches!(look, Look::Loading)).then(|| (self.at, near[0].clone())));
        let before = before.map(|(_, wanted)| wanted);
        for wanted in std::mem::take(&mut self.held) {
            if !near.contains(&wanted) && before.as_ref() != Some(&wanted) {
                load::forget(&wanted, Some(&mut *window), cx);
            }
        }
        for ahead in near.iter().skip(1) {
            load::peek(ahead, window, cx);
        }
        self.held = near;
        match before {
            Some(before) => {
                let look = load::peek(&before, window, cx);
                if !self.held.contains(&before) {
                    self.held.push(before);
                }
                look
            }
            None => look,
        }
    }

    /// Turns between fitted and pixel for pixel, keeping what was clicked
    /// under the mouse.
    fn toggle(
        &mut self,
        at: Point<Pixels>,
        fitted: Size<Pixels>,
        full: Size<Pixels>,
        stage: Size<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::take(&mut self.dragged) {
            return;
        }
        self.whole = !self.whole;
        if self.whole {
            let view = window.viewport_size();
            let middle = point(
                view.width / 2.,
                (view.height - room(window).height) / 2. + px(BAR) + stage.height / 2.,
            );
            let from = at - middle;
            let grown = full.width / fitted.width.max(px(1.));
            let scrolled = |full: Pixels, stage: Pixels, from: Pixels| {
                let most = (full - stage).max(px(0.));
                -((full - stage) / 2. + from * (grown - 1.)).clamp(px(0.), most)
            };
            self.scroll.set_offset(point(
                scrolled(full.width, stage.width, from.x),
                scrolled(full.height, stage.height, from.y),
            ));
        }
        cx.notify();
    }

    fn picture(
        &mut self,
        loaded: Loaded,
        stage: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scale = window.scale_factor();
        let longest = loaded.width.max(loaded.height);
        let own = if loaded.vector && longest < VECTOR {
            VECTOR / longest
        } else {
            1. / scale
        };
        let full = size(px(loaded.width * own), px(loaded.height * own));
        let fit = ((stage.width - px(MARGIN * 2.)) / full.width)
            .min((stage.height - px(MARGIN * 2.)) / full.height)
            .clamp(0.001, 1.);
        // Whole pixels, as the picture was decoded: half a one would blur it.
        let fitted = size(full.width * fit, full.height * fit)
            .map(|side| px((f32::from(side) * scale).round().max(1.) / scale));
        let grows = fit < 0.999;
        let whole = self.whole && grows;
        let shown = if whole { full } else { fitted };
        let face = div()
            .id("picture-face")
            .flex_shrink_0()
            .w(shown.width)
            .h(shown.height)
            .child(
                img(ImageSource::Render(loaded.image))
                    .size_full()
                    .rounded(radius::SM)
                    .object_fit(ObjectFit::Fill),
            )
            .when(grows, |face| {
                face.cursor(if whole {
                    CursorStyle::OpenHand
                } else {
                    CursorStyle::PointingHand
                })
                .on_click(cx.listener(
                    move |this, event: &ClickEvent, window, cx| {
                        this.toggle(event.position(), fitted, full, stage, window, cx);
                    },
                ))
            });
        if !whole {
            return h_flex()
                .size_full()
                .items_center()
                .justify_center()
                .child(face)
                .into_any_element();
        }
        div()
            .id("picture-whole")
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.drag = Some((event.position, this.scroll.offset()));
                    this.dragged = false;
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let Some((from, offset)) = this.drag else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    this.drag = None;
                    return;
                }
                let moved = event.position - from;
                if moved.x.abs() > STILL || moved.y.abs() > STILL {
                    this.dragged = true;
                }
                if this.dragged {
                    let most = this.scroll.max_offset();
                    let held = |value: Pixels, most: Pixels| value.clamp(-most.abs(), px(0.));
                    this.scroll.set_offset(point(
                        held(offset.x + moved.x, most.x),
                        held(offset.y + moved.y, most.y),
                    ));
                    cx.notify();
                }
            }))
            .child(
                // As large as the picture, or the room where that is larger,
                // so a long narrow one stays in the middle.
                h_flex()
                    .w(full.width.max(stage.width))
                    .h(full.height.max(stage.height))
                    .items_center()
                    .justify_center()
                    .child(face),
            )
            .into_any_element()
    }

    fn arrow(&self, forward: bool, cx: &mut Context<Self>) -> AnyElement {
        let (id, icon, label) = if forward {
            ("picture-next", IconName::ChevronRight, "Next picture")
        } else {
            ("picture-back", IconName::ChevronLeft, "Previous picture")
        };
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .absolute()
            .top(gpui_kit::relative(0.5))
            .mt(px(-18.))
            .map(|button| {
                if forward {
                    button.right(space::s3())
                } else {
                    button.left(space::s3())
                }
            })
            .size(px(36.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .occlude()
            .bg(color::overlay())
            .border_1()
            .border_color(color::border())
            .cursor_pointer()
            .hover(|button| button.border_color(color::accent()))
            .on_click(cx.listener(move |this, _, _, cx| this.step(forward, cx)))
            .child(Icon::new(icon).size(px(18.)).text_color(color::text()))
            .into_any_element()
    }

    /// The thumbnails around the picture on show: as many as fit, so the
    /// hundreds of a long conversation are never all read.
    fn strip(&self, width: Pixels, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let count = self.pictures.len();
        let fits = ((f32::from(width) - 32.) / THUMB).floor().clamp(3., 15.) as usize;
        let first = self
            .at
            .saturating_sub(fits / 2)
            .min(count.saturating_sub(fits));
        let last = (first + fits).min(count);
        let mut strip = h_flex()
            .w_full()
            .h(px(STRIP))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .gap(px(THUMB_GAP))
            .border_t_1()
            .border_color(color::border_subtle());
        for at in first..last {
            let picture = &self.pictures[at];
            let on = at == self.at;
            strip = strip.child(
                div()
                    .id(("picture-thumb", at))
                    .role(Role::Button)
                    .aria_label(format!("Show {}", picture.name))
                    .flex_shrink_0()
                    .w(px(THUMB - THUMB_GAP))
                    .h(px(THUMB_HEIGHT))
                    .rounded(radius::MD)
                    .border_1()
                    .border_color(if on {
                        color::accent()
                    } else {
                        color::border_subtle()
                    })
                    .bg(color::sunken())
                    .cursor_pointer()
                    .when(!on, |thumb| {
                        thumb.opacity(0.6).hover(|thumb| thumb.opacity(1.))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.go(at, cx)))
                    .child(face(
                        picture,
                        size(px(THUMB - THUMB_GAP - 2.), px(THUMB_HEIGHT - 2.)),
                        true,
                        radius::MD - px(1.),
                        window,
                        cx,
                    )),
            );
        }
        strip.into_any_element()
    }

    fn bar(&self, about: String) -> AnyElement {
        let picture = self.pictures[self.at].clone();
        let count = self.pictures.len();
        h_flex()
            .w_full()
            .h(px(BAR))
            .flex_shrink_0()
            .items_center()
            .gap(space::s3())
            .pl(space::s4())
            .pr(space::s2())
            .border_b_1()
            .border_color(color::border_subtle())
            .text_size(text::sm())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color::text())
                    .child(picture.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(about),
            )
            .children((count > 1).then(|| {
                div()
                    .flex_shrink_0()
                    .text_color(color::text_secondary())
                    .child(SharedString::from(format!("{} / {count}", self.at + 1)))
            }))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(px(2.))
                    .child(
                        icon_button(
                            "picture-open",
                            IconName::ExternalLink,
                            "Open in the default app",
                        )
                        .on_click(move |_, _, cx| {
                            let kept = [Some(&picture.path), picture.instead.as_ref()];
                            if let Some(path) =
                                kept.into_iter().flatten().find(|path| path.is_file())
                            {
                                cx.open_with_system(path);
                            }
                        }),
                    )
                    .child(
                        icon_button("picture-close", IconName::Close, "Close")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = room(window);
        let count = self.pictures.len();
        let many = count > 1;
        // The dialog's border takes a pixel on each side.
        let inner = size(room.width - px(2.), room.height - px(2.));
        let strip_height = if many { px(STRIP) } else { px(0.) };
        let stage = size(inner.width, inner.height - px(BAR) - strip_height);
        let look = self.current(stage, window, cx);
        let about = match &look {
            Look::Ready(loaded) => loaded.about(),
            Look::Loading | Look::Missing => String::new(),
        };
        let shown = match look {
            Look::Ready(loaded) => self.picture(loaded, stage, window, cx),
            Look::Loading => div().into_any_element(),
            Look::Missing => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(space::s2())
                .text_size(text::sm())
                .text_color(color::text_secondary())
                .child(
                    Icon::new(IconName::ImageOff)
                        .size(px(24.))
                        .text_color(color::text_tertiary()),
                )
                .child("This picture is no longer there, or can't be read.")
                .into_any_element(),
        };
        let back = (self.at > 0).then(|| self.arrow(false, cx));
        let next = (self.at + 1 < count).then(|| self.arrow(true, cx));
        let strip = many.then(|| self.strip(inner.width, window, cx));
        v_flex()
            .id("picture-viewer")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .w_full()
            .h(inner.height)
            .child(self.bar(about))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(stage.height)
                    .overflow_hidden()
                    .bg(color::sunken())
                    .child(shown)
                    .children(back)
                    .children(next),
            )
            .children(strip)
    }
}
