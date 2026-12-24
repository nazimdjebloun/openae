//! What a tab is: the kinds of panel the dock holds, how each one looks in a
//! tab strip, and the event a panel sends when the user turns to it.
//!
//! Each panel says how its tab looks by implementing [`TabPanel`] in its own
//! file; this module only dispatches to it, through the one table of kinds
//! in [`as_tab`].

use std::sync::Arc;

use files_core::documents::DocumentId;
use gpui_kit::component::Icon;
use gpui_kit::component::dock::{BasePanel, BasePanelView, DockArea};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Window, div};

use crate::browser::BrowserPanel;
use crate::chat::panel::ChatPanel;
use crate::editor::file_panel::FilePanel;
use crate::gallery::Gallery;
use crate::git::diff_panel::{DiffPanel, DiffSource};
use crate::git::history_panel::HistoryPanel;
use crate::git::merge_panel::MergePanel;
use crate::git::rebase_panel::RebasePanel;
use crate::github::compose_panel::ComposePanel;
use crate::github::dispatch_panel::DispatchPanel;
use crate::github::issue_panel::IssuePanel;
use crate::github::pr_file_diff::PrFileDiffPanel;
use crate::github::pr_panel::PullRequestPanel;
use crate::github::repo_panel::RepoPanel;
use crate::github::run_panel::RunPanel;
use crate::terminals::TerminalPanel;
use crate::ui;
use crate::worktrees::WorktreesPanel;

/// The thing a tab shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabKind {
    /// An open document.
    File(DocumentId),
    /// An open document between two of its versions.
    Diff(DocumentId, DiffSource),
    /// The commit log (one per workspace), or one file's history (one per
    /// file).
    History,
}

/// Sent by a tab's panel when focus enters it (a click, or a command that
/// focuses it), so the workspace knows which pane is active. A tab that just
/// becomes displayed doesn't send it: that happens to a pane as a side
/// effect, when another of its tabs closes or moves away.
pub struct TabActivated;

/// How a panel appears as a tab: its label, leading icon and trailing
/// mark, and (for the panels workspace commands act on by kind) its
/// [`TabKind`].
pub trait TabPanel {
    /// A tab's label and leading icon.
    fn tab_face(&self, cx: &App) -> (SharedString, AnyElement);

    /// A trailing mark after the label (before any close button).
    fn tab_trailing(&self, _cx: &App) -> Option<AnyElement> {
        None
    }

    /// What the panel shows, for commands that act by kind. Most panels
    /// are act-on-by-identity only and keep the default.
    fn tab_kind(&self) -> Option<TabKind> {
        None
    }

    /// What closing the tab now would throw away, in a sentence for the
    /// user, or `None` when nothing is lost.
    fn unsaved(&self, _cx: &App) -> Option<SharedString> {
        None
    }
}

/// A [`TabPanel`] behind its entity, so a tab can be drawn, asked and closed
/// without knowing which panel it holds.
trait AnyTab {
    fn face(&self, cx: &App) -> (SharedString, AnyElement, Option<AnyElement>);
    fn kind(&self, cx: &App) -> Option<TabKind>;
    fn unsaved(&self, cx: &App) -> Option<SharedString>;
    fn remove(&self, dock: &mut DockArea, window: &mut Window, cx: &mut Context<DockArea>);
}

impl<T: TabPanel + BasePanel> AnyTab for Entity<T> {
    fn face(&self, cx: &App) -> (SharedString, AnyElement, Option<AnyElement>) {
        let panel = self.read(cx);
        let (label, icon) = panel.tab_face(cx);
        (label, icon, panel.tab_trailing(cx))
    }

    fn kind(&self, cx: &App) -> Option<TabKind> {
        self.read(cx).tab_kind()
    }

    fn unsaved(&self, cx: &App) -> Option<SharedString> {
        self.read(cx).unsaved(cx)
    }

    fn remove(&self, dock: &mut DockArea, window: &mut Window, cx: &mut Context<DockArea>) {
        dock.remove_panel(self.clone(), window, cx);
    }
}

/// `panel` as the kind of tab it is. A new kind of tab is a [`TabPanel`]
/// impl in its own file plus its type here.
fn as_tab(panel: &Arc<dyn BasePanelView>) -> Option<&dyn AnyTab> {
    macro_rules! one_of {
        ($($kind:ty),* $(,)?) => {
            $(if let Some(tab) = panel.as_any().downcast_ref::<Entity<$kind>>() {
                return Some(tab);
            })*
        };
    }
    one_of!(
        FilePanel,
        DiffPanel,
        HistoryPanel,
        MergePanel,
        RebasePanel,
        PullRequestPanel,
        PrFileDiffPanel,
        IssuePanel,
        RunPanel,
        DispatchPanel,
        ComposePanel,
        RepoPanel,
        ChatPanel,
        TerminalPanel,
        BrowserPanel,
        WorktreesPanel,
        Gallery,
    );
    None
}

/// The small tab-strip icon most panels lead with.
pub(crate) fn tab_icon(icon: gpui_kit::assets::IconName) -> Icon {
    Icon::new(icon)
        .size(ui::size::icon_sm())
        .text_color(ui::color::text_secondary())
}

/// What `panel` shows, if it is one of openAE's panels.
pub fn kind_of(panel: &Arc<dyn BasePanelView>, cx: &App) -> Option<TabKind> {
    as_tab(panel)?.kind(cx)
}

/// What closing `panel` now would throw away.
pub fn unsaved(panel: &Arc<dyn BasePanelView>, cx: &App) -> Option<SharedString> {
    as_tab(panel)?.unsaved(cx)
}

/// Takes `panel` out of `dock`.
pub fn remove(
    panel: &Arc<dyn BasePanelView>,
    dock: &mut DockArea,
    window: &mut Window,
    cx: &mut Context<DockArea>,
) {
    if let Some(tab) = as_tab(panel) {
        tab.remove(dock, window, cx);
    }
}

/// A tab's label, leading icon and trailing mark, as its panel defines them.
/// Panels openAE does not know fall back to their dock name with no icon.
pub fn face(
    panel: &Arc<dyn BasePanelView>,
    cx: &App,
) -> (SharedString, AnyElement, Option<AnyElement>) {
    as_tab(panel).map_or_else(
        || (panel.panel_name(cx).into(), div().into_any_element(), None),
        |tab| tab.face(cx),
    )
}
