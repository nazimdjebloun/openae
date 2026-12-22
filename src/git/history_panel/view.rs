//! Drawing the tab: the log beside the detail, in two panes the divider
//! between resizes. The log's own head holds the search box, across its
//! whole width, and the branch toggle. The detail is the commit's head
//! (subject, labels, message, who and when, its id and parents) and then
//! its changed files as cards that open their diffs in place.

use crate::ui::Button;
use git::{CommitDetail, CommitId, Signature};
use gpui_kit::component::list::List;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClipboardItem, Div, FontWeight, TestSupportExt, Window, div, px};
use projects::state::relative_path;

use super::commit_list::chip;
use super::file_cards::shown;
use super::{Detail, HistoryPanel, HistoryScope};
use crate::ui::{self, color, radius, size, space, text};
use crate::when::{ago, date, unix_now};

pub(super) fn compare_head(from: CommitId, to: CommitId) -> Div {
    v_flex()
        .flex_shrink_0()
        .px(space::s3())
        .py(space::s3())
        .gap(space::s1())
        .border_b_1()
        .border_color(color::border_subtle())
        .child(
            h_flex()
                .gap(space::s2())
                .items_center()
                .child(
                    Icon::new(gpui_kit::assets::IconName::GitCompare)
                        .size(size::icon_sm())
                        .text_color(color::text_tertiary()),
                )
                .child(div().font_weight(FontWeight::MEDIUM).child("Comparing"))
                .child(
                    div()
                        .font_family(crate::ui::fonts::code())
                        .text_color(color::text_secondary())
                        .child(format!("{} → {}", from.short(), to.short())),
                ),
        )
        .child(
            div()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child("Ctrl+click another commit to change the second side; click to go back."),
        )
}

impl Render for HistoryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.repo.read(cx);
        let body = if store.info().is_none() {
            let message = if store.last_read().is_none() {
                "Loading…"
            } else {
                "This folder isn't in a git repository."
            };
            ui::note(message).into_any_element()
        } else {
            let log = v_flex().size_full().child(self.log_head(cx)).child(
                v_flex()
                    .id("history-list")
                    .flex_1()
                    .min_h_0()
                    .child(
                        List::new(&self.commits)
                            .flex_1()
                            .min_h_0()
                            .pt(space::s2())
                            .pb(space::s2()),
                    )
                    .test_support(),
            );
            h_resizable("history-split")
                .child(resizable_panel().size_range(px(260.)..px(4000.)).child(log))
                .child(
                    resizable_panel()
                        .size(px(460.))
                        .size_range(px(300.)..px(1600.))
                        .fixed()
                        .child(
                            v_flex()
                                .size_full()
                                .border_l_1()
                                .border_color(color::border_subtle())
                                .child(self.detail_view(cx)),
                        ),
                )
                .into_any_element()
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .children(self.file_bar())
            .child(v_flex().flex_1().min_h_0().child(body))
    }
}

