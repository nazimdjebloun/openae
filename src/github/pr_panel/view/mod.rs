//! The pull request tab's face: the sticky header, the tab bar under it,
//! and the body each tab shows — the files changed as cards that open the
//! working tree diff's widget (like a commit's files in History), the
//! conversation with its details beside it, the commits beside a detail of
//! the one selected (like the History tab) and the checks. While a read is
//! out, its section shows skeletons shaped like what will replace them, so
//! nothing moves when it lands.

mod checks;
mod commits;
mod conversation;
mod files;

use forge::{CheckState, PrFile, PrFileStatus, PrState};
use git::git_status::FileStatus;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, div};

use super::{Part, PrTab, PullRequestPanel, Read};
use crate::github::panel::{pr_icon, since};
use crate::github::tools;
use crate::github::widgets::{
    Head, TAB_ICON, TabItem, avatar, bar, check_verdict, copy_pill, fact, merged_tint, plain_pill,
    skeleton_cards, skeleton_comments, skeleton_details, skeleton_page, tab_bar, tab_header,
};
use crate::ui::glyph::{Glyph, resting};
use crate::ui::tokens;
use crate::ui::{self, card_note, color, mark_chip, size, space, tight};

/// How wide a tab's cards grow before they stop, centered.
const CONTENT_WIDTH: f32 = tools::CONVERSATION_WIDTH;
/// The widest a column of diffs gets: code uses the room prose wouldn't.
const DIFF_WIDTH: f32 = 1800.;

/// What the state chip and the closing words call it.
fn state_words(state: PrState, draft: bool) -> &'static str {
    match (state, draft) {
        (PrState::Merged, _) => "Merged",
        (PrState::Closed, _) => "Closed",
        (PrState::Open, true) => "Draft",
        (PrState::Open, false) => "Open",
    }
}

impl PullRequestPanel {
    // The header ---------------------------------------------------------------

    /// The tab's sticky header: the title with its tools, then who wants
    /// what merged where, with what can be done about it. It stays put
    /// while the reads are out and while the body scrolls.
    pub(super) fn header(&self, read: &Read, cx: &mut Context<Self>) -> AnyElement {
        let pull = &read.pull;
        let (icon, tint) = pr_icon(pull);
        let state = mark_chip(
            state_words(pull.state, pull.draft),
            Icon::new(icon).size(size::icon_xs()).text_color(tint),
            tint.into(),
        );
        let may_edit = {
            let store = self.store.read(cx);
            store.can_push() || store.login(cx).as_deref() == Some(pull.author.as_str())
        };
        let mut buttons = Vec::new();
        if may_edit {
            // The form is in the conversation, where the description is.
            buttons.push(tools::edit_button::<Self>(
                pull.title.clone(),
                pull.body.clone().unwrap_or_default(),
                |this| this.tab = PrTab::Conversation,
                cx,
            ));
        }
        let (url, link) = (pull.url.clone(), pull.url.clone());
        buttons.push(
            ui::icon_button("pr-refresh", Lucide::RefreshCw, "Refresh")
                .on_click(cx.listener(|this, _, _, cx| this.restart(cx)))
                .into_any_element(),
        );
        buttons.push(
            ui::copy_button("pr-copy", "Copy link", move |_| link.clone()).into_any_element(),
        );
        buttons.push(
            ui::icon_button("pr-web", Lucide::ExternalLink, "Open on GitHub")
                .on_click(move |_, _, cx| cx.open_url(&url))
                .into_any_element(),
        );
        let who = h_flex()
            .gap(tight::LG)
            .items_center()
            .child(avatar(&pull.author, 18.))
            .child(div().text_color(color::text()).child(pull.author.clone()));
        let branches = h_flex()
            .min_w_0()
            .gap(tight::LG)
            .items_center()
            .child(plain_pill(pull.base.clone()))
            .child(
                Icon::new(Lucide::ArrowLeft)
                    .size(size::icon_xs())
                    .flex_shrink_0()
                    .text_color(color::text_tertiary()),
            )
            .child(copy_pill(
                "pr-head",
                Lucide::GitBranch,
                pull.head.clone(),
                pull.head_branch.clone(),
            ));
        let mut facts = vec![
            who.into_any_element(),
            branches.into_any_element(),
            fact(Lucide::Clock, format!("opened {}", since(pull.created_at))).into_any_element(),
        ];
        if let Some((added, removed)) = pull.additions.zip(pull.deletions) {
            facts.push(
                ui::line_counts("pr-lines", added as usize, removed as usize).into_any_element(),
            );
        }
        tab_header(Head {
            id: "pr",
            state,
            title: pull.title.clone().into(),
            number: format!("#{}", pull.number),
            updating: self.reads.going(),
            tools: buttons,
            facts,
            actions: self.actions(read, cx),
        })
    }

    // The tab bar --------------------------------------------------------------

