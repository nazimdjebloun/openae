//! Picking lines and blocks in the diff, and staging, unstaging or
//! discarding just those.

use crate::ui::Button;
use git::diff::{PatchLine, change_blocks};
use git::git_status::repo_base;
use git::{LineRef, LinesAction};
use gpui_kit::component::IconName;
use gpui_kit::component::diff::{DiffGutterMarker, DiffLinePosition, DiffLineRange, DiffSide};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, SharedString, Window};

use super::{DiffPanel, DiffSource, Shown};
use crate::git::repo_store::{GitWrite, WriteFinished};

/// A line's number on `side`, if it has one there.
pub(super) fn number(line: PatchLine, side: DiffSide) -> Option<usize> {
    match side {
        DiffSide::Original => line.old,
        DiffSide::Modified => line.new,
    }
}

/// Whether folding to `context` lines around each change hides the line at
/// `position`: no change is that close to it.
pub(super) fn folded(lines: &[PatchLine], position: &DiffLinePosition, context: usize) -> bool {
    let Some(at) = lines
        .iter()
        .position(|line| number(*line, position.side()) == Some(position.line()))
    else {
        return false;
    };
    let near = &lines[at.saturating_sub(context)..(at + context + 1).min(lines.len())];
    !near.iter().any(|line| line.is_change())
}

/// A changed line as git is told about it; `None` for an unchanged one.
pub(super) fn line_ref(line: PatchLine) -> Option<LineRef> {
    match (line.old, line.new) {
        (Some(old), None) => Some(LineRef::Removed(old)),
        (None, Some(new)) => Some(LineRef::Added(new)),
        _ => None,
    }
}

/// The changed lines that `range` covers, as the diff widget shows them
/// selected: on one side, that side's lines numbered within it; across both,
/// every line between its ends in patch order.
pub(super) fn picked(lines: &[PatchLine], range: &DiffLineRange) -> Vec<LineRef> {
    if range.side() == range.end_side() {
        let (low, high) = (
            range.start().min(range.end()),
            range.start().max(range.end()),
        );
        return lines
            .iter()
            .filter(|line| number(**line, range.side()).is_some_and(|n| (low..=high).contains(&n)))
            .filter_map(|line| line_ref(*line))
            .collect();
    }
    let at = |side, n| lines.iter().position(|line| number(*line, side) == Some(n));
    let (Some(a), Some(b)) = (
        at(range.side(), range.start()),
        at(range.end_side(), range.end()),
    ) else {
        return Vec::new();
    };
    lines[a.min(b)..=a.max(b)]
        .iter()
        .filter_map(|line| line_ref(*line))
        .collect()
}

impl DiffPanel {
    /// Lines can be picked here: a staged or unstaged diff on show, of a
    /// file both sides have under one name. git takes a new, deleted or
    /// renamed file whole.
    pub(super) fn can_pick_lines(&self) -> bool {
        let whole_file = self.patch.as_deref().is_some_and(|patch| {
            patch
                .lines()
                .take(2)
                .any(|line| line.ends_with("/dev/null"))
        });
        !self.source.line_actions().is_empty()
            && self.shown == Shown::Diff
            && self.old_path.is_none()
            && !whole_file
    }

    /// The file's path in the repo, with `/`, as git takes it.
    pub(super) fn repo_path(&self, cx: &App) -> Option<String> {
        let info = self.repo.read(cx).info()?;
        let workdir = info.workdir.as_deref()?;
        let base = repo_base(workdir, &self.root);
        let relative = self.path.strip_prefix(&base).ok()?;
        let parts: Vec<String> = relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        (!parts.is_empty()).then(|| parts.join("/"))
    }

    /// The changed lines among those selected by their numbers.
    pub(super) fn selected_changes(&self, cx: &App) -> Vec<LineRef> {
        if !self.can_pick_lines() {
            return Vec::new();
        }
        self.state
            .read(cx)
            .selected_lines()
            .map(|range| picked(&self.lines, &range))
            .unwrap_or_default()
    }

    /// Sends the selected lines to git: discarding asks first.
    pub fn apply_selected(
        &mut self,
        action: LinesAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = self.selected_changes(cx);
        self.apply(lines, action, window, cx);
    }

    /// Stages (unstages, staged) the block of changes holding `position`.
    pub fn apply_block(
        &mut self,
        position: &DiffLinePosition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(&action) = self.source.line_actions().first() else {
            return;
        };
        let at = self
            .lines
            .iter()
            .position(|line| number(*line, position.side()) == Some(position.line()));
        let lines = at
            .and_then(|at| {
                change_blocks(&self.lines)
                    .into_iter()
                    .find(|block| block.contains(&at))
            })
            .map(|block| {
                self.lines[block]
                    .iter()
                    .filter_map(|line| line_ref(*line))
                    .collect()
            })
            .unwrap_or_default();
        self.apply(lines, action, window, cx);
    }

    /// Does `action` to the change at `ix`, from the bar under the diff.
    /// Nothing is asked first: discarding there means holding the button.
    pub(super) fn apply_change(&mut self, ix: usize, action: LinesAction, cx: &mut Context<Self>) {
        let Some(block) = change_blocks(&self.lines).into_iter().nth(ix) else {
            return;
        };
        let lines: Vec<LineRef> = self.lines[block]
            .iter()
            .filter_map(|line| line_ref(*line))
            .collect();
        let Some(path) = self.repo_path(cx).filter(|_| self.can_pick_lines()) else {
            return;
        };
        self.line_error = None;
        if action != LinesAction::Discard {
            self.taken += 1;
        }
        self.repo.update(cx, |repo, cx| {
            repo.write(
                GitWrite::Lines {
                    path,
                    lines,
                    action,
                },
                cx,
            );
        });
        cx.notify();
    }

