//! Pictures in Markdown: written into the text itself, or files of the
//! project a Markdown file links to.
//!
//! Text comes from anywhere, so it never gets to name a file by itself:
//! whoever draws it decides what a link stands for. Nothing is fetched from
//! the web.

use std::future::Future;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use gpui_kit::{
    App, Asset, ImageCacheError, ImageSource, RenderImage, SharedUri, SvgRenderer, Window,
};
use image::RgbaImage;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};

use super::load::{Shelf, Wanted, decode, decode_moving, read};
use super::svg::Drawing;
use crate::ui::tokens::size;

/// The tallest a picture in text is decoded.
const TALLEST: u32 = 8192;
/// The most memory the frames of one that moves take. A longer one stands
/// still.
const MOST_MOVING: usize = 64 * 1024 * 1024;

/// A picture file a text may show.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Linked {
    pub path: PathBuf,
    /// The folder it has to be in, once links are followed.
    pub within: PathBuf,
    /// Another number reads the file again.
    pub version: u32,
}

/// A picture fetched by the caller, such as a file from a GitHub repo.
#[derive(Clone)]
struct Remote {
    /// Tells it apart from other pictures and other versions of itself.
    key: String,
    version: u32,
    load: Arc<dyn Fn() -> Option<Vec<u8>> + Send + Sync>,
}

impl PartialEq for Remote {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.version == other.version
    }
}

impl Eq for Remote {}

impl Hash for Remote {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
        self.version.hash(state);
    }
}

#[derive(Clone, PartialEq, Eq)]
enum From {
    /// In the text, as a `data:` address.
    Written(SharedUri),
    File(Linked),
    Remote(Remote),
}

impl Hash for From {
    fn hash<H: Hasher>(&self, state: &mut H) {
        /// Enough to tell pictures apart: one can be megabytes of text, and
        /// is looked up on every frame.
        const ENDS: usize = 128;
        match self {
            Self::Written(address) => {
                let text = address.as_bytes();
                text.len().hash(state);
                text[..text.len().min(ENDS)].hash(state);
                text[text.len().saturating_sub(ENDS)..].hash(state);
            }
            Self::File(file) => file.hash(state),
            Self::Remote(remote) => remote.hash(state),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Asked {
    from: From,
    /// The widest it is shown, and the screen's pixels for each of these, in
    /// hundredths.
    width: u32,
    scale: u32,
}

struct Decode;

impl Asset for Decode {
    type Source = Asked;
    type Output = Option<Arc<RenderImage>>;

    fn load(
        asked: Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let svg = cx.svg_renderer();
        async move {
            let bytes = match &asked.from {
                From::Written(address) => written(address)?,
                From::File(file) => {
                    let real = file.path.canonicalize().ok()?;
                    if !real.starts_with(file.within.canonicalize().ok()?) {
                        return None;
                    }
                    read(&real)?
                }
                From::Remote(remote) => (remote.load)()?,
            };
            if image::guess_format(&bytes).is_err() {
                return shape(&bytes, asked.width as f32, &svg);
            }
            let wanted = Wanted {
                path: PathBuf::new(),
                instead: None,
                width: (asked.width * asked.scale / 100).max(1),
                height: TALLEST,
                fills: false,
            };
            decode_moving(&bytes, &wanted, MOST_MOVING)
                .or_else(|| decode(&bytes, &wanted))
                .map(|loaded| loaded.image)
        }
    }
}

/// The bytes in a `data:` address.
fn written(address: &str) -> Option<Vec<u8>> {
    let (about, data) = address.get("data:".len()..)?.split_once(',')?;
    let data = percent_encoding::percent_decode_str(data);
    if about.to_ascii_lowercase().ends_with(";base64") {
        let text: Vec<u8> = data.filter(|byte| !byte.is_ascii_whitespace()).collect();
        BASE64.decode(text).ok()
    } else {
        Some(data.collect())
    }
}

/// An SVG, no wider than `widest`.
fn shape(bytes: &[u8], widest: f32, svg: &SvgRenderer) -> Option<Arc<RenderImage>> {
    /// Drawn this much larger than it is shown, for sharp edges. GPUI does
    /// the same to every SVG.
    const DOUBLED: f32 = 2.;
    let drawing = Drawing::read(bytes)?;
    let (width, _) = drawing.size();
    let shown = (widest / width).min(1.);
    let pixels = drawing.draw(shown * DOUBLED)?;
    doubled(&pixels, svg)
}

/// `pixels` as a picture shown at half their size. Only GPUI's own renderer
/// can make one, so it gets them in an SVG that holds nothing else.
fn doubled(pixels: &RgbaImage, svg: &SvgRenderer) -> Option<Arc<RenderImage>> {
    let (width, height) = (
        f64::from(pixels.width()) / 2.,
        f64::from(pixels.height()) / 2.,
    );
    let mut png = Vec::new();
    let packed =
        PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::NoFilter);
    pixels.write_with_encoder(packed).ok()?;
    let png = BASE64.encode(png);
    let holder = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\">\
         <image width=\"{width}\" height=\"{height}\" href=\"data:image/png;base64,{png}\"/></svg>"
    );
    svg.render_single_frame(holder.as_bytes(), 1.).ok()
}

/// What a picture in someone's text shows: one written into the text itself.
/// For [`TextView::image_source`](gpui_kit::component::text::TextView::image_source).
pub fn in_text(address: &SharedUri) -> ImageSource {
    let kind = address.get(.."data:".len());
    if kind.is_some_and(|kind| kind.eq_ignore_ascii_case("data:")) {
        source(From::Written(address.clone()))
    } else {
        address.clone().into()
    }
}

/// `file` as a picture in text, or a broken one without it.
pub fn linked(file: Option<Linked>) -> ImageSource {
    match file {
        Some(file) => source(From::File(file)),
        None => unavailable(),
    }
}

/// A picture the caller fetches itself, cached by `key` and `version`.
///
/// The loader runs off the UI thread, so it may make a network request.
pub fn remote(
    key: impl Into<String>,
    version: u32,
    load: impl Fn() -> Option<Vec<u8>> + Send + Sync + 'static,
) -> ImageSource {
    source(From::Remote(Remote {
        key: key.into(),
        version,
        load: Arc::new(load),
    }))
}

/// A picture that can't be shown here, such as one from another site.
pub fn unavailable() -> ImageSource {
    ImageSource::Custom(Arc::new(|_, _| {
        Some(Err(ImageCacheError::Asset(
            "This picture isn't available here.".into(),
        )))
    }))
}

fn missing() -> ImageCacheError {
    ImageCacheError::Asset("There is no such picture in the project.".into())
}

fn source(from: From) -> ImageSource {
    ImageSource::Custom(Arc::new(move |window: &mut Window, cx: &mut App| {
        let asked = Asked {
            from: from.clone(),
            width: f32::from(size::reading_column()) as u32,
            scale: (window.scale_factor() * 100.).round() as u32,
        };
        let read = window.use_asset::<Decode>(&asked, cx);
        let bytes = match &read {
            Some(Some(image)) => super::load::weight(image),
            _ => 0,
        };
        for old in cx.default_global::<Shelf<Asked>>().show(&asked, bytes) {
            let image = cx.fetch_asset::<Decode>(&old).flatten();
            cx.remove_asset::<Decode>(&old);
            if let Some(image) = image {
                cx.drop_image(image, Some(&mut *window));
            }
        }
        read.map(|image| image.ok_or_else(missing))
    }))
}
