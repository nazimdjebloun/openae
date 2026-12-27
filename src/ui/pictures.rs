//! Pictures from the disk: small previews to show among other things, the
//! viewer that opens over the window at a click and steps through many, the
//! one a file or diff tab shows, those in Markdown, and the icons of projects.
//!
//! Files are read, decoded and shrunk off the UI thread, each to about the
//! size it is shown at, and only the ones shown lately are kept. A
//! conversation can hold hundreds of screenshots.

mod icon;
mod inline;
mod load;
mod stage;
mod svg;
mod viewer;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Div, FontWeight, ImageSource, IntoElement, ObjectFit, Pixels, Role,
    SharedString, Size, Stateful, Window, div, img, px, size,
};

use self::load::{Look, Wanted};
use crate::ui::components::skeleton;
use crate::ui::tokens::{color, radius, space, text};

pub use icon::icon;
pub use inline::{Linked, in_text, linked, remote, unavailable};
pub use load::MAX_FILE;
pub use stage::{Moved, PictureStage};
pub use viewer::open;

/// Tiles shown before the rest fold into a "+N" one, which opens the viewer.
const MAX_TILES: usize = 8;

/// Whether a path ends like a picture openAE can show.
pub fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|ending| ending.to_str())
        .is_some_and(|ending| {
            matches!(
                ending.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg"
            )
        })
}

/// A picture on the disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    path: PathBuf,
    /// Where else to look when `path` is gone.
    instead: Option<PathBuf>,
    name: SharedString,
}

impl Picture {
    pub fn new(path: PathBuf) -> Self {
        Self {
            name: file_name(&path),
            path,
            instead: None,
        }
    }

    /// The file it is in.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// openAE's own copy of a picture that came from `original`, whose name it
    /// goes by.
    pub fn copy_of(original: PathBuf, copy: PathBuf) -> Self {
        Self {
            name: file_name(&original),
            path: copy,
            instead: Some(original),
        }
    }

    /// openAE's own copy of a picture that never had a file, such as a
    /// screenshot a tool took.
    pub fn unnamed(copy: PathBuf) -> Self {
        Self {
            name: "Image".into(),
            path: copy,
            instead: None,
        }
    }

    /// The picture for a box this large on the screen.
    fn within(&self, room: Size<Pixels>, fills: bool, window: &Window) -> Wanted {
        let side = |side: Pixels| (f32::from(side) * window.scale_factor()).round().max(1.) as u32;
        Wanted {
            path: self.path.clone(),
            instead: self.instead.clone(),
            width: side(room.width),
            height: side(room.height),
            fills,
        }
    }
}

fn file_name(path: &Path) -> SharedString {
    path.file_name()
        .map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
        .into()
}

/// Opens the picture at an index.
type OnOpen = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A picture in a box: filling it, or whole in the middle of it. `room` is
/// the box's size.
fn face(
    picture: &Picture,
    room: Size<Pixels>,
    fills: bool,
    round: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    match load::look(&picture.within(room, fills, window), window, cx) {
        Look::Ready(loaded) if fills => img(ImageSource::Render(loaded.image))
            .size_full()
            .rounded(round)
            .object_fit(ObjectFit::Cover)
            .into_any_element(),
        Look::Ready(loaded) => {
            let drawn = loaded.drawn(window.scale_factor());
            h_flex()
                .size_full()
                .items_center()
                .justify_center()
                .child(
                    img(ImageSource::Render(loaded.image))
                        .flex_shrink_0()
                        .w(drawn.width)
                        .h(drawn.height)
                        .rounded(round)
                        .object_fit(ObjectFit::Fill),
                )
                .into_any_element()
        }
        Look::Loading => skeleton(
            SharedString::from(format!("picture-wait-{}", picture.path.display())),
            0,
            div().size_full().rounded(round).bg(color::hover()),
        ),
        Look::Missing => h_flex()
            .size_full()
            .items_center()
            .justify_center()
            .child(
                Icon::new(IconName::ImageOff)
                    .size(px(16.))
                    .text_color(color::text_tertiary()),
            )
            .into_any_element(),
    }
}

/// A picture cut to fill a square, for a chip or a row.
#[derive(IntoElement)]
pub struct Thumbnail {
    picture: Picture,
    side: Pixels,
    round: Pixels,
}

/// See [`Thumbnail`].
pub fn thumbnail(path: &Path, side: Pixels, round: Pixels) -> Thumbnail {
    Thumbnail {
        picture: Picture::new(path.to_path_buf()),
        side,
        round,
    }
}

