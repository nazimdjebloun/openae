//! The GitHub panel, and the pages of a pull request, an issue and a run.

use gpui_kit::{Pixels, px};

/// A field of the form that starts a workflow.
pub const INPUT: Pixels = px(26.);

/// A label shown as its color only.
pub const LABEL_DOT: Pixels = px(7.);

/// The mark, its icon and the words that ask to sign in.
pub const SIGN_IN_MARK: Pixels = px(44.);
pub const SIGN_IN_ICON: Pixels = px(22.);
pub const SIGN_IN_WIDTH: Pixels = px(280.);

/// The plus or minus before a line of a hunk.
pub const HUNK_SIGN: Pixels = px(8.);

/// The bar over a review thread.
pub const THREAD_HEAD: Pixels = px(34.);

/// How long a check took.
pub const CHECK_TIME: Pixels = px(56.);

/// The commits of a pull request, and the pane that shows the one picked.
pub const COMMITS_PANE: Pixels = px(320.);
pub const COMMITS_PANE_LEAST: Pixels = px(220.);
pub const COMMITS_PANE_MOST: Pixels = px(640.);
pub const COMMIT_LEAST: Pixels = px(260.);

/// A commit's dot, and where the line behind the dots runs and ends.
pub const COMMIT_DOT: Pixels = px(9.);
pub const COMMIT_LINE_LEFT: Pixels = px(7.);
pub const COMMIT_LINE_END: Pixels = px(44.);

/// What stands in for a tab's count while it is read.
pub const COUNT_WIDTH: Pixels = px(18.);
pub const COUNT_HEIGHT: Pixels = px(16.);
pub const COUNT_RADIUS: Pixels = px(5.);

/// The widest a repository's page grows.
pub const REPO_PAGE: Pixels = px(980.);

/// The bar of a repository's languages, and each one's dot.
pub const LANGUAGE: Pixels = px(8.);

/// A job's title row, a step or a log's title row, and how long they took.
pub const JOB_HEAD: Pixels = px(38.);
pub const STEP_ROW: Pixels = px(30.);
pub const JOB_TIME: Pixels = px(48.);

/// The line numbers of a log.
pub const LOG_NUMBER: Pixels = px(48.);

/// An artifact's size.
pub const ARTIFACT_SIZE: Pixels = px(64.);

/// A section of the details beside a page: its narrowest when they are in a
/// row, and its title.
pub const DETAIL: Pixels = px(150.);
pub const DETAIL_HEAD: Pixels = px(18.);

/// The narrowest a page's title gets, and a tab before its name is known.
pub const TAB_TITLE: Pixels = px(220.);
pub const TAB: Pixels = px(84.);

/// The bar of passed and failed checks.
pub const METER: Pixels = px(4.);

/// A step's mark on a running job.
pub const PIP_WIDTH: Pixels = px(3.);
pub const PIP_HEIGHT: Pixels = px(10.);

/// A row's icon, set down to sit beside the title.
pub const ROW_ICON: Pixels = px(15.);
pub const ROW_ICON_DROP: Pixels = px(1.5);

/// The mark and the words of an empty list.
pub const BLANK_MARK: Pixels = px(36.);
pub const BLANK_WIDTH: Pixels = px(320.);

/// What stands in for a page's state, and the line under its title.
pub const STATE_PILL: Pixels = px(58.);
pub const FACTS_LINE: Pixels = px(22.);

/// The line under the open tab.
pub const TAB_MARK: Pixels = px(2.);
