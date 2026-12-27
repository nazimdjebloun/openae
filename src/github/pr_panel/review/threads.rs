//! The conversation's events: comments, reviews and the threads on diff
//! lines, with replying, resolving and applying a suggestion.

use forge::{Comment, CommentKind, PrState, Review, ReviewComment, ReviewState};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Focusable as _, FontWeight, SharedString, Window, div};

use super::super::discussion::{Said, hunk_tail, review_face};
use super::super::{Part, PullRequestPanel, Read};
use super::{replace_lines, suggestion};
use crate::github::panel::{Need, since};
use crate::github::tools::{self, Host as _};
use crate::github::widgets::{
    avatar, comment_card, fold, framed, glyph_node, icon_node, prose, skeleton_comments,
    timeline_item,
};
use crate::github::write;
use crate::ui::tokens;
use crate::ui::{
    self, Button, InteractionExt as _, chip, color, fonts, radius, size, space, text, tight,
};

impl PullRequestPanel {
    // Threads -------------------------------------------------------------------

    pub(super) fn reply_thread(&mut self, first: u64, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.thread_box.read(cx).value().trim().to_owned();
        if body.is_empty() {
            return;
        }
        let (number, store) = (self.number, self.store.clone());
        write::start(
            self,
            Self::tab_writes,
            &store,
            "Replying…",
            Need::PullRequests,
            window,
            cx,
            move |forge, repo| forge.reply_review_comment(repo, number, first, &body),
            |this, _, window, cx| {
                this.thread_reply = None;
                this.thread_box
                    .update(cx, |state, cx| state.set_value("", window, cx));
                this.writes.set_done("Replied");
                this.reread(cx);
            },
        );
    }

    pub(super) fn set_resolved(
        &mut self,
        thread: String,
        resolved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = self.store.clone();
        write::start(
            self,
            Self::tab_writes,
            &store,
            if resolved {
                "Resolving…"
            } else {
                "Reopening the thread…"
            },
            Need::PullRequests,
            window,
            cx,
            move |forge, _| forge.set_thread_resolved(&thread, resolved),
            move |this, (), _, cx| {
                this.writes.set_done(if resolved {
                    "Resolved"
                } else {
                    "Thread reopened"
                });
                this.reread(cx);
            },
        );
    }

