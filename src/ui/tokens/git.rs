//! Source Control, the history and the pages of a merge or rebase.

use gpui_kit::{Pixels, px};

/// The narrowest a commit's subject gets beside its labels.
pub const COMMIT_SUBJECT: Pixels = px(120.);

/// The commits, and the pane that shows the one picked.
pub const LOG_LEAST: Pixels = px(260.);
pub const COMMIT_PANE: Pixels = px(460.);
pub const COMMIT_PANE_LEAST: Pixels = px(300.);
pub const COMMIT_PANE_MOST: Pixels = px(1600.);

/// What the bar over the commits has over a toolbar's height.
pub const LOG_HEAD_ROOM: Pixels = px(8.);

/// A line of a file with conflicts, empty ones too.
pub const MERGE_LINE: Pixels = px(16.);

/// What to do with a commit in a rebase, and the buttons that move it.
pub const REBASE_ACTION: Pixels = px(96.);
pub const REBASE_MOVERS: Pixels = px(64.);

/// The icon where nothing changed.
pub const EMPTY_ICON: Pixels = px(22.);

/// What each button on a changed file takes.
pub const ROW_ACTION: Pixels = px(21.);

/// The tallest the reflog grows before it scrolls.
pub const REFLOG_HEIGHT: Pixels = px(440.);

/// The buttons that fetch, pull and push, and the line between them.
pub const SYNC_BUTTON: Pixels = px(22.);
pub const SYNC_DIVIDER: Pixels = px(12.);
