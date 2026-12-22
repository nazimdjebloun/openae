//! What the workspace tests read off a History tab.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window};

use super::file_list::change_mark;
use super::{Detail, HistoryPanel};

impl HistoryPanel {
    /// The listed commits' subjects, for tests.
    pub fn subjects(&self, cx: &App) -> Vec<String> {
        let rows = self.commits.read(cx).delegate();
        rows.commits
            .iter()
            .map(|commit| commit.subject.clone())
            .collect()
    }

    /// A file history's rows, for tests: `L subject`, then `as <path>` when
    /// the file had another name at that commit.
    pub fn file_rows(&self, cx: &App) -> Vec<String> {
        let rows = self.commits.read(cx).delegate();
        rows.commits
            .iter()
            .zip(&rows.steps)
            .map(|(commit, step)| {
                let (letter, _, _) = change_mark(step.change);
                let mut row = format!("{letter} {}", commit.subject);
                if rows.current.as_deref() != Some(step.path.as_str()) {
                    row += &format!(" as {}", step.path);
                }
                row
            })
            .collect()
    }

    /// The commit labels on the listed commits, for tests: `subject: a, b`.
    pub fn labels(&self, cx: &App) -> Vec<String> {
        let rows = self.commits.read(cx).delegate();
        rows.commits
            .iter()
            .filter(|commit| !commit.decorations.is_empty())
            .map(|commit| {
                let names: Vec<&str> = commit.decorations.iter().map(|d| d.name.as_str()).collect();
                format!("{}: {}", commit.subject, names.join(", "))
            })
            .collect()
    }

    /// The detail side, for tests: the commit's subject or the compare's
    /// ends, then each changed file as `L path`.
    pub fn detail_text(&self, cx: &App) -> Vec<String> {
        let head = match &self.detail {
            Detail::Empty => "[empty]".into(),
            Detail::Loading => "[loading]".into(),
            Detail::Note(note) => format!("[{note}]"),
            Detail::Commit(commit) => commit.summary.subject.clone(),
            Detail::Compare { from, to, .. } => format!("{}..{}", from.short(), to.short()),
        };
        let files = self.files.read(cx).delegate().files.iter().map(|file| {
            let (letter, _, _) = change_mark(file.change);
            format!("{letter} {}", file.path)
        });
        std::iter::once(head).chain(files).collect()
    }

    /// The selected commit's subject, if the log lists it, for tests.
    pub fn selected_subject(&self, cx: &App) -> Option<String> {
        let rows = self.commits.read(cx).delegate();
        let ix = self.commits.read(cx).selected_index()?;
        rows.commits
            .get(ix.row)
            .map(|commit| commit.subject.clone())
    }

    /// The short id of the commit the detail is about, for tests.
    pub fn selected_short(&self, _: &App) -> String {
        self.selected.map(|id| id.short()).unwrap_or_default()
    }
    pub fn set_page(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        self.reload(false, window, cx);
    }
    pub fn has_more(&self, cx: &App) -> bool {
        self.commits.read(cx).delegate().has_more
    }
    pub fn search(&self) -> &Entity<InputState> {
        &self.search
    }
    /// Opens the `ix`th changed file in a diff tab, as its card's
    /// "Open in a diff tab" menu item does.
    pub fn open_changed_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.open_file(ix, cx);
    }
}
