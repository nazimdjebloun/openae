//! The files and open tabs sent along with a message. They travel to the
//! agent as lists under the message's words; the conversation shows them as
//! what they are.

use std::path::PathBuf;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, SharedString, Window};

use crate::chat::ui::composer::{Attachment, AttachmentKind, attachment_card};
use crate::ui::pictures::{Picture, is_picture, previews};
use crate::ui::space;

/// The line over the list of files.
const HEADER: &str = "Attached files:\n";
/// The line over the list of tabs.
const TABS: &str = "Open tabs you can use now, with openAE's terminal_ and browser_ tools:\n";

/// The text of a message whose own words are `words`, with the lines of the
/// files and tabs sent along.
pub fn with_lists(words: &str, files: &[&str], tabs: &[&str]) -> String {
    let list = |header: &str, lines: &[&str]| {
        (!lines.is_empty()).then(|| format!("{header}{}", lines.join("\n")))
    };
    let words = (!words.is_empty()).then(|| words.to_owned());
    [words, list(HEADER, files), list(TABS, tabs)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The line that names an open tab: what the agent's tools know it by, and
/// what it is.
pub fn tab_line(handle: &str, kind: AttachmentKind, name: &str) -> String {
    let name: String = name.chars().filter(|letter| !letter.is_control()).collect();
    format!("- {handle} ({}, {name})", kind.label())
}

/// The list under `header` at the end of `text`, and what is before it.
fn split_list<'a>(text: &'a str, header: &str) -> Option<(&'a str, &'a str)> {
    if let Some(list) = text.strip_prefix(header) {
        return Some(("", list));
    }
    let at = text.rfind(&format!("\n\n{header}"))?;
    Some((&text[..at], &text[at + 2 + header.len()..]))
}

/// A message's own words, and the files and tabs listed under them. A list
/// that reads any other way than openAE writes it stays part of the words.
pub fn split_files(text: &str) -> (&str, Vec<Attachment>) {
    let tabs = split_list(text, TABS).and_then(|(rest, list)| {
        let tabs = list
            .trim_end()
            .lines()
            .map(tab)
            .collect::<Option<Vec<_>>>()?;
        (!tabs.is_empty()).then_some((rest, tabs))
    });
    let (text, tabs) = tabs.unwrap_or((text, Vec::new()));
    let (words, mut all) = listed_files(text);
    all.extend(tabs);
    (words, all)
}

/// One line of the list of tabs, as [`tab_line`] writes it.
fn tab(line: &str) -> Option<Attachment> {
    let (handle, about) = line
        .strip_prefix("- ")?
        .strip_suffix(')')?
        .split_once(" (")?;
    let (kind, name) = about.split_once(", ")?;
    let kind = [AttachmentKind::Terminal, AttachmentKind::Page]
        .into_iter()
        .find(|tab| tab.label() == kind)?;
    Some(Attachment {
        path: PathBuf::from(handle),
        name: name.to_owned().into(),
        detail: kind.label().into(),
        kind,
    })
}

fn listed_files(text: &str) -> (&str, Vec<Attachment>) {
    let Some((words, list)) = split_list(text, HEADER) else {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_and_tabs_are_split_from_the_words_again() {
        let file = if cfg!(windows) {
            r"C:\a b.rs"
        } else {
            "/a b.rs"
        };
        let file = format!("- {file} (Code, 4kb)");
        let tab = tab_line("t3", AttachmentKind::Terminal, "npm run dev (web)");
        let page = tab_line("p4", AttachmentKind::Page, "localhost:3000");
        let text = with_lists("Look at\n\nthis", &[&file], &[&tab, &page]);
        let (words, sent) = split_files(&text);
        assert_eq!(words, "Look at\n\nthis");
        let names: Vec<_> = sent.iter().map(|sent| sent.name.as_ref()).collect();
        assert_eq!(names, ["a b.rs", "npm run dev (web)", "localhost:3000"]);
        assert_eq!(sent[2].kind, AttachmentKind::Page);

        let alone = with_lists("", &[], &[&tab]);
        assert_eq!(split_files(&alone).0, "");
        assert_eq!(split_files(&alone).1.len(), 1);
        // Words that only look like one stay words.
        let other = format!("Hello\n\n{TABS}- whatever");
        assert_eq!(split_files(&other).0, other);
    }
}
