//! The conversation tab: what was said, from the description on, with the
//! pull request's details beside it, the merge box where it ends, and the
//! reply box pinned under it.

use forge::{CheckState, MergeMethod, PrState, ReviewState, ReviewVerdict};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, FontWeight, Rgba, SharedString, Window, div};

use super::{PullRequestPanel, Read};
use crate::github::panel::{checks_words, since};
use crate::github::pr_panel::discussion::verdicts;
use crate::github::pr_panel::{Part, PrTab};
use crate::github::tools::{self, Meta};
use crate::github::widgets::{
    check_meter, check_verdict, framed, icon_node, merged_tint, page, timeline_item,
};
use crate::github::write;
use crate::ui::glyph::{Glyph, glyph, resting};
use crate::ui::{self, Button, InteractionExt as _, color, radius, size, space, text};

/// Whether it can merge, as GitHub works it out.
struct MergeState {
    glyph: Glyph,
    tint: Rgba,
    title: SharedString,
    detail: Option<SharedString>,
    /// Merging can be asked for.
    can: bool,
}

fn merge_state(read: &Read) -> MergeState {
    let base = &read.pull.base;
    let say = |glyph, tint, title: String, detail: Option<&str>, can| MergeState {
        glyph,
        tint,
        title: title.into(),
        detail: detail.map(|detail| detail.to_owned().into()),
        can,
    };
    let working = || {
        say(
            Glyph::Spin,
            color::text_tertiary(),
            "Checking whether it can merge".into(),
            None,
            false,
        )
    };
    if !read.pull_landed {
        return working();
    }
    let state = read.pull.merge_state.as_deref().unwrap_or("unknown");
    if read.pull.draft {
        return say(
            Glyph::Queued,
            color::text_tertiary(),
            "Still a draft".into(),
            Some("Mark it ready for review to merge it."),
            false,
        );
    }
    match state {
        "clean" | "has_hooks" => say(
            Glyph::Done,
            color::success(),
            "Ready to merge".into(),
            Some("It has no conflicts, and everything required is in."),
            true,
        ),
        "dirty" => say(
            Glyph::Error,
            color::danger(),
            format!("Conflicts with {base}"),
            Some("Resolve them on the branch first."),
            false,
        ),
        "blocked" => say(
            Glyph::Stopped,
            color::warning(),
            "Merging is blocked".into(),
            Some("A required review or check is missing."),
            true,
        ),
        "behind" => say(
            Glyph::Waiting,
            color::warning(),
            format!("Behind {base}"),
            Some("Update the branch to bring in what's new there."),
            true,
        ),
        "unstable" => say(
            Glyph::Error,
            color::warning(),
            "It can merge, but some checks aren't passing".into(),
            None,
            true,
        ),
        // GitHub is still working it out. It can be asked all the same.
        "unknown" => MergeState {
            can: true,
            ..working()
        },
        other => say(
            Glyph::Ask,
            color::warning(),
            format!("GitHub calls it {other}"),
            None,
            true,
        ),
    }
}

/// One line of the merge box: a mark, what it says, and what goes with it.
fn line(
    mark: AnyElement,
    title: impl Into<SharedString>,
    detail: Option<SharedString>,
    end: Option<AnyElement>,
) -> gpui_kit::Div {
    h_flex()
        .w_full()
        .min_w_0()
        .px(space::s3())
        .py(space::s2())
        .gap(space::s3())
        .items_center()
        .text_size(text::sm())
        .child(mark)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color::text())
                        .child(title.into()),
                )
                .children(detail.map(|detail| {
                    div()
                        .text_size(text::xs())
                        .text_color(color::text_secondary())
                        .child(detail)
                })),
        )
        .children(end)
}

