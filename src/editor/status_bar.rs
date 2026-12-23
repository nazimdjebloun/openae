//! The strip along the bottom of the editor area: facts about the active
//! tab's file, as in most editors. Where the caret is (and what is selected),
//! how the file indents, its encoding, its line endings and its language.
//!
//! A tab reports a [`TabStatus`]; the workspace draws it with [`status_bar`].
//! Nothing here can be clicked yet: the viewer can't change any of it.

use files_core::file_content::{Indent, LineEnding, TextEncoding};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, Pixels, Stateful, Window, div, px};

use crate::ui::{color, size, space, text};

/// The bar's height.
pub const HEIGHT: Pixels = px(24.);

/// Fixed width reserved for the file name before it truncates.
const FILE_NAME_MAX_W: Pixels = px(180.);

/// Where the caret is and what is selected, in a file tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caret {
    /// 1-based.
    pub line: u32,
    /// 1-based, in characters.
    pub column: u32,
    /// Characters in the selection, 0 when nothing is selected.
    pub selected: usize,
    /// How many selections there are (more than one with several carets).
    pub selections: usize,
}

/// What the active tab tells the status bar; a tab leaves out what it
/// doesn't know (a diff knows only its language).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TabStatus {
    pub file_name: Option<String>,
    pub caret: Option<Caret>,
    pub indent: Option<Indent>,
    pub encoding: Option<TextEncoding>,
    pub line_ending: Option<LineEnding>,
    pub language: Option<&'static str>,
}

impl TabStatus {
    /// The bar's items, left to right: each one's text and its tooltip.
    pub fn items(&self) -> Vec<(String, &'static str)> {
        let mut items = Vec::new();
        if let Some(file_name) = &self.file_name {
            items.push((file_name.clone(), "File name"));
        }
        if let Some(caret) = self.caret {
            let mut at = format!("Ln {}, Col {}", caret.line, caret.column);
            if caret.selections > 1 {
                at.push_str(&format!(" ({} selections)", caret.selections));
            } else if caret.selected > 0 {
                at.push_str(&format!(" ({} selected)", caret.selected));
            }
            items.push((at, "Line and column"));
        }
        if let Some(indent) = self.indent {
            let indent = match indent {
                Indent::Tabs => "Tabs".to_owned(),
                Indent::Spaces(n) => format!("Spaces: {n}"),
            };
            items.push((indent, "Indentation"));
        }
        if let Some(encoding) = self.encoding {
            let encoding = match encoding {
                TextEncoding::Utf8 => "UTF-8",
                TextEncoding::Utf8Bom => "UTF-8 with BOM",
                TextEncoding::Utf16Le => "UTF-16 LE",
                TextEncoding::Utf16Be => "UTF-16 BE",
            };
            items.push((encoding.to_owned(), "Encoding"));
        }
        if let Some(line_ending) = self.line_ending {
            let line_ending = match line_ending {
                LineEnding::Lf => "LF",
                LineEnding::CrLf => "CRLF",
            };
            items.push((line_ending.to_owned(), "Line endings"));
        }
        if let Some(language) = self.language {
            items.push((language.to_owned(), "Language"));
        }
        items
    }
}

/// The bar for `status`, along the bottom of the editor area under a thin
/// line. Tabs with nothing to say (History, sessions) have no bar.
pub fn status_bar(window: &mut Window, _cx: &mut App, status: TabStatus) -> Stateful<Div> {
    let items = status.items();
    let (file_name, mut rest): (Vec<_>, Vec<_>) =
        items.into_iter().partition(|(_, tip)| *tip == "File name");
    let has_file = !file_name.is_empty();
    // At narrow widths the right-hand facts would clip silently; drop the
    // least important ones (encoding, line endings) first.
    if window.viewport_size().width < size::status_bar_full() {
        rest.retain(|(_, tip)| *tip != "Encoding" && *tip != "Line endings");
    }

    h_flex()
        .id("status-bar")
        .h(HEIGHT)
        .flex_shrink_0()
        .w_full()
        .border_t_1()
        .border_color(color::border_subtle())
        .px(space::s3())
        .gap(space::s3())
        .items_center()
        .text_size(text::xs())
        .text_color(color::text_tertiary())
        .child({
            // File name on the left: fixed width, ellipsis when too long.
            if let Some((label, _)) = file_name.into_iter().next() {
                file_name_label(label)
            } else {
                div().w_0().into_any_element()
            }
        })
        // Files open in a read-only viewer; say so where users look for
        // editor controls, instead of letting the facts read as clickable.
        // A lock and a word, set like the facts across from them.
        .when(has_file, |bar| {
            bar.child(
                h_flex()
                    .id("status-readonly")
                    .flex_shrink_0()
                    .gap(space::s1())
                    .items_center()
                    .whitespace_nowrap()
                    .child(
                        Icon::empty()
                            .path("icons/lock.svg")
                            .size(size::chat_icon_xs())
                            .text_color(color::text_tertiary()),
                    )
                    .child("Read-only")
                    .tooltip(move |window, cx| {
                        Tooltip::new("Files open read-only; openAE doesn't edit files yet")
                            .build(window, cx)
                    }),
            )
        })
        .child(
            h_flex()
                .flex_1()
                .items_center()
                .justify_end()
                .gap(space::s4())
                .children(rest.into_iter().enumerate().map(|(ix, (label, tip))| {
                    div()
                        .id(("status-item", ix))
                        .whitespace_nowrap()
                        .child(label)
                        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                })),
        )
}

/// A fixed-width file name label that truncates with an ellipsis when too
/// long; the full name is in its tooltip.
fn file_name_label(label: String) -> AnyElement {
    let full = label.clone();
    div()
        .id("status-file-name")
        .flex_shrink_0()
        .min_w_0()
        .max_w(FILE_NAME_MAX_W)
        .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
        .child(
            div()
                .id("file-name-text")
                .flex_shrink_0()
                .min_w_0()
                .text_color(color::text_secondary())
                .text_ellipsis()
                .child(label),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Caret, Indent, LineEnding, TabStatus, TextEncoding};

    #[test]
    fn a_file_tab_shows_everything() {
        let status = TabStatus {
            file_name: Some("main.rs".to_owned()),
            caret: Some(Caret {
                line: 12,
                column: 5,
                selected: 0,
                selections: 1,
            }),
            indent: Some(Indent::Spaces(4)),
            encoding: Some(TextEncoding::Utf8),
            line_ending: Some(LineEnding::CrLf),
            language: Some("Rust"),
        };
        let labels: Vec<_> = status.items().into_iter().map(|(label, _)| label).collect();
        assert_eq!(
            labels,
            [
                "main.rs",
                "Ln 12, Col 5",
                "Spaces: 4",
                "UTF-8",
                "CRLF",
                "Rust"
            ]
        );
    }

    #[test]
    fn a_selection_is_counted() {
        let caret = |selected, selections| TabStatus {
            caret: Some(Caret {
                line: 1,
                column: 1,
                selected,
                selections,
            }),
            ..TabStatus::default()
        };
        assert_eq!(caret(24, 1).items()[0].0, "Ln 1, Col 1 (24 selected)");
        assert_eq!(caret(30, 3).items()[0].0, "Ln 1, Col 1 (3 selections)");
    }

    #[test]
    fn a_diff_shows_only_its_language() {
        let status = TabStatus {
            language: Some("Markdown"),
            ..TabStatus::default()
        };
        assert_eq!(status.items(), [("Markdown".to_owned(), "Language")]);
    }
}
