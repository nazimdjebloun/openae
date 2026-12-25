//! One worktree in the Worktrees tab and in its settings page: what it is
//! called, how it stands, who works there, and what can be done with it. They
//! only draw.
//!
//! A row says one thing about how it stands, the one that matters most. What
//! else is known is quieter, under it.

use std::path::PathBuf;
use std::rc::Rc;

use forge::PrState;
use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, FontWeight, Rgba, SharedString, div};

use crate::chat::store::{ChatDoing, FolderChat, FolderChats};
use crate::ui::tokens::worktrees::{CHAT, CHAT_MOST, STATE_DOT};
use crate::ui::{self, Button, InteractionExt as _, chip, color, radius, size, space, text};

/// How many chats a row shows by name.
const NAMED_CHATS: usize = 3;

/// What a row says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub path: PathBuf,
    pub name: SharedString,
    /// The project's own folder.
    pub is_main: bool,
    /// This window shows it.
    pub shown: bool,
    /// The folder is there.
    pub there: bool,
    /// Git was told to keep it.
    pub locked: bool,
    /// openAE made it, and so may remove it.
    pub ours: bool,
    /// Git has let go of it, and its folder was left behind.
    pub leftover: bool,
    /// It goes once no program uses its folder.
    pub leaving: bool,
    pub branch: Option<String>,
    /// Files that aren't committed.
    pub changed: usize,
    /// Commits that are only here: on no remote, nor on the branch it was
    /// made from.
    pub own_commits: usize,
    pub pull: Option<(u64, PrState)>,
    pub size: Option<u64>,
    pub chats: FolderChats,
    /// What openAE does with it right now.
    pub doing: Option<SharedString>,
    /// The repo it is of isn't there, or has forgotten it.
    pub repo_gone: bool,
    /// Why nothing is known of what is in it, when that is so.
    pub unread: Option<&'static str>,
}

/// What a click in a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowAction {
    Open,
    /// Open it in a window of its own.
    OpenWindow,
    /// Turn to one of its chats.
    OpenChat(String),
    /// Show its pull request.
    OpenPull(u64),
    Remove,
    CleanUp,
    /// Have it stay after all.
    Stay,
}

/// Where a worktree stands, which is the group it is listed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Standing {
    /// Something in it waits for the user.
    NeedsYou,
    InProgress,
    /// Nothing would be missed if it went.
    Safe,
}

impl Standing {
    pub const ALL: [Self; 3] = [Self::NeedsYou, Self::InProgress, Self::Safe];

    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::InProgress => "In progress",
            Self::Safe => "Safe to remove",
        }
    }

    pub fn tint(self) -> Rgba {
        match self {
            Self::NeedsYou => color::warning(),
            Self::InProgress => color::accent(),
            Self::Safe => color::success(),
        }
    }
}

impl Line {
    /// Whether nothing would be missed if it went: all of its work is
    /// somewhere else, and nobody works in it.
    pub fn safe(&self) -> bool {
        self.ours
            && self.there
            && !self.locked
            && !self.leftover
            && !self.leaving
            && self.doing.is_none()
            && self.unread.is_none()
            && self.changed == 0
            && (self.merged() || self.own_commits == 0)
            && self.chats.working.is_empty()
            && self.chats.waiting.is_empty()
    }

    fn merged(&self) -> bool {
        matches!(self.pull, Some((_, PrState::Merged)))
    }

    /// The group it is in.
    pub fn standing(&self) -> Standing {
        let broken = !self.there || self.leftover || self.repo_gone;
        if self.doing.is_none() && (broken || !self.chats.waiting.is_empty()) && !self.leaving {
            Standing::NeedsYou
        } else if self.safe() {
            Standing::Safe
        } else {
            Standing::InProgress
        }
    }

    /// The one thing to know about it.
    fn state(&self) -> (SharedString, Rgba) {
        let quiet = color::text_secondary();
        if let Some(doing) = &self.doing {
            return (doing.clone(), color::accent());
        }
        if !self.there {
            return ("Its folder is gone".into(), color::warning());
        }
        if self.leaving {
            return ("Goes once no program uses its folder".into(), quiet);
        }
        if self.leftover {
            return (
                "Git let go of it, but its folder was left behind".into(),
                color::warning(),
            );
        }
        if self.repo_gone {
            return ("Its repository is gone".into(), color::warning());
        }
        if let [kind, more @ ..] = &self.chats.waiting[..] {
            let words = if more.is_empty() {
                format!("{} is waiting for you", kind.label())
            } else {
                format!("{} agents are waiting for you", more.len() + 1)
            };
            return (words.into(), color::warning());
        }
        if let [kind, more @ ..] = &self.chats.working[..] {
            let words = if more.is_empty() {
                format!("{} is working", kind.label())
            } else {
                format!("{} agents are working", more.len() + 1)
            };
            return (words.into(), color::accent());
        }
        if let Some(why) = self.unread {
            return (why.into(), color::text_tertiary());
        }
        let own = (self.own_commits > 0 && !self.is_main && !self.merged())
            .then(|| count(self.own_commits, "commit"));
        if self.changed > 0 {
            let files = count(self.changed, "file");
            let words = match own {
                Some(own) => format!("{files} not committed, {own} only here"),
                None => format!("{files} not committed"),
            };
            return (words.into(), color::warning());
        }
        let words = match (self.pull, own) {
            (Some((_, PrState::Merged)), _) => "Merged, so all of its work is saved".to_owned(),
            (Some((_, PrState::Open)), _) => "In review".to_owned(),
            (_, Some(own)) => format!("{own} only here"),
            (_, None) if self.is_main => "Nothing uncommitted".to_owned(),
            (_, None) => "No work of its own".to_owned(),
        };
        let tint = if self.safe() { color::success() } else { quiet };
        (words.into(), tint)
    }

