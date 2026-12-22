//! The pictures of a page. Only the newest counts: one that is not looked at
//! in time is thrown away.

use std::io::Cursor;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use parking_lot::Mutex;
use png::{ColorType, Transformations};
use serde_json::Value;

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
    let file = STANDARD.decode(data).ok()?;
    let mut decoder = png::Decoder::new(Cursor::new(file));
    decoder.set_transformations(Transformations::normalize_to_color8() | Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut bgra = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut bgra).ok()?;
    if info.color_type != ColorType::Rgba {
        return None;
    }
    let (pixels, _) = bgra.as_chunks_mut::<4>();
    for pixel in pixels {
        pixel.swap(0, 2);
    }
    Some(Picture {
        width: info.width,
        height: info.height,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_keeps_its_colors() {
        // With and without transparency: Chromium sends either.
        for (color, pixels) in [
            (ColorType::Rgb, vec![1, 2, 3, 200, 100, 50]),
            (ColorType::Rgba, vec![1, 2, 3, 255, 200, 100, 50, 255]),
        ] {
            let mut file = Vec::new();
            let mut encoder = png::Encoder::new(&mut file, 2, 1);
            encoder.set_color(color);
            let mut writer = encoder.write_header().expect("a header");
            writer.write_image_data(&pixels).expect("the pixels");
            writer.finish().expect("an end");
            let picture = read(&STANDARD.encode(&file)).expect("a picture");
            assert_eq!((picture.width, picture.height), (2, 1));
            assert_eq!(picture.bgra, [3, 2, 1, 255, 50, 100, 200, 255]);
        }
    }
}