impl HistoryPanel {
    /// The log's head: the search box across the whole column and the
    /// branch toggle, or in a file history the file it follows.
    pub(super) fn log_head(&self, cx: &mut Context<Self>) -> Div {
        let error = self.log_error.clone().map(|error| {
            div()
                .px(space::s3())
                .pb(space::s1())
                .truncate()
                .text_size(text::xs())
                .text_color(color::warning())
                .child(error)
        });
        let head = v_flex()
            .flex_shrink_0()
            .border_b_1()
            .border_color(color::border_subtle());
        if let HistoryScope::File(_) = &self.scope {
            return head.children(error);
        }
        head.child(
            h_flex()
                .h(size::toolbar() + px(8.))
                .px(space::s2())
                .gap(space::s1())
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(ui::field_with(&self.search, cx, |input| {
                            input.small().cleanable(true).prefix(
                                Icon::new(IconName::Search)
                                    .size(size::icon_sm())
                                    .text_color(color::text_tertiary()),
                            )
                        })),
                )
                .child(
                    ui::toggle_button(
                        "history-all-branches",
                        gpui_kit::assets::IconName::GitBranch,
                        "All branches",
                        self.all_branches,
                    )
                    .on_click(
                        cx.listener(|this, _, window, cx| this.toggle_all_branches(window, cx)),
                    ),
                ),
        )
        .children(error)
    }

    /// In a file history, the bar naming the file, above both panes.
    fn file_bar(&self) -> Option<Div> {
        let HistoryScope::File(path) = &self.scope else {
            return None;
        };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let shown = relative_path(&self.root, path).unwrap_or_else(|| path.display().to_string());
        Some(
            h_flex()
                .h(size::toolbar())
                .flex_shrink_0()
                .px(space::s3())
                .gap(space::s2())
                .items_center()
                .border_b_1()
                .border_color(color::border_subtle())
                .child(ui::file_icon(&name))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text::sm())
                        .text_color(color::text_secondary())
                        .child(shown),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .child("History, following renames"),
                ),
        )
    }

    pub(super) fn detail_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let (head, diff) = match &self.detail {
            Detail::Empty => {
                return ui::note("Select a commit to see what it changed.").into_any_element();
            }
            Detail::Loading => return ui::note("Loading…").into_any_element(),
            Detail::Note(note) => return ui::note(note.clone()).into_any_element(),
            Detail::Commit(commit) => (self.commit_head(commit, cx), &commit.diff),
            Detail::Compare { from, to, diff } => (compare_head(*from, *to), &**diff),
        };
        let files = self.files.read(cx).delegate().files.clone();
        let (drawn, left_out) = if self.show_all_files {
            (files.len(), 0)
        } else {
            shown(files.len())
        };
        let any_open = self.cards.any_open();
        let cards: Vec<AnyElement> = files
            .iter()
            .take(drawn)
            .enumerate()
            .map(|(ix, file)| self.file_card(ix, file, cx))
            .collect();
        v_flex()
            .size_full()
            .child(head)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h(px(32.))
                    .px(space::s3())
                    .gap(space::s2())
                    .items_center()
                    .child(ui::change_totals(
                        "history-total",
                        diff.stats.files,
                        diff.stats.additions,
                        diff.stats.deletions,
                    ))
                    .child(div().flex_1())
                    .when(!files.is_empty(), |bar| {
                        bar.child(
                            Button::new("history-expand-all")
                                .label(ui::expand_label(any_open, files.len()))
                                .ghost()
                                .xsmall()
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_all_cards(cx))),
                        )
                    }),
            )
            .child(
                // The files scroll as one, by a bar in its own lane beside
                // the cards; an open card's diff scrolls by its own, inside.
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        v_flex()
                            .id("history-files")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.files_scroll)
                            .pl(space::s2())
                            .pr(size::scrollbar_lane())
                            .pb(space::s3())
                            .gap(space::s2())
                            .when(files.is_empty(), |list| {
                                list.child(
                                    div()
                                        .px(space::s1())
                                        .text_size(text::sm())
                                        .text_color(color::text_tertiary())
                                        .child("No files changed."),
                                )
                            })
                            .children(cards)
                            .when(left_out > 0, |list| {
                                list.child(
                                    h_flex()
                                        .px(space::s1())
                                        .gap(space::s2())
                                        .items_center()
                                        .child(
                                            div()
                                                .text_size(text::xs())
                                                .text_color(color::text_tertiary())
                                                .child(format!("{left_out} more files not shown.")),
                                        )
                                        .child(
                                            Button::new("history-show-all-files")
                                                .label(format!("Show all {} files", files.len()))
                                                .ghost()
                                                .xsmall()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.show_all_files = true;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            }),
                    )
                    .child(
                        div().absolute().inset_0().child(
                            Scrollbar::vertical(&self.files_scroll)
                                .viewport_from_layout()
                                .mode(ScrollbarMode::Always),
                        ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn commit_head(&self, commit: &CommitDetail, cx: &mut Context<Self>) -> Div {
        let summary = &commit.summary;
        let body = commit
            .message
            .split_once("\n\n")
            .map(|(_, body)| reflow(body.trim_end()))
            .filter(|body| !body.is_empty());
        let now = unix_now();
        let author = &summary.author;
        let committer = &summary.committer;
        let hex = summary.id.hex();
        let actions = self.commit_actions(commit, cx);
        let parents = summary.parents.iter().enumerate().map(|(ix, parent)| {
            let parent = *parent;
            div()
                .id(("history-parent", ix))
                .cursor_pointer()
                .font_family(crate::ui::fonts::code())
                .text_color(color::text_secondary())
                .hover(|style| style.text_color(color::text()))
                .child(parent.short())
                .on_click(
                    cx.listener(move |this, _, window, cx| this.show_commit(parent, window, cx)),
                )
        });
        let id_chip = h_flex()
            .id("history-copy-id")
            .flex_shrink_0()
            .h(px(20.))
            .px(px(6.))
            .gap(px(4.))
            .items_center()
            .rounded(radius::MD)
            .border_1()
            .border_color(color::border_subtle())
            .bg(color::panel())
            .cursor_pointer()
            .font_family(crate::ui::fonts::code())
            .text_size(text::xs())
            .text_color(color::text_secondary())
            .hover(|chip| chip.bg(color::hover()).text_color(color::text()))
            .child(summary.id.short())
            .child(Icon::new(IconName::Copy).size(px(11.)))
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new("Copy the full commit id")
                    .build(window, cx)
            })
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(hex.clone()));
            });
        let other_committer = committer.name != author.name || committer.email != author.email;
        v_flex()
            .flex_shrink_0()
            .px(space::s3())
            .pt(space::s3())
            .pb(space::s3())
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
                            .child(summary.subject.clone()),
                    )
                    .child(actions),
            )
            .when(!summary.decorations.is_empty(), |head| {
                head.child(
                    h_flex()
                        .flex_wrap()
                        .gap(space::s1())
                        .children(summary.decorations.iter().map(chip)),
                )
            })
            .children(body.map(|body| {
                div()
                    .id("history-message")
                    .max_h(px(140.))
                    .overflow_y_scroll()
                    .text_size(text::sm())
                    .text_color(color::text_secondary())
                    .child(body)
            }))
            .child(
                h_flex()
                    .gap(space::s2())
                    .items_center()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .id("history-author")
                                    .truncate()
                                    .text_size(text::sm())
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(author.name.clone())
                                    .tooltip({
                                        let email: gpui_kit::SharedString =
                                            author.email.clone().into();
                                        move |window, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(
                                                email.clone(),
                                            )
                                            .build(window, cx)
                                        }
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(text::xs())
                                    .text_color(color::text_tertiary())
                                    .child(when_line(author, now)),
                            ),
                    )
                    .child(id_chip),
            )
            .when(other_committer || !summary.parents.is_empty(), |head| {
                head.child(
                    h_flex()
                        .gap(space::s2())
                        .flex_wrap()
                        .items_center()
                        .text_size(text::xs())
                        .text_color(color::text_tertiary())
                        .when(!summary.parents.is_empty(), |line| {
                            line.child(
                                h_flex()
                                    .gap(space::s1())
                                    .child(if summary.parents.len() > 1 {
                                        "Parents"
                                    } else {
                                        "Parent"
                                    })
                                    .children(parents),
                            )
                        })
                        .when(other_committer, |line| {
                            line.child(format!(
                                "· committed by {} {}",
                                committer.name,
                                ago(now - committer.seconds)
                            ))
                        }),
                )
            })
    }
}

/// A commit body with its paragraphs unwrapped, so they fill the panel's
/// width rather than breaking where the author's editor did (at 72
/// columns, usually). Blank lines, and lines that start a list item, a
/// quote, a heading, a table row or an indented block, keep their breaks.
pub(crate) fn reflow(body: &str) -> String {
    fn keeps_break(line: &str) -> bool {
        let trimmed = line.trim_start();
        line.starts_with([' ', '\t'])
            || trimmed.starts_with(['-', '*', '+', '>', '#', '|'])
            || trimmed
                .split_once(['.', ')'])
                .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    }
    let mut out = String::with_capacity(body.len());
    let mut prev: Option<&str> = None;
    for line in body.lines() {
        if let Some(prev) = prev {
            let breaks = prev.trim().is_empty() || line.trim().is_empty() || keeps_break(line);
            out.push(if breaks { '\n' } else { ' ' });
        }
        out.push_str(line);
        prev = Some(line);
    }
    out
}

/// `2 hours ago · 18 Dec 2026 07:48 +0100`.
fn when_line(person: &Signature, now: i64) -> String {
    format!(
        "{} · {}",
        ago(now - person.seconds),
        date(person.seconds, person.offset)
    )
}