    /// The branch, unless the folder is named after it.
    fn branch_shown(&self) -> Option<SharedString> {
        let branch = self.branch.as_ref()?;
        (self.is_main || **branch != *self.name).then(|| branch.clone().into())
    }
}

pub(crate) fn count(number: usize, what: &str) -> String {
    let more = if number == 1 { "" } else { "s" };
    format!("{number} {what}{more}")
}

pub(crate) fn disk_size(bytes: u64) -> String {
    const MB: f64 = 1024. * 1024.;
    let size = bytes as f64;
    if size >= 1024. * MB {
        format!("{:.1} GB", size / (1024. * MB))
    } else {
        format!("{:.0} MB", (size / MB).max(1.))
    }
}

type On = Rc<dyn Fn(RowAction, &mut App)>;

/// The card a list of rows is in.
pub fn list_card() -> Div {
    v_flex()
        .w_full()
        .rounded(radius::LG)
        .bg(color::group())
        .border_1()
        .border_color(color::border_subtle())
        .overflow_hidden()
}

/// The words over a card: what its worktrees have in common, how many they
/// are, and what can be done with all of them.
pub fn group_head(label: &'static str, many: usize, tint: Rgba, all: Option<Button>) -> Div {
    h_flex()
        .w_full()
        .min_h(size::control_sm())
        .px(space::s1())
        .gap(space::s2())
        .items_center()
        .child(
            div()
                .text_size(text::sm())
                .font_weight(FontWeight::MEDIUM)
                .child(label),
        )
        .child(ui::count_pill(many, tint))
        .child(div().flex_1())
        .children(all)
}

/// Row `at` of a list. The whole of it opens the folder; what is in it opens
/// itself. `first` keeps its ids apart from those of other lists.
pub fn row(
    first: usize,
    at: usize,
    line: &Line,
    on: impl Fn(RowAction, &mut App) + 'static,
) -> AnyElement {
    let ix = first + at;
    let on: On = Rc::new(on);
    let can_open = line.there && !line.shown && !line.leftover && !line.repo_gone;
    let resting = line.doing.is_none();
    let (state, tint) = line.state();
    let state = h_flex()
        .w_full()
        .min_w_0()
        .gap(space::s2())
        .items_center()
        .text_size(text::sm())
        .child(div().min_w_0().truncate().text_color(tint).child(state))
        .children(
            line.pull
                .map(|(number, state)| pull(ix, number, state, &on)),
        )
        .when(line.locked, |row| {
            row.child(
                Icon::new(IconName::Lock)
                    .size(size::icon_xs())
                    .text_color(color::text_tertiary()),
            )
        });
    let title = h_flex()
        .w_full()
        .min_w_0()
        .gap(space::s2())
        .items_center()
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(line.name.clone()),
        )
        .children(line.branch_shown().map(|branch| {
            h_flex()
                .min_w_0()
                .gap(space::s1())
                .items_center()
                .text_size(text::sm())
                .text_color(color::text_tertiary())
                .child(
                    Icon::new(IconName::GitBranch)
                        .size(size::icon_xs())
                        .flex_shrink_0(),
                )
                .child(div().min_w_0().truncate().child(branch))
        }))
        .when(line.shown, |title| {
            title.child(chip("Open here", color::accent()))
        });
    h_flex()
        .id(("worktree", ix))
        .w_full()
        .min_w_0()
        .px(space::s4())
        .py(space::s3())
        .gap(space::s3())
        .items_start()
        .when(at > 0, |row| {
            row.border_t_1().border_color(color::separator())
        })
        .when(can_open && resting, |row| {
            let on = on.clone();
            row.clickable_row()
                .on_click(move |_, _, cx| on(RowAction::Open, cx))
        })
        .child(
            // As high as the first line, to stand in its middle.
            h_flex().h(size::row_button()).items_center().child(
                div()
                    .size(STATE_DOT)
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(tint),
            ),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(space::s1())
                .child(title.min_h(size::row_button()))
                .child(state)
                .children(chats(ix, &line.chats, &on))
                .child(whereabouts(ix, line)),
        )
        .child(buttons(ix, line, can_open, resting, &on))
        .into_any_element()
}