impl PullRequestPanel {
    pub(in crate::github::pr_panel) fn conversation(
        &self,
        read: &Read,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pull = &read.pull;
        let no_reviews = Vec::new();
        let meta = Meta {
            labels: pull.labels.clone(),
            assignees: pull.assignees.clone(),
            milestone: pull.milestone.clone(),
            reviewers: Some(pull.reviewers.clone()),
            reviews: verdicts(read.reviews.value().unwrap_or(&no_reviews)),
        };
        let details = tools::details(self, &meta, self.wide, cx);
        let ending = match pull.state {
            PrState::Open => self.merge_box(read, cx),
            PrState::Merged | PrState::Closed => self.ending(read, cx),
        };
        let timeline = v_flex()
            .w_full()
            .min_w_0()
            .child(tools::description(
                self,
                &pull.author,
                pull.body.as_deref(),
                since(pull.created_at),
                false,
                cx,
            ))
            .child(self.timeline(read, window, cx))
            .child(ending)
            .into_any_element();
        let content = tools::beside(details, timeline, self.wide);
        // The timeline scrolls; the reply box stays pinned under it instead
        // of hiding at the end of a long conversation.
        v_flex()
            .size_full()
            .min_w_0()
            .child(page(
                "pr-conversation",
                &self.conversation_scroll,
                tools::CONVERSATION_WIDTH,
                content,
            ))
            .children(self.reply_box(read, cx))
            .into_any_element()
    }

    // The merge box ---------------------------------------------------------

    /// What stands between the pull request and its base, and the way
    /// through for an account that may merge.
    fn merge_box(&self, read: &Read, cx: &mut Context<Self>) -> AnyElement {
        let state = merge_state(read);
        let may_merge = self.store.read(cx).can_push();
        let mark = if state.glyph == Glyph::Spin {
            glyph("pr-merge-mark", state.glyph, 16., state.tint)
        } else {
            resting(state.glyph, 16., state.tint).into_any_element()
        };
        let update =
            (may_merge && read.pull_landed && read.pull.merge_state.as_deref() == Some("behind"))
                .then(|| {
                    Button::new("pr-merge-update")
                        .label("Update branch")
                        .small()
                        .disabled(self.writes.busy())
                        .on_click(cx.listener(|this, _, window, cx| this.update_branch(window, cx)))
                        .into_any_element()
                });
        let ruled = |row: gpui_kit::Div| row.border_t_1().border_color(color::border_subtle());
        let node = match state.can {
            true => icon_node(Lucide::GitMerge, state.tint),
            false => icon_node(Lucide::GitPullRequest, state.tint),
        };
        let content = framed()
            .child(self.review_line(read))
            .children(self.checks_line(read, cx).map(|row| {
                div()
                    .border_t_1()
                    .border_color(color::border_subtle())
                    .child(row)
            }))
            .child(ruled(line(mark, state.title, state.detail, update)))
            .when(may_merge, |card| {
                card.child(
                    ruled(h_flex())
                        .w_full()
                        .px(space::s3())
                        .py(space::s2())
                        .gap(space::s1())
                        .items_center()
                        // The card's own corners: it doesn't round what it holds.
                        .rounded_b(radius::LG)
                        .bg(color::hover())
                        .child(self.merge_button("pr-merge", read, state.can, cx))
                        .child(self.merge_methods(cx)),
                )
            });
        timeline_item(node, content.into_any_element(), true)
    }