impl RenderOnce for Thumbnail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .flex_shrink_0()
            .size(self.side)
            .rounded(self.round)
            .child(face(
                &self.picture,
                size(self.side, self.side),
                true,
                self.round,
                window,
                cx,
            ))
    }
}

/// Previews of one or more pictures. Their room is as tall before they load
/// as after, so nothing under them moves.
#[derive(IntoElement)]
pub struct Previews {
    id: SharedString,
    pictures: Vec<Picture>,
    /// Against the right edge, as in a message of the user's.
    end: bool,
    on_open: OnOpen,
}

/// See [`Previews`]. `on_open` gets the index of the clicked picture.
pub fn previews(
    id: impl Into<SharedString>,
    pictures: Vec<Picture>,
    on_open: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Previews {
    Previews {
        id: id.into(),
        pictures,
        end: false,
        on_open: Rc::new(on_open),
    }
}

/// The room of a picture previewed by itself.
const CARD_HEIGHT: f32 = 200.;
const CARD_WIDTHS: (f32, f32) = (140., 420.);
/// One of several.
const TILE: Size<Pixels> = size(px(148.), px(104.));

impl Previews {
    pub fn at_end(mut self) -> Self {
        self.end = true;
        self
    }

    /// The clickable frame around one picture.
    fn frame(&self, at: usize, label: String) -> Stateful<Div> {
        let on_open = self.on_open.clone();
        div()
            .id(SharedString::from(format!("{}-{at}", self.id)))
            .role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            .focus_visible(|frame| frame.border_color(color::accent()))
            .relative()
            .flex_shrink_0()
            .overflow_hidden()
            .rounded(radius::LG)
            .bg(color::sunken())
            .border_1()
            .border_color(color::border_subtle())
            .cursor_pointer()
            .hover(|frame| frame.border_color(color::accent()))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                on_open(at, window, cx);
            })
    }

    /// One picture, whole, with its size under it.
    fn single(&self, picture: &Picture, window: &mut Window, cx: &mut App) -> AnyElement {
        let (narrow, wide) = CARD_WIDTHS;
        // Inside the frame's border.
        let room = size(px(wide - 2.), px(CARD_HEIGHT - 2.));
        let wanted = picture.within(room, false, window);
        let (width, about) = match load::look(&wanted, window, cx) {
            Look::Ready(loaded) => (
                (f32::from(loaded.drawn(window.scale_factor()).width) + 2.).clamp(narrow, wide),
                loaded.about(),
            ),
            Look::Loading => (narrow * 2., "Reading the picture…".to_owned()),
            Look::Missing => (narrow * 2., "This picture is no longer there".to_owned()),
        };
        v_flex()
            .w_full()
            .min_w_0()
            .gap(space::s1())
            .when(self.end, |card| card.items_end())
            .child(
                self.frame(0, format!("Open {}", picture.name))
                    .max_w_full()
                    .w(px(width))
                    .h(px(CARD_HEIGHT))
                    .child(face(picture, room, false, radius::LG - px(1.), window, cx)),
            )
            .child(
                div()
                    .text_size(text::xs())
                    .text_color(color::text_tertiary())
                    .child(about),
            )
            .into_any_element()
    }
}

impl RenderOnce for Previews {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if let [picture] = self.pictures.as_slice() {
            return self.single(picture, window, cx);
        }
        let count = self.pictures.len();
        let shown = count.min(MAX_TILES);
        let rest = count - shown;
        let mut tiles = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .gap(space::s2())
            .when(self.end, |tiles| tiles.justify_end());
        for (at, picture) in self.pictures[..shown].iter().enumerate() {
            let folded = at + 1 == shown && rest > 0;
            let label = if folded {
                format!("Open {} and {rest} more", picture.name)
            } else {
                format!("Open {}", picture.name)
            };
            let round = radius::LG - px(1.);
            let room = TILE.map(|side| side - px(2.));
            tiles = tiles.child(
                self.frame(at, label)
                    .w(TILE.width)
                    .h(TILE.height)
                    .child(face(picture, room, true, round, window, cx))
                    .children(folded.then(|| {
                        h_flex()
                            .absolute()
                            .inset_0()
                            .items_center()
                            .justify_center()
                            .rounded(round)
                            .bg(color::overlay().opacity(0.78))
                            .text_size(text::lg())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::text())
                            .child(format!("+{rest}"))
                    })),
            );
        }
        tiles.into_any_element()
    }
}