/// Its pull request, which a click opens.
fn pull(ix: usize, number: u64, state: PrState, on: &On) -> AnyElement {
    let (words, tint) = match state {
        PrState::Open => ("open", color::success()),
        PrState::Merged => ("merged", color::accent()),
        PrState::Closed => ("closed", color::danger()),
    };
    let on = on.clone();
    h_flex()
        .id(("worktree-pull", ix))
        .flex_shrink_0()
        .px(space::s1())
        .gap(space::s1())
        .items_center()
        .rounded(radius::SM)
        .text_color(tint)
        .child(Icon::new(IconName::GitPullRequest).size(size::icon_xs()))
        .child(format!("#{number} {words}"))
        .clickable_row()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            on(RowAction::OpenPull(number), cx);
        })
        .into_any_element()
}

/// The chats that work in it, the ones that matter most by name.
fn chats(ix: usize, chats: &FolderChats, on: &On) -> Option<AnyElement> {
    if chats.chats.is_empty() {
        return None;
    }
    let more = chats.chats.len().saturating_sub(NAMED_CHATS);
    let named = chats
        .chats
        .iter()
        .take(NAMED_CHATS)
        .enumerate()
        .map(|(at, one)| chat(ix, at, one, on));
    let all = h_flex()
        .w_full()
        .min_w_0()
        .py(space::s1())
        .flex_wrap()
        .gap(space::s1())
        .children(named)
        .when(more > 0, |row| {
            row.child(
                div()
                    .px(space::s1())
                    .text_size(text::sm())
                    .text_color(color::text_tertiary())
                    .child(format!("and {more} more")),
            )
        });
    Some(all.into_any_element())
}

fn chat(ix: usize, at: usize, one: &FolderChat, on: &On) -> AnyElement {
    let tint = match one.doing {
        ChatDoing::Waiting => color::warning(),
        ChatDoing::Working => color::accent(),
        ChatDoing::Done => color::success(),
        ChatDoing::Nothing => color::text_tertiary(),
    };
    let (on, id) = (on.clone(), one.id.clone());
    h_flex()
        .id(SharedString::from(format!("worktree-chat-{ix}-{at}")))
        .h(CHAT)
        .max_w(CHAT_MOST)
        .min_w_0()
        .px(space::s2())
        .gap(space::s1())
        .items_center()
        .rounded(radius::MD)
        .border_1()
        .border_color(color::border_subtle())
        .text_size(text::sm())
        .text_color(color::text_secondary())
        .child(
            Icon::new(IconName::MessageSquare)
                .size(size::icon_xs())
                .flex_shrink_0()
                .text_color(tint),
        )
        .child(div().min_w_0().truncate().child(one.title.clone()))
        .clickable_row()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            on(RowAction::OpenChat(id.clone()), cx);
        })
        .into_any_element()
}

/// Where it is and what it takes, for whoever looks for it.
fn whereabouts(ix: usize, line: &Line) -> AnyElement {
    let path = line.path.display().to_string();
    let words = match line.size {
        Some(size) => format!("{} · {path}", disk_size(size)),
        None => path.clone(),
    };
    div()
        .id(("worktree-path", ix))
        .w_full()
        .min_w_0()
        .truncate()
        .text_size(text::xs())
        .text_color(color::text_tertiary())
        .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx))
        .child(words)
        .into_any_element()
}

fn buttons(ix: usize, line: &Line, can_open: bool, resting: bool, on: &On) -> AnyElement {
    let labelled = |id: &'static str, label: &'static str, action: RowAction| {
        let on = on.clone();
        Button::new((id, ix))
            .label(label)
            .secondary()
            .small()
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                on(action.clone(), cx);
            })
    };
    let quiet = |id: &'static str, icon: IconName, tip: &'static str, action: RowAction| {
        let on = on.clone();
        ui::icon_button((id, ix), icon, tip).on_click(move |_, _, cx| {
            cx.stop_propagation();
            on(action.clone(), cx);
        })
    };
    let buttons = h_flex().flex_shrink_0().gap(space::s1()).items_center();
    if !resting {
        return buttons.into_any_element();
    }
    if line.leaving {
        return buttons
            .child(labelled("worktree-stay", "Keep it", RowAction::Stay))
            .into_any_element();
    }
    if line.leftover && line.ours {
        return buttons
            .child(labelled(
                "worktree-remove",
                "Delete folder…",
                RowAction::Remove,
            ))
            .into_any_element();
    }
    buttons
        .when(can_open, |row| {
            row.child(quiet(
                "worktree-window",
                IconName::ExternalLink,
                "Open in a new window",
                RowAction::OpenWindow,
            ))
        })
        .when(line.there && line.ours && !line.repo_gone, |row| {
            row.child(
                quiet(
                    "worktree-remove",
                    IconName::Trash,
                    "Remove…",
                    RowAction::Remove,
                )
                .danger(),
            )
        })
        .when(!line.there && !line.is_main && !line.repo_gone, |row| {
            row.child(labelled("worktree-clean", "Clean up", RowAction::CleanUp))
        })
        .into_any_element()
}
