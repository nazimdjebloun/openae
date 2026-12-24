//! What a file tab shows besides the file's text: a picture, or a Markdown file
//! as it reads.

mod markdown;

use std::path::Path;

use gpui_kit::Entity;

pub(crate) use markdown::{MarkdownAsks, MarkdownView};

use crate::ui::pictures::{self, PictureStage};

/// The kinds of files that have a preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Has no text to show instead.
    Picture,
    /// A picture written as text: an SVG.
    Drawing,
    Markdown,
}

impl Kind {
    pub(crate) fn of(path: &Path) -> Option<Self> {
        let ending = path.extension()?.to_str()?.to_ascii_lowercase();
        match ending.as_str() {
            "svg" => Some(Self::Drawing),
            "md" | "markdown" | "mdown" | "mkd" => Some(Self::Markdown),
            _ => pictures::is_picture(path).then_some(Self::Picture),
        }
    }

    /// Whether there is text to turn to.
    pub(crate) fn has_text(self) -> bool {
        self != Self::Picture
    }
}

/// The preview of an open file.
pub(crate) enum Preview {
    Picture(Entity<PictureStage>),
    Markdown(Entity<MarkdownView>),
}