    pub(super) fn apply(
        &mut self,
        lines: Vec<LineRef>,
        action: LinesAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if lines.is_empty() || !self.can_pick_lines() {
            return;
        }
        let Some(path) = self.repo_path(cx) else {
            return;
        };
        let count = lines.len();
        let write = GitWrite::Lines {
            path,
            lines,
            action,
        };
        self.line_error = None;
        self.state
            .update(cx, |state, cx| state.set_selected_lines(None, cx));
        if action != LinesAction::Discard || !self.confirm_discard {
            self.repo.update(cx, |repo, cx| repo.write(write, cx));
            return;
        }
        let (title, body): (SharedString, SharedString) = if count == 1 {
            (
                "Discard this line?".into(),
                "The file on disk loses this change. This can't be undone.".into(),
            )
        } else {
            (
                format!("Discard these {count} lines?").into(),
                "The file on disk loses these changes. This can't be undone.".into(),
            )
        };
        #[cfg(test)]
        {
            let _ = (window, body);
            self.asked = Some(title);
            self.repo.update(cx, |repo, cx| repo.write(write, cx));
        }
        #[cfg(not(test))]
        {
            let repo = self.repo.downgrade();
            let write = write.clone();
            crate::ui::confirm(
                window,
                cx,
                title.clone(),
                body.clone(),
                "Discard",
                true,
                move |_, cx| {
                    repo.update(cx, |repo, cx| repo.write(write.clone(), cx))
                        .ok();
                },
            );
        }
    }

    /// Keeps the error of a lines write sent for this file.
    pub(super) fn write_finished(&mut self, finished: &WriteFinished, cx: &mut Context<Self>) {
        let GitWrite::Lines { path, .. } = &finished.write else {
            return;
        };
        if self.repo_path(cx).as_deref() == Some(path.as_str()) {
            self.line_error = finished.error.clone();
            cx.notify();
        }
    }

    /// A gutter button for each block of changes, at its first line.
    pub(super) fn block_markers(&self, cx: &App) -> Vec<DiffGutterMarker> {
        if !self.can_pick_lines() {
            return Vec::new();
        }
        let Some(path) = self
            .state
            .read(cx)
            .files()
            .first()
            .map(|file| file.path().clone())
        else {
            return Vec::new();
        };
        let label = match self.source {
            DiffSource::Staged => "Unstage this change",
            _ => "Stage this change",
        };
        change_blocks(&self.lines)
            .into_iter()
            .enumerate()
            .filter_map(|(ix, block)| {
                let first = self.lines[block.start];
                let (side, line) = match (first.old, first.new) {
                    (Some(old), None) => (DiffSide::Original, old),
                    (_, Some(new)) => (DiffSide::Modified, new),
                    (None, None) => return None,
                };
                let position = DiffLinePosition::new(path.clone(), side, line);
                Some(DiffGutterMarker::new(("diff-block", ix), position).with_label(label))
            })
            .collect()
    }

    /// The bar's buttons for the selected lines; none without a selection.
    pub(super) fn line_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let count = self.selected_changes(cx).len();
        if count == 0 {
            return Vec::new();
        }
        let lines = if count == 1 { "line" } else { "lines" };
        self.source
            .line_actions()
            .iter()
            .map(|&action| {
                let (id, icon, label) = match action {
                    LinesAction::Stage => ("diff-stage-lines", IconName::Plus, "Stage"),
                    LinesAction::Unstage => ("diff-unstage-lines", IconName::Minus, "Unstage"),
                    LinesAction::Discard => ("diff-discard-lines", IconName::Undo2, "Discard"),
                };
                Button::new(id)
                    .icon(icon)
                    .label(label)
                    .ghost()
                    .xsmall()
                    .tooltip(format!("{label} the {count} selected {lines}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.apply_selected(action, window, cx);
                    }))
                    .into_any_element()
            })
            .collect()
    }

    /// The discard last asked about.
    #[cfg(test)]
    pub fn asked(&self) -> Option<&SharedString> {
        self.asked.as_ref()
    }

    /// Selects lines, as clicking their numbers does.
    #[cfg(test)]
    pub fn select_lines(
        &self,
        side: DiffSide,
        start: usize,
        end_side: DiffSide,
        end: usize,
        cx: &mut App,
    ) {
        let path = self
            .state
            .read(cx)
            .files()
            .first()
            .map(|file| file.path().clone());
        let range =
            path.map(|path| DiffLineRange::new(path, side, start, end).with_end_side(end_side));
        self.state
            .update(cx, |state, cx| state.set_selected_lines(range, cx));
    }

    /// The gutter buttons on show, by the line each sits at.
    #[cfg(test)]
    pub fn block_buttons(&self, cx: &App) -> Vec<(DiffSide, usize)> {
        self.block_markers(cx)
            .iter()
            .map(|marker| (marker.position().side(), marker.position().line()))
            .collect()
    }

    /// The path the diff widget names the file by.
    #[cfg(test)]
    pub fn block_path(&self, cx: &App) -> Option<SharedString> {
        self.state
            .read(cx)
            .files()
            .first()
            .map(|file| file.path().clone())
    }

    #[cfg(test)]
    pub fn line_error(&self) -> Option<&SharedString> {
        self.line_error.as_ref()
    }
}
