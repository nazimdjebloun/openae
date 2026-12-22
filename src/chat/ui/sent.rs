//! The files sent along with a message. They travel to the agent as a list
//! under the message's words; the conversation shows them as what they are.

use std::path::PathBuf;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, SharedString, Window};

use crate::chat::ui::composer::{Attachment, AttachmentKind, attachment_card};
use crate::ui::pictures::{Picture, is_picture, previews};
use crate::ui::space;

/// The line over the list.
const HEADER: &str = "Attached files:\n";

/// A message's own words, and the files listed under them. A list that reads
/// any other way than openAE writes it stays part of the words.
pub fn split_files(text: &str) -> (&str, Vec<Attachment>) {
    let (words, list) = if let Some(list) = text.strip_prefix(HEADER) {
        ("", list)
    } else if let Some(at) = text.rfind(&format!("\n\n{HEADER}")) {
        (&text[..at], &text[at + 2 + HEADER.len()..])
    } else {
        return (text, Vec::new());
    };
    let mut files = Vec::new();
    for line in list.trim_end().lines() {
        // What is inside a folder; its own line has the count.
        if line.starts_with("  - ") && !files.is_empty() {
            continue;
        }
        let Some(file) = line.strip_prefix("- ").and_then(file) else {
            return (text, Vec::new());
        };
        files.push(file);
    }
    if files.is_empty() {
        return (text, Vec::new());
    }
    (words, files)
}

/// One line of the list: `PATH (Image, 44kb)`, `PATH (folder, 12 files
/// total)` or the path alone.
fn file(line: &str) -> Option<Attachment> {
    let about = line
        .strip_suffix(')')
        .and_then(|line| line.rsplit_once(" ("))
        .and_then(|(path, about)| Some((path, about.split_once(", ")?)));
    let (path, kind, detail) = match about {
        Some((path, ("folder", inside))) => (
            path,
            Some(AttachmentKind::Folder),
            inside.trim_end_matches(" total"),
        ),
        Some((path, (_, size))) => (path, None, size),
        None => (line, None, ""),
    };
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().into_owned();
    Some(Attachment {
        kind: kind.unwrap_or_else(|| AttachmentKind::from_name(&path)),
        name: name.into(),
        detail: detail.to_owned().into(),
        path,
    })
}

/// The pictures among a message's files, in order.
pub fn pictures(files: &[Attachment]) -> Vec<Picture> {
    files
        .iter()
        .filter(|file| file.kind == AttachmentKind::Image && is_picture(&file.path))
        .map(|file| Picture::new(file.path.clone()))
        .collect()
}

/// The files over a message's bubble: pictures as previews, the rest as
/// chips. `on_open` gets the clicked picture's index among the pictures.
pub fn sent_files(
    id: SharedString,
    files: &[Attachment],
    on_open: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let pictures = pictures(files);
    let others: Vec<_> = files
        .iter()
        .filter(|file| file.kind != AttachmentKind::Image || !is_picture(&file.path))
        .map(|file| attachment_card(file, None, None))
        .collect();
    v_flex()
        .w_full()
        .min_w_0()
        .gap(space::s2())
        .when(!pictures.is_empty(), |list| {
            list.child(previews(id, pictures, on_open).at_end())
        })
        .when(!others.is_empty(), |list| {
            list.child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .justify_end()
                    .gap(space::s2())
                    .children(others),
            )
        })
        .into_any_element()
}
