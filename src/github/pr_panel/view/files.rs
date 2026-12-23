//! The files changed tab: how much changed, then each file as a card that
//! opens its diff in place, the same cards a commit's files show in History.

use std::path::Path;

use forge::PrFile;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::diff::DiffLineRange;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, WeakEntity, Window, div};

use super::{DIFF_WIDTH, PullRequestPanel, Read, file_mark, standing_in};
use crate::github::pr_panel::{MAX_CARDS, PullRequestEvent};
use crate::github::widgets::{page, skeleton_cards};
use crate::ui::{self, Button, DiffCard, card_note, size, space};

/// A press on one of a card's buttons, which isn't one on the card.
fn on_panel(
    panel: &WeakEntity<PullRequestPanel>,
    act: impl Fn(&mut PullRequestPanel, &mut Context<PullRequestPanel>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let panel = panel.clone();
    move |_, _, cx| {
        cx.stop_propagation();
        panel.update(cx, |this, cx| act(this, cx)).ok();
    }
}

impl PullRequestPanel {
    pub(in crate::github::pr_panel) fn files(
        &self,
        read: &Read,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let any_open = self.cards.any_open();
        let cards = match standing_in(&read.files, || skeleton_cards(8), "No files changed.") {
            Some(standing_in) => standing_in,
            None => {
                let files = read.files.value().map_or(&[][..], Vec::as_slice);
                self.file_cards(read, files, window, cx)
            }
        };
        let total = read
            .files
            .value()
            .filter(|files| !files.is_empty())
            .map(|files| {
                let (added, removed) = files.iter().fold((0, 0), |(added, removed), file| {
                    (
                        added + file.additions as usize,
                        removed + file.deletions as usize,
                    )
                });
                h_flex()
                    .w_full()
                    .h(size::control_sm())
                    .gap(space::s2())
                    .items_center()
                    .child(ui::change_totals(
                        "pr-files-total",
                        files.len(),
                        added,
                        removed,
                    ))
                    .child(div().flex_1())
                    .child(
                        Button::new("pr-expand-all")
                            .label(ui::expand_label(any_open, files.len()))
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_all_cards(cx))),
                    )
            });
        let content = v_flex().gap(space::s2()).children(total).child(cards);
        // The cards scroll together; an open card's diff scrolls by its own,
        // inside.
        page("pr-files", &self.files_scroll, DIFF_WIDTH, content)
    }

    fn file_cards(
        &self,
        read: &Read,
        files: &[PrFile],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let left_out = files.len().saturating_sub(MAX_CARDS);
        let rest = (left_out > 0).then(|| {
            let url = read.pull.url.clone();
            h_flex()
                .gap(space::s2())
                .items_center()
                .justify_center()
                .child(card_note(format!(
                    "{left_out} more files: GitHub sent the first {MAX_CARDS} only."
                )))
                .child(
                    Button::new("pr-files-view-rest")
                        .label("View the rest on GitHub")
                        .ghost()
                        .xsmall()
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
        });
        let files = &files[..files.len().min(MAX_CARDS)];
        let panel = cx.weak_entity();
        let workdir = self.store.read(cx).workdir(cx);
        let mut composer = self
            .line_draft
            .is_some()
            .then(|| self.line_composer(read, cx));
        let cards = ui::diff_card_list(
            "pr-file-cards",
            files.iter().map(|file| file.path.as_str()),
            &self.cards,
            window,
            cx,
            |ix| {
                let file = &files[ix];
                let picked = self
                    .line_draft
                    .as_ref()
                    .is_some_and(|draft| draft.path == file.path);
                let below = if picked { composer.take() } else { None };
                self.file_card(ix, file, workdir.as_deref(), below, &panel)
            },
        );
        v_flex()
            .gap(space::s2())
            .child(cards)
            .when_some(rest, |column, rest| column.child(rest))
            .into_any_element()
    }

    /// One file's card, with the ways to open the file elsewhere on its
    /// head. Picked lines are commented on in `below`, a box under the diff.
    fn file_card(
        &self,
        ix: usize,
        file: &PrFile,
        workdir: Option<&Path>,
        below: Option<AnyElement>,
        panel: &WeakEntity<Self>,
    ) -> AnyElement {
        let (toggled, target) = (panel.clone(), file.clone());
        let card = DiffCard::new(
            format!("pr-file-{ix}"),
            &file.path,
            file_mark(file),
            &self.cards,
            move |_, cx| {
                toggled
                    .update(cx, |this, cx| this.toggle_card(&target, cx))
                    .ok();
            },
        )
        .renamed_from(file.previous_path.clone())
        .counts(file.additions as usize, file.deletions as usize);
        let local = workdir
            .map(|workdir| workdir.join(&file.path))
            .filter(|path| path.is_file());
        let card = match local {
            Some(path) => card.action(
                ui::icon_button(("pr-file-open", ix), Lucide::FileCode, "Open local file")
                    .on_click(on_panel(panel, move |_, cx| {
                        cx.emit(PullRequestEvent::OpenFile(path.clone()));
                    })),
            ),
            None => card,
        };
        let (tab_file, side_file) = (file.clone(), file.clone());
        let card = card
            .action(
                ui::icon_button(("pr-file-diff", ix), Lucide::FileDiff, "Open diff in a tab")
                    .on_click(on_panel(panel, move |this, cx| {
                        this.open_diff(&tab_file, false, cx);
                    })),
            )
            .action(
                ui::icon_button(
                    ("pr-file-side", ix),
                    Lucide::PanelRightOpen,
                    "Open diff in a side pane",
                )
                .on_click(on_panel(panel, move |this, cx| {
                    this.open_diff(&side_file, true, cx);
                })),
            );
        let card = card.below(below);
        if !self.can_comment {
            return card.into_any_element();
        }
        let weak = panel.clone();
        card.decorate(move |diff| {
            diff.on_add_annotation(
                move |range: &DiffLineRange, window: &mut Window, cx: &mut App| {
                    let range = range.clone();
                    weak.update(cx, |this, cx| this.pick_range(range, window, cx))
                        .ok();
                },
            )
        })
        .into_any_element()
    }
}
