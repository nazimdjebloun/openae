//! What the tests drive and read on the picker.

use gpui_kit::{App, Context, Window};

use super::list::Row;
use super::{BranchPicker, Prompt};

impl BranchPicker {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The rows, by label.
    pub fn rows(&self, cx: &App) -> Vec<String> {
        self.list
            .read(cx)
            .delegate()
            .rows
            .iter()
            .filter(|row| !matches!(row, Row::Heading(_)))
            .map(Row::label)
            .collect()
    }

    /// Types `text` into the filter.
    pub fn type_query(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.list
            .update(cx, |list, cx| list.set_query(text, window, cx));
    }

    /// Picks the row labelled `label`.
    pub fn pick(&mut self, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        let row = self
            .list
            .read(cx)
            .delegate()
            .rows
            .iter()
            .find(|row| row.label() == label)
            .cloned()
            .unwrap_or_else(|| panic!("no row {label:?} in {:?}", self.rows(cx)));
        self.choose(row, window, cx);
    }

    pub fn rename(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.start_rename(name, window, cx);
    }

    pub fn delete_branch(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.delete(name, window, cx);
    }

    pub fn asked(&self) -> Option<&Prompt> {
        self.asked.as_ref()
    }

    /// Says yes to the question asked.
    pub fn accept(&mut self, cx: &mut Context<Self>) {
        if let Some(prompt) = self.asked.take() {
            self.repo
                .update(cx, |repo, cx| repo.write(prompt.write, cx));
        }
    }
}
