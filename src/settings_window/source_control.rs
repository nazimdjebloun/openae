//! The Source control page: background fetching, diff-tab defaults, inline
//! blame, and asking before discarding.

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{Div, Window};
use settings::AutoFetchPref;

use super::SettingsWindow;
use super::controls::{Choices, Setting, group, stacked_row};

const FETCHES: Choices<AutoFetchPref> = &[
    ("Off", AutoFetchPref::Off),
    ("Every 3 min", AutoFetchPref::Every3Min),
    ("Every 10 min", AutoFetchPref::Every10Min),
    ("Every 30 min", AutoFetchPref::Every30Min),
];

/// What `diff_side_by_side` stands for.
const VIEWS: Choices<bool> = &[("Inline", false), ("Side by side", true)];

impl SettingsWindow {
    pub(super) fn source_control_page(&self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let fetching = Setting {
            id: "auto-fetch",
            title: "Auto-fetch",
            about: "Fetch remotes on a timer so upstream counts stay current without pressing Fetch. Turning it off takes effect within half a minute.",
            get: |settings| settings.auto_fetch,
            set: |settings, every| settings.auto_fetch = every,
        };
        vec![
            group(
                "Fetching",
vec![stacked_row(
                    fetching.title,
                    fetching.about,
                    h_flex().child(self.choice(&fetching, FETCHES, cx)),
                    self.reset_setting(&fetching, cx),
                )],
            ),
            group(
                "Diff tabs",
                vec![
                    self.choice_row(Setting { id: "diff-side-by-side", title: "Default diff view", about: "New diff tabs start inline or side by side. A workspace that already saved its own choice keeps it.", get: |settings| settings.diff_side_by_side, set: |settings, choice| settings.diff_side_by_side = choice }, VIEWS, cx),
                    self.switch_row(Setting { id: "diff-wrap", title: "Wrap long lines", about: "New diff tabs wrap long lines instead of scrolling sideways.", get: |settings| settings.diff_wrap, set: |settings, on| settings.diff_wrap = on }, cx),
                    self.switch_row(Setting { id: "inline-blame-default", title: "Inline blame", about: "New file tabs show the commit that last changed the caret line. A workspace that already saved its own choice keeps it.", get: |settings| settings.inline_blame_default, set: |settings, on| settings.inline_blame_default = on }, cx),
                ],
            ),
            group(
                "Safety",
                vec![self.switch_row(Setting { id: "confirm-discard", title: "Ask before discarding", about: "Discarding changes, untracked files, or picked diff lines asks first. Off discards at once.", get: |settings| settings.confirm_discard, set: |settings, on| settings.confirm_discard = on }, cx)],
            ),
        ]
    }
}