    /// The whole tab before anything of it is read, in the picked tab's shape.
    pub(super) fn skeleton(&self) -> AnyElement {
        let (width, body) = match self.tab {
            PrTab::Conversation => (
                CONTENT_WIDTH,
                tools::beside(skeleton_details(self.wide), skeleton_comments(3), self.wide),
            ),
            PrTab::Checks => (CONTENT_WIDTH, skeleton_cards(6)),
            PrTab::Files | PrTab::Commits => (DIFF_WIDTH, skeleton_cards(6)),
        };
        skeleton_page(4, width, body)
    }

    /// The tabs under the header: files changed, conversation, commits and
    /// checks, with counts where the reads have them.
    pub(super) fn tab_bar(&self, read: &Read, cx: &mut Context<Self>) -> AnyElement {
        const TABS: [PrTab; 4] = [
            PrTab::Files,
            PrTab::Conversation,
            PrTab::Commits,
            PrTab::Checks,
        ];
        // The checks' tab is the color of how they stand.
        let checks = match read.checks.value().map(|checks| checks.state()) {
            Some(state) if state != CheckState::None => {
                let face = check_verdict(state);
                TabItem::new("pr-tab-checks", "Checks", Lucide::ListChecks, face.tint)
                    .mark(face.mark("pr-tab-checks-mark", TAB_ICON))
            }
            _ => TabItem::new(
                "pr-tab-checks",
                "Checks",
                Lucide::ListChecks,
                color::text_secondary(),
            ),
        };
        let items = vec![
            TabItem::new(
                "pr-tab-files",
                "Files changed",
                Lucide::FileDiff,
                color::warning(),
            )
            .trailing(Some(count_slot(read.files.value().map(Vec::len)))),
            TabItem::new(
                "pr-tab-conversation",
                "Conversation",
                Lucide::MessagesSquare,
                color::info(),
            )
            .trailing(Some(count_slot(conversation_count(read)))),
            TabItem::new(
                "pr-tab-commits",
                "Commits",
                Lucide::GitCommitHorizontal,
                merged_tint(),
            )
            .trailing(Some(count_slot(read.commits.value().map(Vec::len)))),
            checks.trailing(Some(count_slot(read.check_runs.value().map(Vec::len)))),
        ];
        let selected = TABS.iter().position(|tab| *tab == self.tab).unwrap_or(0);
        let this = cx.weak_entity();
        tab_bar(items, selected, false, move |ix, _, cx| {
            this.update(cx, |this, cx| {
                this.tab = TABS[ix];
                cx.notify();
            })
            .ok();
        })
        .compact_below(560.)
        .into_any_element()
    }
}

/// How much was said, for the conversation tab's count: nothing until the
/// comments have landed.
fn conversation_count(read: &Read) -> Option<usize> {
    let comments = read.comments.value()?;
    let review_comments = read.review_comments.value()?;
    Some(
        comments.len()
            + review_comments
                .iter()
                .filter(|comment| comment.reply_to.is_none())
                .count(),
    )
}

/// A tab's count, or a blank of the same size while the read is out, so the
/// label doesn't shift when the count arrives.
fn count_slot(count: Option<usize>) -> AnyElement {
    match count {
        Some(count) => ui::count_pill(count, color::text_tertiary()).into_any_element(),
        None => bar(1., tokens::github::COUNT_HEIGHT)
            .w(tokens::github::COUNT_WIDTH)
            .flex_shrink_0()
            .rounded(tokens::github::COUNT_RADIUS)
            .bg(color::hover())
            .into_any_element(),
    }
}

/// What stands where a part's rows would be: skeletons while it is read,
/// why it failed, or `empty` when there are none.
fn standing_in<T>(
    part: &Part<Vec<T>>,
    skeletons: impl FnOnce() -> AnyElement,
    empty: &'static str,
) -> Option<AnyElement> {
    match part {
        Part::Waiting => Some(skeletons()),
        Part::Failed(note) => Some(
            h_flex()
                .gap(space::s2())
                .justify_center()
                .child(resting(Glyph::Error, 15., color::danger()))
                .child(card_note(note.clone()))
                .into_any_element(),
        ),
        Part::Ready(rows) if rows.is_empty() => Some(card_note(empty)),
        Part::Ready(_) => None,
    }
}

/// A file's change, as the history's file list marks it.
fn file_mark(file: &PrFile) -> (char, FileStatus, &'static str) {
    match file.status {
        PrFileStatus::Added => ('A', FileStatus::Added, "Added"),
        PrFileStatus::Removed => ('D', FileStatus::Deleted, "Deleted"),
        PrFileStatus::Renamed => ('R', FileStatus::Renamed, "Renamed"),
        PrFileStatus::Copied => ('C', FileStatus::Renamed, "Copied"),
        PrFileStatus::Modified | PrFileStatus::Changed => ('M', FileStatus::Modified, "Modified"),
    }
}
