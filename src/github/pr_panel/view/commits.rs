//! The commits tab: the pull request's commits on a line, newest work last,
//! beside what the selected one changed — the way the History tab reads.

use forge::{ForgeCommit, PrCommit, PrFile};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, FontWeight, WeakEntity, Window, div};

use super::{DIFF_WIDTH, PullRequestPanel, Read, file_mark, standing_in};
use crate::github::panel::{since, since_short};
use crate::github::pr_panel::{MAX_CARDS, Part};
use crate::github::widgets::{
    Row, copy_pill, fact, page, person, placeholder, short_sha, skeleton_detail, skeleton_list,
};
use crate::ui::glyph::Glyph;
use crate::ui::tokens;
use crate::ui::{self, Button, DiffCard, card_note, color, fonts, size, space, text, tight};

/// The dot a commit is on the line. The selected one is filled.
fn dot(selected: bool) -> AnyElement {
    div()
        .size(tokens::github::COMMIT_DOT)
        .rounded_full()
        .border_2()
        .border_color(if selected {
            color::accent()
        } else {
            color::text_tertiary()
        })
        .bg(if selected {
            color::accent()
        } else {
            color::panel()
        })
        .into_any_element()
}

impl PullRequestPanel {
    pub(in crate::github::pr_panel) fn commits(
        &self,
        read: &Read,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let list = match standing_in(&read.commits, || skeleton_list(8), "No commits yet.") {
            Some(standing_in) => div()
                .size_full()
                .p(space::s2())
                .child(standing_in)
                .into_any_element(),
            None => {
                let commits = read.commits.value().map_or(&[][..], Vec::as_slice);
                self.commit_list(commits, cx)
            }
        };
        let detail = match &self.commit_detail {
            Part::Waiting if self.selected_commit.is_some() => skeleton_detail(),
            Part::Waiting => placeholder(
                Glyph::Diff,
                "Select a commit to see what it changed",
                None,
                None,
            ),
            Part::Failed(message) => placeholder(
                Glyph::Error,
                "Couldn't read this commit",
                Some(message.clone()),
                self.selected_commit.clone().map(|sha| {
                    Button::new("pr-commit-retry")
                        .label("Try again")
                        .retry()
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.read_commit(sha.clone(), cx);
                        }))
                        .into_any_element()
                }),
            ),
            Part::Ready(detail) => self.commit_detail_view(detail, window, cx),
        };
        h_resizable("pr-commits-split")
            .child(
                resizable_panel()
                    .size(tokens::github::COMMITS_PANE)
                    .size_range(
                        tokens::github::COMMITS_PANE_LEAST..tokens::github::COMMITS_PANE_MOST,
                    )
                    .fixed()
                    .child(list),
            )
            .child(
                resizable_panel()
                    .size_range(tokens::github::COMMIT_LEAST..size::unlimited())
                    .child(
                        v_flex()
                            .size_full()
                            .min_w_0()
                            .border_l_1()
                            .border_color(color::border_subtle())
                            .child(detail),
                    ),
            )
            .into_any_element()
    }

    fn commit_list(&self, commits: &[PrCommit], cx: &Context<Self>) -> AnyElement {
        let rows = commits.iter().enumerate().map(|(ix, commit)| {
            let selected = self.selected_commit.as_deref() == Some(commit.sha.as_str());
            let sha = commit.sha.clone();
            Row::new(
                format!("pr-commit-{ix}"),
                dot(selected),
                commit.title.clone(),
            )
            .time(since_short(commit.authored_at), since(commit.authored_at))
            .detail(div().min_w_0().truncate().child(commit.author.clone()))
            .end(Some(
                div()
                    .flex_shrink_0()
                    .font_family(fonts::code())
                    .child(short_sha(&commit.sha))
                    .into_any_element(),
            ))
            .selected(selected)
            .build()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_commit(&sha, cx);
            }))
        });
        // The line the dots sit on, behind the rows.
        let line = div()
            .absolute()
            .top(space::s3() + tight::LG)
            // The last row's own dot: under it there is nothing to lead to.
            .bottom(tokens::github::COMMIT_LINE_END)
            .left(space::s2() + space::s2() + space::s1() + tokens::github::COMMIT_LINE_LEFT)
            .w(size::hairline())
            .bg(color::border());
        div()
            .id("pr-commit-list")
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .relative()
                    .w_full()
                    .p(space::s2())
                    .gap(space::s1())
                    .when(commits.len() > 1, |list| list.child(line))
                    .children(rows),
            )
            .into_any_element()
    }

    /// The selected commit's detail: its message, who wrote it, and its
    /// files as cards.
    fn commit_detail_view(
        &self,
        detail: &ForgeCommit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = crate::git::history_panel::view::reflow(
            detail
                .message
                .split_once("\n\n")
                .map(|(_, body)| body)
                .unwrap_or("")
                .trim_end(),
        );
        let url = detail.url.clone();
        let head = v_flex()
            .flex_shrink_0()
            .w_full()
            .px(space::s4())
            .py(space::s3())
            .gap(space::s2())
            .border_b_1()
            .border_color(color::border_subtle())
            .child(
                h_flex()
                    .gap(space::s2())
                    .items_start()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(text::base())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color::text())
                            .child(detail.title.clone()),
                    )
                    .child(
                        ui::icon_button("pr-commit-web", Lucide::ExternalLink, "Open on GitHub")
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    ),
            )
            .when(!body.is_empty(), |head| {
                head.child(
                    div()
                        .id("pr-commit-body")
                        .max_h(size::commit_message())
                        .overflow_y_scroll()
                        .text_size(text::sm())
                        .text_color(color::text_secondary())
                        .child(body),
                )
            })
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x(space::s3())
                    .gap_y(space::s1())
                    .items_center()
                    .text_size(text::sm())
                    .child(person(&detail.author))
                    .child(fact(Lucide::Clock, since(detail.authored_at)))
                    .child(copy_pill(
                        "pr-copy-sha",
                        Lucide::GitCommitHorizontal,
                        short_sha(&detail.sha),
                        detail.sha.clone(),
                    )),
            );
        let any_open = self.commit_cards.any_open();
        let left_out = detail.files.len().saturating_sub(MAX_CARDS);
        let panel = cx.weak_entity();
        let cards = ui::diff_card_list(
            format!("pr-commit-cards-{}", detail.sha),
            detail
                .files
                .iter()
                .take(MAX_CARDS)
                .map(|file| file.path.as_str()),
            &self.commit_cards,
            window,
            cx,
            |ix| self.commit_file_card(ix, &detail.files[ix], &panel),
        );
        let total = h_flex()
            .h(size::control_sm())
            .gap(space::s2())
            .items_center()
            .child(ui::change_totals(
                "pr-commit-total",
                detail.files.len(),
                detail.additions as usize,
                detail.deletions as usize,
            ))
            .child(div().flex_1())
            .child(
                Button::new("pr-commit-expand-all")
                    .label(ui::expand_label(any_open, detail.files.len()))
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_all_commit_cards(cx))),
            );
        let files = if detail.files.is_empty() {
            card_note("No files changed.")
        } else {
            v_flex()
                .gap(space::s2())
                .child(total)
                .child(cards)
                .when(left_out > 0, |list| {
                    list.child(card_note(format!(
                        "{left_out} more files not shown (GitHub sends the first {MAX_CARDS})."
                    )))
                })
                .into_any_element()
        };
        v_flex()
            .size_full()
            .min_w_0()
            .child(head)
            .child(page(
                "pr-commit-files",
                &self.commit_scroll,
                DIFF_WIDTH,
                files,
            ))
            .into_any_element()
    }

    /// A commit detail file's card: the same as a pull request file's,
    /// without the pull request's own actions.
    fn commit_file_card(&self, ix: usize, file: &PrFile, panel: &WeakEntity<Self>) -> AnyElement {
        let (toggled, target) = (panel.clone(), file.clone());
        DiffCard::new(
            format!("pr-commit-file-{ix}"),
            &file.path,
            file_mark(file),
            &self.commit_cards,
            move |_, cx| {
                toggled
                    .update(cx, |this, cx| this.toggle_commit_card(&target, cx))
                    .ok();
            },
        )
        .renamed_from(file.previous_path.clone())
        .counts(file.additions as usize, file.deletions as usize)
        .into_any_element()
    }
}