    pub(super) fn apply_suggestion(
        &mut self,
        comment: ReviewComment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(read), Some(text)) = (&self.read, suggestion(&comment.body)) else {
            return;
        };
        let Some(end) = comment.line else {
            return;
        };
        let start = comment.start_line.unwrap_or(end);
        let branch = read.pull.head_branch.clone();
        let path = comment.path.clone();
        let message = format!("Apply suggestion from {}'s review", comment.author);
        let store = self.store.clone();
        write::start(
            self,
            Self::tab_writes,
            &store,
            "Committing the suggestion…",
            Need::PullRequests,
            window,
            cx,
            move |forge, repo| {
                let (current, sha) = forge.file_text(repo, &path, &branch)?;
                let changed = replace_lines(&current, start, end, &text).ok_or_else(|| {
                    forge::ForgeError::Decode(format!(
                        "{path} no longer has lines {start}–{end} on {branch}"
                    ))
                })?;
                forge.commit_file(repo, &path, &branch, &sha, &changed, &message)
            },
            |this, (), _, cx| {
                this.writes
                    .set_done("Suggestion committed to the pull request's branch");
                this.reread(cx);
            },
        );
    }

    /// The button that commits a comment's suggested change, for an account
    /// that can.
    fn apply_button(
        &self,
        read: &Read,
        comment: &ReviewComment,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let fork = read.pull.head.contains(':');
        let can_apply = !fork
            && read.pull.state == PrState::Open
            && self.store.read(cx).can_push()
            && comment.line.is_some()
            && !comment.outdated
            && comment.side.as_deref() != Some("LEFT")
            && suggestion(&comment.body).is_some();
        if !can_apply {
            return None;
        }
        let weak = cx.weak_entity();
        let comment = comment.clone();
        let place = match comment.start_line {
            Some(start) => format!(
                "{} lines {start}–{}",
                comment.path,
                comment.line.unwrap_or(start)
            ),
            None => format!("{} line {}", comment.path, comment.line.unwrap_or(0)),
        };
        let branch = read.pull.head_branch.clone();
        Some(
            Button::new(("pr-apply", comment.id as usize))
                .label("Apply suggestion")
                .icon(Lucide::Check)
                .small()
                .disabled(self.writes.busy())
                .on_click(move |_, window, cx| {
                    let (weak, comment) = (weak.clone(), comment.clone());
                    ui::confirm(
                        window,
                        cx,
                        "Apply this suggestion?",
                        format!("It replaces {place} and commits that to {branch} on GitHub."),
                        "Commit",
                        false,
                        move |window, cx| {
                            let comment = comment.clone();
                            weak.update(cx, |this, cx| this.apply_suggestion(comment, window, cx))
                                .ok();
                        },
                    );
                })
                .into_any_element(),
        )
    }

    /// One comment of a thread: who and when over the words.
    fn thread_comment(
        &self,
        read: &Read,
        comment: &ReviewComment,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let parts = tools::comment_parts(
            self,
            &tools::Said {
                kind: CommentKind::Review,
                id: comment.id,
                author: &comment.author,
                body: &comment.body,
                reactions: &comment.reactions,
            },
            cx,
        );
        h_flex()
            .w_full()
            .min_w_0()
            .items_start()
            .gap(space::s2())
            .child(avatar(&comment.author, 20.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space::s1())
                    .child(
                        h_flex()
                            .h(size::control_xs())
                            .gap(tight::LG)
                            .items_center()
                            .text_size(text::xs())
                            .text_color(color::text_tertiary())
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(color::text())
                                    .child(comment.author.clone()),
                            )
                            .child(since(comment.created_at))
                            .child(div().flex_1())
                            .children(parts.tools),
                    )
                    .child(parts.body)
                    .children(parts.reactions)
                    .children(
                        self.apply_button(read, comment, cx)
                            .map(|apply| h_flex().child(apply)),
                    ),
            )
            .into_any_element()
    }

    /// Replying to a thread and settling it, or the box while a reply is
    /// written.
    fn thread_foot(
        &self,
        first: u64,
        thread: Option<&forge::ReviewThread>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.store.read(cx).login(cx)?;
        let key = first as usize;
        if self.thread_reply == Some(first) {
            let empty = !write::has_text(&self.thread_box, cx);
            let buttons = vec![
                Button::new(("pr-thread-send", key))
                    .label("Reply")
                    .primary()
                    .small()
                    .disabled(empty || self.writes.busy())
                    .loading(self.writes.doing("Replying…"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.reply_thread(first, window, cx);
                    }))
                    .into_any_element(),
                Button::new(("pr-thread-cancel", key))
                    .label("Cancel")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.thread_reply = None;
                        cx.notify();
                    }))
                    .into_any_element(),
            ];
            return Some(write::composer(&self.thread_box, buttons));
        }
        let settle = thread.map(|thread| {
            let (id, resolved) = (thread.id.clone(), thread.resolved);
            Button::new(("pr-thread-resolve", key))
                .label(if resolved { "Unresolve" } else { "Resolve" })
                .icon(Lucide::CheckCheck)
                .small()
                .ghost()
                .disabled(self.writes.busy())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_resolved(id.clone(), !resolved, window, cx);
                }))
        });
        Some(
            h_flex()
                .gap(space::s1())
                .child(
                    Button::new(("pr-thread-reply", key))
                        .label("Reply")
                        .icon(Lucide::Reply)
                        .small()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.thread_reply = Some(first);
                            let handle = this.thread_box.focus_handle(cx);
                            window.focus(&handle, cx);
                            cx.notify();
                        })),
                )
                .children(settle)
                .into_any_element(),
        )
    }

    /// A thread on a diff line: where, the lines it is about, and what was
    /// said. A resolved one starts folded.
    fn thread_card(
        &self,
        read: &Read,
        first: &ReviewComment,
        replies: Vec<&ReviewComment>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let thread = read
            .threads
            .iter()
            .find(|thread| thread.comments.contains(&first.id));
        let resolved = thread.is_some_and(|thread| thread.resolved);
        let id = first.id;
        // Resolved threads fold; an open one has nothing to hide.
        let open = !resolved || self.threads.is_open(&id);
        let lines = match (first.start_line, first.line) {
            (Some(start), Some(line)) if start < line => format!(":{start}–{line}"),
            (_, Some(line)) => format!(":{line}"),
            (_, None) => String::new(),
        };
        let count = replies.len() + 1;
        let head = h_flex()
            .id(("pr-thread", id as usize))
            .w_full()
            .min_w_0()
            .h(tokens::github::THREAD_HEAD)
            .px(space::s3())
            .gap(space::s2())
            .items_center()
            .text_size(text::xs())
            .when(resolved, |head| {
                head.rounded_t(radius::LG)
                    .when(!open, |head| head.rounded_b(radius::LG))
                    .clickable_row()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.threads.toggle(id);
                        cx.notify();
                    }))
                    .child(ui::chevron(("pr-thread-chevron", id as usize), open))
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .font_family(fonts::code())
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(color::text())
                            .child(first.path.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(color::text_tertiary())
                            .child(lines),
                    ),
            )
            .when(first.outdated || first.line.is_none(), |head| {
                head.child(chip("Outdated", color::warning()))
            })
            .when(resolved, |head| {
                head.child(
                    div()
                        .flex_shrink_0()
                        .text_color(color::text_tertiary())
                        .child(match count {
                            1 => "1 comment".to_owned(),
                            count => format!("{count} comments"),
                        }),
                )
                .child(chip("Resolved", color::success()))
            });
        let content = (!resolved || self.threads.draws(&id)).then(|| {
            let mut comments = vec![self.thread_comment(read, first, cx)];
            comments.extend(
                replies
                    .into_iter()
                    .map(|reply| self.thread_comment(read, reply, cx)),
            );
            v_flex()
                .w_full()
                .min_w_0()
                .border_t_1()
                .border_color(color::border_subtle())
                .children(hunk_tail(&first.diff_hunk))
                .child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .p(space::s3())
                        .gap(space::s3())
                        .children(comments)
                        .children(self.thread_foot(id, thread, cx)),
                )
                .into_any_element()
        });
        framed()
            .child(head)
            .child(fold(
                format!("pr-thread-fold-{id}"),
                open,
                content,
                window,
                cx,
            ))
            .into_any_element()
    }

    /// Comments, reviews and diff-line threads, oldest first: whatever has
    /// landed, with skeletons standing in for the lot while none has.
    pub(in crate::github::pr_panel) fn timeline(
        &self,
        read: &Read,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let all_waiting = matches!(&read.comments, Part::Waiting)
            && matches!(&read.reviews, Part::Waiting)
            && matches!(&read.review_comments, Part::Waiting);
        if all_waiting {
            return div()
                .pb(space::s4())
                .child(skeleton_comments(3))
                .into_any_element();
        }
        let no_comments: Vec<Comment> = Vec::new();
        let no_reviews: Vec<Review> = Vec::new();
        let no_review_comments: Vec<ReviewComment> = Vec::new();
        let comments = read.comments.value().unwrap_or(&no_comments);
        let reviews = read.reviews.value().unwrap_or(&no_reviews);
        let review_comments = read.review_comments.value().unwrap_or(&no_review_comments);
        let mut said: Vec<Said<'_>> = comments.iter().map(Said::Comment).collect();
        // A review whose only words are its line comments shows as those.
        said.extend(
            reviews
                .iter()
                .filter(|review| {
                    review.state != ReviewState::Pending
                        && (review.state != ReviewState::Commented
                            || !review.body.trim().is_empty())
                })
                .map(Said::Review),
        );
        for first in review_comments
            .iter()
            .filter(|comment| comment.reply_to.is_none())
        {
            let replies = review_comments
                .iter()
                .filter(|reply| reply.reply_to == Some(first.id))
                .collect();
            said.push(Said::Thread(first, replies));
        }
        said.sort_by_key(Said::at);
        let mut items: Vec<AnyElement> = Vec::with_capacity(said.len());
        // A part that failed to load says so, instead of vanishing.
        for note in [
            read.comments.failed_note(),
            read.reviews.failed_note(),
            read.review_comments.failed_note(),
        ]
        .into_iter()
        .flatten()
        {
            items.push(
                div()
                    .pb(space::s4())
                    .child(ui::note_line(note.clone()))
                    .into_any_element(),
            );
        }
        let mut iter = said.into_iter().peekable();
        while let Some(said) = iter.next() {
            items.push(match said {
                Said::Comment(comment) => tools::comment_event(self, comment, false, cx),
                Said::Review(review) if !review.body.trim().is_empty() => {
                    let (kind, tint, words) = review_face(review.state);
                    timeline_item(
                        glyph_node(kind, tint),
                        comment_card(
                            &review.author,
                            words.to_lowercase(),
                            since(review.submitted_at),
                            Vec::new(),
                            prose(
                                ("review", review.id as usize),
                                review.body.clone(),
                                &self.images(cx),
                            ),
                            None,
                        ),
                        false,
                    )
                }
                Said::Review(first) => {
                    // Wordless reviews in a row with the same verdict (a
                    // stack of approvals) read as one.
                    let mut authors = vec![first.author.clone()];
                    let mut latest = first.submitted_at;
                    while let Some(Said::Review(next)) = iter.next_if(|said| {
                        matches!(said, Said::Review(next)
                            if next.state == first.state && next.body.trim().is_empty())
                    }) {
                        if !authors.contains(&next.author) {
                            authors.push(next.author.clone());
                        }
                        latest = next.submitted_at;
                    }
                    let (kind, tint, words) = review_face(first.state);
                    timeline_item(
                        glyph_node(kind, tint),
                        event_line(authors, words.to_lowercase(), since(latest)),
                        false,
                    )
                }
                Said::Thread(first, replies) => timeline_item(
                    icon_node(Lucide::MessageSquareCode, color::text_secondary()),
                    self.thread_card(read, first, replies, window, cx),
                    false,
                ),
            });
        }
        v_flex()
            .w_full()
            .min_w_0()
            .children(items)
            .into_any_element()
    }
}

/// Something that happened, on one line as tall as its node.
fn event_line(authors: Vec<String>, did: String, ago: String) -> AnyElement {
    let who: SharedString = authors.join(", ").into();
    h_flex()
        .min_h(size::control_sm())
        .min_w_0()
        .flex_wrap()
        .gap(tight::LG)
        .items_center()
        .text_size(text::sm())
        .text_color(color::text_secondary())
        .children(authors.first().map(|author| avatar(author, 18.)))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(color::text())
                .child(who),
        )
        .child(did)
        .child(
            div()
                .flex_shrink_0()
                .text_size(text::xs())
                .text_color(color::text_tertiary())
                .child(ago),
        )
        .into_any_element()
}
