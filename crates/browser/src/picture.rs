//! The pictures of a page. Only the newest counts: one that is not looked at
//! in time is thrown away.

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use parking_lot::Mutex;
use serde_json::Value;
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

/// A page as it looked at one moment.
#[derive(Clone)]
pub struct Picture {
    /// Pixels across.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
    /// Four bytes a pixel: blue, green, red and nothing.
    pub bgra: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct Pictures(Arc<Mutex<Shelf>>);

#[derive(Default)]
struct Shelf {
    watched: bool,
    /// Came while another was being read.
    next: Option<String>,
    reading: bool,
    ready: Option<Picture>,
    /// The owner knows about `ready`, or an earlier one it didn't take.
    told: bool,
}

impl Pictures {
    /// Takes the newest picture.
    pub(crate) fn take(&self) -> Option<Picture> {
        let mut shelf = self.0.lock();
        shelf.told = false;
        shelf.ready.take()
    }

    pub(crate) fn watched(&self) -> bool {
        self.0.lock().watched
    }

    /// Says whether someone looks, and gives what it was before.
    pub(crate) fn set_watched(&self, watched: bool) -> bool {
        std::mem::replace(&mut self.0.lock().watched, watched)
    }

    /// Reads a picture Chromium sent, away from this thread. `tell` runs
    /// when there is one to take and the owner doesn't know yet.
    pub(crate) fn came(&self, about: &Value, tell: impl Fn() + Send + 'static) {
        let Some(data) = about["data"].as_str() else {
            return;
        };
        let mut shelf = self.0.lock();
        shelf.next = Some(data.to_owned());
        if std::mem::replace(&mut shelf.reading, true) {
            return;
        }
        drop(shelf);
        let shelf = self.0.clone();
        smol::spawn(smol::unblock(move || {
            loop {
                let next = {
                    let mut shelf = shelf.lock();
                    let next = shelf.next.take();
                    shelf.reading = next.is_some();
                    next
                };
                let Some(next) = next else {
                    return;
                };
                let Some(picture) = read(&next) else {
                    continue;
                };
                let mut shelf = shelf.lock();
                shelf.ready = Some(picture);
                if !std::mem::replace(&mut shelf.told, true) {
                    drop(shelf);
                    tell();
                }
            }
        }))
        .detach();
    }
}

fn read(data: &str) -> Option<Picture> {
    let jpeg = STANDARD.decode(data).ok()?;
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    let bgra = decoder.decode().ok()?;
    let (width, height) = decoder.dimensions()?;
    Some(Picture {
        width: u32::try_from(width).ok()?,
        height: u32::try_from(height).ok()?,
        bgra,
    })
}