    /// Who approved, who wants changes, who is still asked.
    fn review_line(&self, read: &Read) -> gpui_kit::Div {
        let no_reviews = Vec::new();
        let said = verdicts(read.reviews.value().unwrap_or(&no_reviews));
        let who = |state: ReviewState| -> Vec<&str> {
            said.iter()
                .filter(|(_, said)| *said == state)
                .map(|(login, _)| login.as_str())
                .collect()
        };
        let (against, approved) = (
            who(ReviewState::ChangesRequested),
            who(ReviewState::Approved),
        );
        let asked = &read.pull.reviewers;
        let waiting = (!asked.is_empty())
            .then(|| SharedString::from(format!("Waiting for {}", asked.join(", "))));
        let (kind, tint, title, detail) = if matches!(read.reviews, Part::Waiting) {
            (
                Glyph::Queued,
                color::text_tertiary(),
                "Reading the reviews".to_owned(),
                None,
            )
        } else if !against.is_empty() {
            (
                Glyph::Error,
                color::danger(),
                "Changes requested".to_owned(),
                Some(format!("By {}", against.join(", ")).into()),
            )
        } else if !approved.is_empty() {
            (
                Glyph::Done,
                color::success(),
                "Approved".to_owned(),
                Some(format!("By {}", approved.join(", ")).into()),
            )
        } else if waiting.is_some() {
            (
                Glyph::Waiting,
                color::warning(),
                "Review requested".to_owned(),
                waiting,
            )
        } else {
            (
                Glyph::Queued,
                color::text_tertiary(),
                "No reviews yet".to_owned(),
                None,
            )
        };
        line(
            resting(kind, 16., tint).into_any_element(),
            title,
            detail,
            None,
        )
    }

