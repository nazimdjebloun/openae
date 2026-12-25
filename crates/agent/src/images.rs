//! The pictures in a tool's result.
//!
//! A provider sends what the agent saw as base64 inside the result. That is
//! kept as a file of openAE's, so the conversation can still show it when the
//! original was a temporary file or was written over since. The tool's summary
//! names it with a mark at its end; see [`host::pictures`].

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::PathBuf;

use base64::Engine as _;
use host::log::LogErr as _;
pub use host::pictures::split_marks;
pub(crate) use host::pictures::with_marks;
use serde_json::Value;

/// Pictures kept from one result.
const MAX_IMAGES: usize = 60;
/// The longest base64 text kept: about 30 MB of picture.
const MAX_ENCODED: usize = 40 * 1024 * 1024;

/// The longest path a summary carries whole. Other text is cut much sooner,
/// but a cut path names no file.
pub(crate) const PATH_LEN: usize = 1024;

/// Saves the pictures among a result's content items and returns their files,
/// in order. Knows the shapes the providers use: a base64 `source`, MCP's
/// `data` with a `mimeType`, and `data:` URLs.
pub(crate) fn saved_from(content: &Value) -> Vec<PathBuf> {
    content.as_array().map_or_else(Vec::new, |items| {
        items
            .iter()
            .filter_map(encoded)
            .take(MAX_IMAGES)
            .filter_map(|(mime, data)| save(mime, data))
            .collect()
    })
}

/// One item's picture, as its mime type and base64 text.
fn encoded(item: &Value) -> Option<(&str, &str)> {
    let source = item.get("source").filter(|source| source.is_object());
    for holder in source.into_iter().chain([item]) {
        let data = str_of(holder, &["data"]);
        let mime = str_of(holder, &["media_type", "mimeType", "mime"]);
        if let (Some(data), Some(mime)) = (data, mime)
            && mime.starts_with("image/")
            && !data.starts_with("data:")
        {
            return Some((mime, data));
        }
        let url = str_of(holder, &["uri", "url", "imageUrl", "image_url", "data"]).or_else(|| {
            holder
                .get("image_url")
                .and_then(|image| str_of(image, &["url"]))
        });
        if let Some(picture) = url.and_then(data_url) {
            return Some(picture);
        }
    }
    None
}

fn str_of<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str))
}

/// The mime type and base64 text of a `data:image/…;base64,…` URL.
fn data_url(url: &str) -> Option<(&str, &str)> {
    let (head, data) = url.strip_prefix("data:")?.split_once(',')?;
    let mime = head.strip_suffix(";base64")?;
    mime.starts_with("image/").then_some((mime, data))
}

/// Keeps a picture, named after its content so the same one is stored once
/// however often its conversation is read.
fn save(mime: &str, data: &str) -> Option<PathBuf> {
    if data.is_empty() || data.len() > MAX_ENCODED {
        return None;
    }
    let ending = match mime.split(';').next().unwrap_or_default() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/svg+xml" => "svg",
        _ => return None,
    };
    host::pictures::keep(&name(data, ending), || {
        base64::engine::general_purpose::STANDARD.decode(data).ok()
    })
    .log_err("agent", "keep a picture")?
}

/// Keeps the picture `bytes`, a file that ends with `ending`. An agent that
/// reads that file sends the same bytes back, and they are not kept twice.
///
/// # Errors
///
/// When the file can't be written.
pub fn keep_bytes(bytes: Vec<u8>, ending: &str) -> io::Result<Option<PathBuf>> {
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    host::pictures::keep(&name(&encoded, ending), || Some(bytes))
}

/// What the file of the picture with this base64 text is called.
fn name(data: &str, ending: &str) -> String {
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    format!("{:016x}{:x}.{ending}", hasher.finish(), data.len())
}

/// What is kept of a step once it has a result: what it was asked for, and
/// under that the result. A result without words of its own leaves only what
/// was asked for, such as the path a picture was read from.
pub fn merge_result(asked: &str, result: String) -> String {
    if result.is_empty() {
        return crate::asked::nothing_came(asked);
    }
    let (words, images) = split_marks(&result);
    if words.trim().is_empty() && !images.is_empty() {
        return with_marks(split_marks(asked).0, &images);
    }
    crate::asked::keep_asked(asked, result)
}

/// The summary without its marks, for places that only list tools by name.
pub(crate) fn words_only(summary: String) -> String {
    let words = split_marks(&summary).0;
    if words.len() == summary.len() {
        summary
    } else {
        words.to_owned()
    }
}
