//! The Source control page: background fetching, diff-tab defaults, inline
//! blame, and asking before discarding.

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{Div, Window};
use settings::{AutoFetchPref, Settings};

use super::SettingsWindow;
use super::controls::{group, row, stacked_row};

const FETCHES: &[&str] = &["Off", "Every 3 min", "Every 10 min", "Every 30 min"];

const VIEWS: &[&str] = &["Inline", "Side by side"];

fn fetch_ix(pref: AutoFetchPref) -> usize {
    match pref {
        AutoFetchPref::Off => 0,
        AutoFetchPref::Every3Min => 1,
        AutoFetchPref::Every10Min => 2,
        AutoFetchPref::Every30Min => 3,
    }
}

fn fetch_from_ix(ix: usize) -> AutoFetchPref {
    match ix {
        0 => AutoFetchPref::Off,
        2 => AutoFetchPref::Every10Min,
        3 => AutoFetchPref::Every30Min,
        _ => AutoFetchPref::Every3Min,
    }
}

impl SettingsWindow {
    pub(super) fn source_control_page(&self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let current = self.current(cx);
        let defaults = Settings::default();
        vec![
            group(
                "Fetching",
                vec![stacked_row(
                    "Auto-fetch",
                    "Fetch remotes on a timer so upstream counts stay current without pressing Fetch. Turning it off takes effect within half a minute.",
                    h_flex().child(self.segmented(
                        "auto-fetch",
                        FETCHES,
                        fetch_ix(current.auto_fetch),
                        |settings: &mut Settings, ix| {
                            settings.auto_fetch = fetch_from_ix(ix);
                        },
                        cx,
                    )),
                    self.store_reset(
                        "reset-auto-fetch",
                        current.auto_fetch != defaults.auto_fetch,
                        |settings: &mut Settings| {
                            settings.auto_fetch = Settings::default().auto_fetch;
                        },
                        cx,
                    ),
                )],
            ),
            group(
                "Diff tabs",
                vec![
                    row(
                        "Default diff view",
                        "New diff tabs start inline or side by side. A workspace that already saved its own choice keeps it.",
                        self.with_reset(
                            "reset-diff-side-by-side",
                            current.diff_side_by_side != defaults.diff_side_by_side,
                            self.segmented(
                                "diff-side-by-side",
                                VIEWS,
                                usize::from(current.diff_side_by_side),
                                |settings: &mut Settings, ix| {
                                    settings.diff_side_by_side = ix == 1;
                                },
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.diff_side_by_side = Settings::default().diff_side_by_side;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Wrap long lines",
                        "New diff tabs wrap long lines instead of scrolling sideways.",
                        self.with_reset(
                            "reset-diff-wrap",
                            current.diff_wrap != defaults.diff_wrap,
                            self.switch(
                                "diff-wrap",
                                current.diff_wrap,
                                |settings: &mut Settings, on| settings.diff_wrap = on,
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.diff_wrap = Settings::default().diff_wrap;
                            },
                            cx,
                        ),
                    ),
                    row(
                        "Inline blame",
                        "New file tabs show the commit that last changed the caret line. A workspace that already saved its own choice keeps it.",
                        self.with_reset(
                            "reset-inline-blame-default",
                            current.inline_blame_default != defaults.inline_blame_default,
                            self.switch(
                                "inline-blame-default",
                                current.inline_blame_default,
                                |settings: &mut Settings, on| {
                                    settings.inline_blame_default = on;
                                },
                                cx,
                            ),
                            |settings: &mut Settings| {
                                settings.inline_blame_default =
                                    Settings::default().inline_blame_default;
                            },
                            cx,
                        ),
                    ),
                ],
            ),
            group(
                "Safety",
                vec![row(
                    "Ask before discarding",
                    "Discarding changes, untracked files, or picked diff lines asks first. Off discards at once.",
                    self.with_reset(
                        "reset-confirm-discard",
                        current.confirm_discard != defaults.confirm_discard,
                        self.switch(
                            "confirm-discard",
                            current.confirm_discard,
                            |settings: &mut Settings, on| settings.confirm_discard = on,
                            cx,
                        ),
                        |settings: &mut Settings| {
                            settings.confirm_discard = Settings::default().confirm_discard;
                        },
                        cx,
                    ),
                )],
            ),
        ]
    }
}
