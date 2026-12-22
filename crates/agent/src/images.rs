//! The pictures in a tool's result.
//!
//! A provider sends what the agent saw as base64 inside the result. That is
//! kept as a file in openAE's cache folder, so the conversation can still show
//! it when the original was a temporary file or was written over since. The
//! tool's summary names it with a mark of its own at the end:
//!
//! ```text
//! C:\shots\before.png
//! [image: C:\Users\…\openAE\images\0f3a….png]
//! ```
//!
//! [`split_marks`] takes the two apart again.

use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::SystemTime;

use base64::Engine as _;
use serde_json::Value;

/// Pictures kept from one result.
const MAX_IMAGES: usize = 60;
/// The longest base64 text kept: about 30 MB of picture.
const MAX_ENCODED: usize = 40 * 1024 * 1024;
/// The cache folder is brought back under this, oldest pictures first.
const MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;

const MARK_START: &str = "[image: ";
const MARK_END: &str = "]";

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

/// Writes a picture to the cache folder, named after its content so the same
/// one is stored once however often its conversation is read.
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
    let folder = dirs::cache_dir()?.join("openAE").join("images");
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    let name = format!("{:016x}{:x}", hasher.finish(), data.len());
    let path = folder.join(format!("{name}.{ending}"));
    if path.is_file() {
        return Some(path);
    }
    static PRUNED: Once = Once::new();
    PRUNED.call_once(|| {
        let folder = folder.clone();
        std::thread::spawn(move || prune(&folder));
    });
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    // Under another name until it is whole: something may be looking for it.
    let part = folder.join(format!("{name}.part"));
    let written = fs::create_dir_all(&folder)
        .and_then(|()| fs::write(&part, bytes))
        .and_then(|()| fs::rename(&part, &path));
    match written {
        Ok(()) => Some(path),
        Err(err) => {
            host::log::warn("agent", format_args!("Could not keep a picture: {err}"));
            None
        }
    }
}

/// Deletes the oldest pictures until the folder is small enough.
fn prune(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            let written = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            meta.is_file().then(|| (written, meta.len(), entry.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, bytes, _)| bytes).sum();
    files.sort();
    for (_, bytes, path) in files {
        if total <= MAX_CACHE_BYTES {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total -= bytes;
        }
    }
}

/// `words` followed by a mark for each picture.
pub(crate) fn with_marks(words: &str, images: &[PathBuf]) -> String {
    let mut out = words.to_owned();
    for image in images {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(MARK_START);
        out.push_str(&image.to_string_lossy());
        out.push_str(MARK_END);
    }
    out
}

/// A summary's own words, and the pictures marked after them.
pub fn split_marks(summary: &str) -> (&str, Vec<PathBuf>) {
    let mut words = summary;
    let mut images = Vec::new();
    loop {
        let (before, last) = match words.rfind('\n') {
            Some(at) => (&words[..at], &words[at + 1..]),
            None => ("", words),
        };
        let Some(path) = last
            .strip_prefix(MARK_START)
            .and_then(|rest| rest.strip_suffix(MARK_END))
        else {
            break;
        };
        images.push(PathBuf::from(path));
        words = before;
    }
    images.reverse();
    (words, images)
}

/// What a tool's row says once it is done: its result, or what it was asked
/// for when the result has no words of its own. A picture has none, and the
/// path it was read from is worth keeping.
pub fn merge_result(asked: &str, result: String) -> String {
    if result.is_empty() {
        return asked.to_owned();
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