    /// How the checks stand; a click goes to them.
    fn checks_line(&self, read: &Read, cx: &Context<Self>) -> Option<AnyElement> {
        let summary = read.checks.value()?;
        let state = summary.state();
        let title = match state {
            CheckState::None => return None,
            CheckState::Success => "All checks passed",
            CheckState::Pending => "Checks are running",
            CheckState::Failure => "Some checks failed",
        };
        let face = check_verdict(state);
        let row = line(
            face.mark("pr-merge-checks", 16.),
            title,
            Some(checks_words(summary).into()),
            Some(
                Icon::new(Lucide::ChevronRight)
                    .size(size::icon_md())
                    .text_color(color::text_tertiary())
                    .into_any_element(),
            ),
        );
        Some(
            v_flex()
                .id("pr-merge-to-checks")
                .w_full()
                .clickable_row()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tab = PrTab::Checks;
                    cx.notify();
                }))
                .child(row)
                .child(
                    div()
                        .px(space::s3())
                        .pb(space::s3())
                        .child(check_meter("pr-merge-meter", summary)),
                )
                .into_any_element(),
        )
    }

    /// Merges, once confirmed, the way picked beside it.
    pub(in crate::github::pr_panel) fn merge_button(
        &self,
        id: &'static str,
        read: &Read,
        can: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let pull = &read.pull;
        let method = self.merge_method;
        let (label, how) = match method {
            MergeMethod::Merge => ("Merge", "with a merge commit"),
            MergeMethod::Squash => ("Squash and merge", "as one squashed commit"),
            MergeMethod::Rebase => ("Rebase and merge", "by rebasing its commits"),
        };
        let this = cx.weak_entity();
        let (number, head, base) = (pull.number, pull.head.clone(), pull.base.clone());
        Button::new(id)
            .label(label)
            .icon(Lucide::GitMerge)
            // It only stands out when nothing is in the way; past a missing
            // review it can still be asked for, more quietly.
            .when(Self::ready_to_merge(read), Button::primary)
            .small()
            .disabled(!can || self.writes.busy())
            .loading(self.writes.doing("Merging…"))
            .on_click(move |_, window, cx| {
                let this = this.clone();
                ui::confirm(
                    window,
                    cx,
                    format!("Merge pull request #{number}?"),
                    format!("{head} goes into {base} {how}."),
                    "Merge",
                    false,
                    move |window, cx| {
                        this.update(cx, |this, cx| this.merge(window, cx)).ok();
                    },
                );
            })
            .into_any_element()
    }

    /// The merge state allows merging right now, without anything missing.
    pub(in crate::github::pr_panel) fn ready_to_merge(read: &Read) -> bool {
        let state = merge_state(read);
        read.pull.state == PrState::Open && state.can && state.glyph == Glyph::Done
    }

    fn merge_methods(&self, cx: &Context<Self>) -> AnyElement {
        let (method, pick) = (self.merge_method, cx.weak_entity());
        Button::new("pr-merge-method")
            .icon(Lucide::ChevronDown)
            .small()
            .ghost()
            .tooltip("How to merge")
            .dropdown_menu(move |mut menu, _, _| {
                for (choice, words) in [
                    (MergeMethod::Merge, "Create a merge commit"),
                    (MergeMethod::Squash, "Squash and merge"),
                    (MergeMethod::Rebase, "Rebase and merge"),
                ] {
                    let pick = pick.clone();
                    menu = menu.item(
                        PopupMenuItem::new(words)
                            .checked(choice == method)
                            .on_click(move |_, _, cx| {
                                pick.update(cx, |this, cx| {
                                    this.merge_method = choice;
                                    cx.notify();
                                })
                                .ok();
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    /// How it ended, and what is left to tidy.
    fn ending(&self, read: &Read, cx: &mut Context<Self>) -> AnyElement {
        let pull = &read.pull;
        let merged = pull.state == PrState::Merged;
        let (icon, tint, title) = if merged {
            (
                Lucide::GitMerge,
                merged_tint(),
                format!("Merged into {}", pull.base),
            )
        } else {
            (
                Lucide::GitPullRequestClosed,
                color::danger(),
                "Closed without merging".to_owned(),
            )
        };
        let detail = read
            .head_gone
            .then(|| SharedString::from(format!("{} was deleted on GitHub.", pull.head_branch)));
        let row = line(
            resting(if merged { Glyph::Done } else { Glyph::Stopped }, 16., tint)
                .into_any_element(),
            title,
            detail,
            self.delete_branch_button(read, cx),
        );
        timeline_item(
            icon_node(icon, tint),
            framed().child(row).into_any_element(),
            true,
        )
    }

    // The reply box ---------------------------------------------------------

    /// The reply box and what can be done from it, for someone signed in.
    fn reply_box(&self, read: &Read, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pull = &read.pull;
        let store = self.store.read(cx);
        let login = store.login(cx)?;
        let can_push = store.can_push();
        let own = login == pull.author;
        let open = pull.state == PrState::Open;
        let empty = self.reply_text(cx).is_empty();
        let busy = self.writes.busy();
        let mut buttons: Vec<AnyElement> = vec![
            Button::new("pr-comment")
                .label("Comment")
                .primary()
                .small()
                .disabled(busy || empty)
                .loading(self.writes.doing("Commenting…"))
                .on_click(cx.listener(|this, _, window, cx| this.comment(window, cx)))
                .into_any_element(),
        ];
        // GitHub doesn't let an author approve their own pull request.
        if open && !own {
            buttons.push(
                Button::new("pr-approve")
                    .label("Approve")
                    .icon(Lucide::Check)
                    .small()
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.review(ReviewVerdict::Approve, window, cx);
                    }))
                    .into_any_element(),
            );
            buttons.push(
                Button::new("pr-request-changes")
                    .label("Request changes")
                    .small()
                    .disabled(busy || empty)
                    .tooltip("Say what to change in the box first")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.review(ReviewVerdict::RequestChanges, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        buttons.push(div().flex_1().into_any_element());
        if can_push || own {
            match pull.state {
                PrState::Open => {
                    let this = cx.weak_entity();
                    let number = pull.number;
                    buttons.push(
                        Button::new("pr-close")
                            .label("Close pull request")
                            .small()
                            .ghost()
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                let this = this.clone();
                                ui::confirm(
                                    window,
                                    cx,
                                    format!("Close pull request #{number}?"),
                                    "It stays on GitHub and can be reopened.",
                                    "Close",
                                    true,
                                    move |window, cx| {
                                        this.update(cx, |this, cx| {
                                            this.set_open(false, window, cx);
                                        })
                                        .ok();
                                    },
                                );
                            })
                            .into_any_element(),
                    );
                }
                PrState::Closed => buttons.push(
                    Button::new("pr-reopen")
                        .label("Reopen pull request")
                        .small()
                        .disabled(busy)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.set_open(true, window, cx)),
                        )
                        .into_any_element(),
                ),
                PrState::Merged => {}
            }
        }
        Some(tools::pinned(write::composer(&self.reply, buttons)))
    }
}
