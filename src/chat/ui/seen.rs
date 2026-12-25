//! The pictures a tool call saw, worked out from what its row says.
//!
//! Claude sends the picture itself, which [`agent::images`] kept as a copy.
//! Codex and OpenCode may only name the file they looked at. Either way the
//! row ends up with files to show, in the order the agent got them.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::chat::ui::activity::{ActivityTool, ToolCategory};
use crate::ui::pictures::{Picture, is_picture};

/// Words of a tool's text looked at for paths.
const MAX_WORDS: usize = 400;
/// Pictures taken from one text.
const MAX_NAMED: usize = 60;

/// What OpenCode puts before the path of a picture it read.
const OPENCODE_READ: &str = "Image read successfully:";

/// The pictures of one tool call.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub pictures: Vec<Picture>,
    /// The tool's text is nothing but the picture's path, so there is no
    /// output worth showing under it.
    pub bare: bool,
}

/// What a tool call says that may be about pictures, to take along to another
/// thread.
#[derive(Clone, Debug)]
pub struct Said {
    pub category: ToolCategory,
    pub about: Option<String>,
    pub summary: String,
    /// openAE's copies of the pictures it came with.
    pub copies: Vec<PathBuf>,
}

impl Said {
    pub fn of(tool: &ActivityTool) -> Self {
        Self {
            category: tool.category,
            about: tool.about.clone(),
            summary: tool.summary.clone(),
            copies: tool.images.clone(),
        }
    }
}

/// Finds the pictures of a tool call. Asks the disk, so call it off the UI
/// thread.
pub fn seen(root: &Path, said: &Said) -> Seen {
    let Said {
        category,
        about,
        summary,
        copies,
    } = said;
    // What a file says names pictures nobody looked at.
    let is_file = matches!(category, ToolCategory::Read | ToolCategory::Edit);
    let about = about.as_deref().filter(|_| is_file);

    // A listing or a command's output names files the agent did not look at.
    let looked = !matches!(
        category,
        ToolCategory::Run | ToolCategory::Search | ToolCategory::Inspect | ToolCategory::Terminal
    );
    let (names, whole) = match about {
        Some(about) => {
            let (names, _) = named(root, about);
            let text = summary.trim();
            (names, text.is_empty() || text.starts_with(OPENCODE_READ))
        }
        None if looked => named(root, summary),
        None => (Vec::new(), false),
    };
    let pictures: Vec<Picture> = if copies.is_empty() {
        names
            .into_iter()
            .filter(|path| path.is_file())
            .map(Picture::new)
            .collect()
    } else if names.len() == copies.len() {
        names
            .into_iter()
            .zip(copies)
            .map(|(original, copy)| Picture::copy_of(original, copy.clone()))
            .collect()
    } else {
        copies.iter().cloned().map(Picture::unnamed).collect()
    };
    Seen {
        bare: whole && !pictures.is_empty(),
        pictures,
    }
}

/// The picture paths in a text, and whether the text is one path and nothing
/// else. That one may be gone from the disk; the others are checked later.
fn named(root: &Path, text: &str) -> (Vec<PathBuf>, bool) {
    let text = text.trim();
    let line = match text.strip_prefix(OPENCODE_READ) {
        Some(rest) => rest.rsplit_once(" [").map_or(rest, |(path, _)| path).trim(),
        None => text,
    };
    let path = Path::new(line);
    if !line.contains('\n') && is_picture(path) {
        let full = root.join(path);
        // "Saved to out.png" ends like a path too.
        if path.is_absolute() || !line.contains(char::is_whitespace) || full.is_file() {
            return (vec![full], true);
        }
    }
    let mut found = Vec::new();
    let mut add = |word: &str| {
        let path = Path::new(word);
        if found.len() < MAX_NAMED && is_picture(path) && !word.contains("://") {
            let full = root.join(path);
            if !found.contains(&full) && full.is_file() {
                found.push(full);
            }
        }
    };
    match serde_json::from_str::<Value>(text) {
        Ok(value @ (Value::Object(_) | Value::Array(_))) => strings(&value, &mut add),
        _ => {
            for word in text.split_whitespace().take(MAX_WORDS) {
                add(word.trim_matches(|ch: char| {
                    matches!(
                        ch,
                        '`' | '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ','
                    ) || matches!(ch, ';' | ':' | '.' | '!' | '?')
                }));
            }
        }
    }
    (found, false)
}

/// Every string in a JSON value.
fn strings(value: &Value, add: &mut impl FnMut(&str)) {
    match value {
        Value::String(text) => add(text),
        Value::Array(items) => items.iter().for_each(|item| strings(item, add)),
        Value::Object(fields) => fields.values().for_each(|field| strings(field, add)),
        _ => {}
    }
}
