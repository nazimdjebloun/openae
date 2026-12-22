//! Comments on individual diff lines: picking lines from the diff widget's
//! add buttons, composing, and sending.

use crate::ui::Button;
use forge::{NewReviewComment, PrState};
use gpui_kit::assets::IconName as Lucide;

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Focusable as _, Window, div};

use super::super::patch::PatchLine as PatchLineAlias;
use super::super::{PullRequestPanel, Read, parse_patch};

use crate::github::panel::Need;
use crate::github::tools::Host as _;
use crate::github::write;
use crate::ui::{color, space, text};

use super::LineDraft;

impl PullRequestPanel {
    // Comments on lines ---------------------------------------------------------

    /// Picks the lines the diff widget's add button named: the selected
    /// range, or that one line alone. The widget highlights them; the
    /// comment box opens under the file's diff.
    pub(in crate::github::pr_panel) fn pick_range(
        &mut self,
        range: gpui_kit::component::diff::DiffLineRange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = LineDraft::from_range(&range);
        let path = draft.path.clone();
        self.line_draft = Some(draft);
        if let Some(state) = self.cards.state(&path) {
            let widget_path = state
                .read(cx)
                .files()
                .first()
                .map(|file| file.path().clone());
            if let Some(widget_path) = widget_path {
                let range = self
                    .line_draft
                    .as_ref()
                    .map(|draft| draft.range(widget_path));
                if let Some(range) = range {
                    state.update(cx, |state, cx| state.set_selected_lines(Some(range), cx));
                }
            }
        }
        let handle = self.line_box.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Lets the picked lines go: the draft and the widget's selection.
    pub(super) fn drop_line_pick(&mut self, cx: &mut Context<Self>) {
        let state = self
            .line_draft
            .take()
            .and_then(|draft| self.cards.state(&draft.path));
        if let Some(state) = state {
            state.update(cx, |state, cx| state.set_selected_lines(None, cx));
        }
        cx.notify();
    }

    /// The picked lines' text on the new side, for a suggestion to start
    /// from.
    pub(super) fn picked_text(&self, read: &Read) -> Option<String> {
        let draft = self.line_draft.as_ref()?;
        let file = read
            .files
            .value()?
            .iter()
            .find(|file| file.path == draft.path)?;
        let lines = parse_patch(file.patch.as_deref()?);
        let first = draft.start.unwrap_or(draft.line);
        let picked: Vec<&str> = lines
            .iter()
            .filter_map(|line| match line {
                PatchLineAlias::Added { new, text } | PatchLineAlias::Context { new, text, .. }
                    if (first..=draft.line).contains(&u64::from(*new)) =>
                {
                    Some(text.as_str())
                }
                _ => None,
            })
            .collect();
        Some(picked.join("\n"))
    }

    pub(super) fn suggest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(read) = &self.read else {
            return;
        };
        let Some(picked) = self.picked_text(read) else {
            return;
        };
        let current = self.line_box.read(cx).value().to_string();
        let mut text = current.trim_end().to_owned();
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&format!("```suggestion\n{picked}\n```"));
        self.line_box
            .update(cx, |state, cx| state.set_value(text, window, cx));
        cx.notify();
    }

    pub(super) fn send_line_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(draft), Some(read)) = (self.line_draft.clone(), &self.read) else {
            return;
        };
        let body = self.line_box.read(cx).value().trim().to_owned();
        if body.is_empty() {
            return;
        }
        let new = NewReviewComment {
            commit: read.pull.head_sha.clone(),
            path: draft.path.clone(),
            line: draft.line,
            start_line: draft.start,
            side: draft.side,
            body,
        };
        let (number, store) = (self.number, self.store.clone());
        write::start(
            self,
            Self::tab_writes,
            &store,
            "Commenting on the line…",
            Need::PullRequests,
            window,
            cx,
            move |forge, repo| forge.add_review_comment(repo, number, &new),
            |this, _, window, cx| {
                this.drop_line_pick(cx);
                this.line_box
                    .update(cx, |state, cx| state.set_value("", window, cx));
                this.writes.set_done("Commented on the line");
                this.reread(cx);
            },
        );
    }

    /// The line comment box under an expanded file's diff, while lines are
    /// picked in it.
    pub(in crate::github::pr_panel) fn line_composer(
        &self,
        read: &Read,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(draft) = &self.line_draft else {
            return div().into_any_element();
        };
        let empty = self.line_box.read(cx).value().trim().is_empty();
        let busy = self.writes.doing("Commenting on the line…");
        let mut buttons = vec![
            Button::new("pr-line-send")
                .label("Comment")
                .primary()
                .small()
                .disabled(empty)
                .loading(busy)
                .on_click(cx.listener(|this, _, window, cx| this.send_line_comment(window, cx)))
                .into_any_element(),
        ];
        if draft.side == "RIGHT" && read.pull.state == PrState::Open {
            buttons.push(
                Button::new("pr-line-suggest")
                    .label("Suggest change")
                    .icon(Lucide::Lightbulb)
                    .small()
                    .tooltip("Start a suggestion from the picked lines")
                    .on_click(cx.listener(|this, _, window, cx| this.suggest(window, cx)))
                    .into_any_element(),
            );
        }
        buttons.push(
            Button::new("pr-line-cancel")
                .label("Cancel")
                .small()
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| this.drop_line_pick(cx)))
                .into_any_element(),
        );
        v_flex()
            .mx(space::s2())
            .my(space::s2())
            .p(space::s3())
            .gap(space::s2())
            .rounded(crate::ui::tokens::radius::MD)
            .border_1()
            .border_color(color::border())
            .bg(color::panel())
            .child(
                div()
                    .text_size(text::xs())
                    .text_color(color::text_secondary())
                    .child(format!(
                        "Comment on {} · select lines in the diff to comment on a range",
                        draft.words()
                    )),
            )
            .child(write::composer(&self.line_box, buttons))
            .into_any_element()
    }
}
