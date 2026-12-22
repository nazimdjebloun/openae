use git::git_status::FileStatus;
use gpui_kit::prelude::*;
use gpui_kit::{Div, FontWeight, Rgba, div};

use crate::ui::{color, size, text};

/// The color a tree row's label takes for a git status.
pub fn git_color(status: FileStatus) -> Rgba {
    match status {
        FileStatus::Modified => color::git_modified(),
        FileStatus::Added => color::git_added(),
        FileStatus::Deleted => color::git_deleted(),
        FileStatus::Renamed => color::git_renamed(),
        FileStatus::Untracked => color::git_untracked(),
        FileStatus::Conflicted => color::git_conflicted(),
    }
}

/// What a tree row shows after its name: a letter for a file, a dot for a
/// folder with changes inside.
pub fn git_mark(status: FileStatus, is_dir: bool) -> Div {
    let fill = git_color(status);
    let mark = div()
        .w(size::git_letter())
        .flex_shrink_0()
        .flex()
        .justify_center();
    if is_dir {
        mark.child(div().size(size::git_dot()).rounded_full().bg(fill))
    } else {
        mark.text_size(text::xs())
            .font_weight(FontWeight::MEDIUM)
            .text_color(fill)
            .child(status.letter().to_string())
    }
}
