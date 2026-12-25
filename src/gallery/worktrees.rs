//! What a chat says about the folder it works in, and every kind of row in
//! the Worktrees tab and its settings page. The buttons do nothing.

use std::rc::Rc;

use forge::PrState;
use git::BranchLeft;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, SharedString, div, px};
use sessions::{HandoffRecord, HandoffState};

use super::{exhibit, group_label};
use crate::chat::store::{ChatDoing, FolderChat, FolderChats, GoOn, HarnessKind, Lost, Making};
use crate::chat::ui::place::{self, OnPlace};
use crate::chat::ui::switching::{self, OnSwitch};
use crate::ui::{color, radius, space};
use crate::when;
use crate::worktrees::overview::{self, OnFolder, OnRow, ProjectLines, Section};
use crate::worktrees::rows::{Line, Standing, group_head, list_card, row};

/// How wide the drawer is in a chat, the tab's list, and the settings page.
const DRAWER: f32 = 748.;
const LIST: f32 = 900.;
const PAGE: f32 = 656.;

pub(super) fn samples() -> Div {
    v_flex()
        .w_full()
        .gap(space::s4())
        .child(exhibit("Over the composer", drawer()))
        .child(exhibit("The Worktrees tab", list()))
        .child(exhibit("Settings → Worktrees", places()))
}

fn drawer() -> Div {
    let on: OnPlace = Rc::new(|_, _, _| {});
    let on_switch: OnSwitch = Rc::new(|_, _| {});
    let setup = Making::Setup {
        checkout: 1,
        command: "npm install".into(),
    };
    let moving = HandoffRecord {
        id: 1,
        conversation_id: "gallery".to_owned(),
        from_provider: HarnessKind::Claude.id().to_owned(),
        to_provider: HarnessKind::Claude.id().to_owned(),
        state: HandoffState::Completed,
        summary: "What was said so far.".to_owned(),
        context_from_seq: 0,
        context_to_seq: 80,
        destination_limit: 64_000,
        error: None,
        delivered_at: None,
        created_at: when::unix_now(),
        completed_at: None,
    };
    let states = [
        (
            "Its worktree is made",
            Some(place::making(&Making::Worktree { slow: true }, &on)),
        ),
        ("The setup command runs", Some(place::making(&setup, &on))),
        ("Its worktree was removed", Some(place::lost(&lost(3), &on))),
        (
            "The same, with its work merged",
            Some(place::lost(&lost(0), &on)),
        ),
        (
            "Going on somewhere else",
            switching::card(&moving, None, false, &on_switch),
        ),
    ];
    v_flex()
        .w_full()
        .gap(space::s6())
        .children(states.into_iter().map(|(name, card)| state(name, card)))
}

/// A chat whose worktree is gone, with this many commits left on its branch.
fn lost(commits: usize) -> Lost {
    let (left, ways) = match commits {
        0 => (BranchLeft::Merged, vec![GoOn::Main, GoOn::New]),
        more => (
            BranchLeft::Ahead(more),
            vec![GoOn::Back, GoOn::Main, GoOn::New],
        ),
    };
    Lost {
        name: "fix-login".into(),
        branch: "fix-login".into(),
        base: Some("main".into()),
        left: Some(left),
        again: false,
        ways,
    }
}

fn state(name: &'static str, card: Option<AnyElement>) -> Div {
    v_flex()
        .w_full()
        .gap(space::s2())
        .child(group_label(name))
        .child(
            div()
                .id(SharedString::from(name))
                .w(px(DRAWER))
                .max_w_full()
                .px(space::s3())
                .py(space::s2())
                .rounded(radius::XL)
                .border_1()
                .border_color(color::border_subtle())
                .bg(color::raised())
                .children(card),
        )
}

fn chat(title: &'static str, doing: ChatDoing) -> FolderChat {
    FolderChat {
        id: title.to_owned(),
        title: title.into(),
        doing,
    }
}

fn list() -> Div {
    let line = |name: &'static str| Line {
        path: format!("C:\\Users\\you\\openAE-worktrees\\ADE\\{name}").into(),
        name: name.into(),
        there: true,
        ours: true,
        branch: Some(name.to_owned()),
        ..Line::default()
    };
    let main = Line {
        path: "D:\\code\\ADE".into(),
        name: "ADE".into(),
        is_main: true,
        shown: true,
        ours: false,
        branch: Some("main".to_owned()),
        chats: FolderChats {
            count: 1,
            working: vec![HarnessKind::Claude],
            waiting: Vec::new(),
            chats: vec![chat("Faster search", ChatDoing::Working)],
        },
        ..line("ADE")
    };
    let lines = [
        Line {
            changed: 4,
            chats: FolderChats {
                count: 4,
                working: Vec::new(),
                waiting: vec![HarnessKind::Codex],
                chats: vec![
                    chat("Fix the login on slow networks", ChatDoing::Waiting),
                    chat("Review the login fix", ChatDoing::Nothing),
                    chat("Write a test for it", ChatDoing::Done),
                    chat("Rename the session table", ChatDoing::Done),
                ],
            },
            ..line("fix-login")
        },
        Line {
            leftover: true,
            branch: None,
            ..line("try-something")
        },
        Line {
            there: false,
            ..line("old-test")
        },
        Line {
            own_commits: 3,
            pull: Some((14, PrState::Open)),
            chats: FolderChats {
                count: 1,
                chats: vec![chat("New settings page", ChatDoing::Nothing)],
                ..FolderChats::default()
            },
            ..line("settings-page")
        },
        Line {
            doing: Some("Running npm install".into()),
            ..line("docs")
        },
        Line {
            leaving: true,
            ..line("icons")
        },
        Line {
            ours: false,
            locked: true,
            own_commits: 1,
            branch: Some("agent/try".to_owned()),
            ..line("agent-experiment")
        },
        Line {
            own_commits: 3,
            pull: Some((12, PrState::Merged)),
            size: Some(6_657_199_309),
            chats: FolderChats {
                count: 1,
                chats: vec![chat("Dark theme", ChatDoing::Done)],
                ..FolderChats::default()
            },
            ..line("dark-theme")
        },
    ];
    let groups = Standing::ALL.into_iter().map(|standing| {
        let of: Vec<&Line> = lines
            .iter()
            .filter(|line| line.standing() == standing)
            .collect();
        let first = 100 * (standing as usize + 1);
        v_flex()
            .w_full()
            .gap(space::s2())
            .child(group_head(
                standing.label(),
                of.len(),
                standing.tint(),
                None,
            ))
            .child(
                list_card().children(
                    of.into_iter()
                        .enumerate()
                        .map(|(at, line)| row(first, at, line, |_, _| {})),
                ),
            )
    });
    v_flex()
        .w(px(LIST))
        .max_w_full()
        .gap(space::s6())
        .child(list_card().child(row(0, 0, &main, |_, _| {})))
        .children(groups)
}

fn places() -> Div {
    let on: OnRow = Rc::new(|_, _, _| {});
    let show: OnFolder = Rc::new(|_, _| {});
    let line = |name: &'static str| Line {
        name: name.into(),
        there: true,
        ours: true,
        branch: Some(name.to_owned()),
        size: Some(3_221_225_472),
        ..Line::default()
    };
    let sections = [
        Section {
            id: 0,
            title: "Current place".into(),
            about: "C:\\Users\\you\\openAE-worktrees".into(),
            size: Some(9_663_676_416),
            note: None,
            projects: vec![
                ProjectLines {
                    name: "website".into(),
                    path: "D:\\code\\website".into(),
                    size: Some(6_442_450_944),
                    lines: vec![
                        line("fix-login"),
                        Line {
                            changed: 2,
                            own_commits: 1,
                            ..line("fix-login-2")
                        },
                    ],
                },
                ProjectLines {
                    name: "website".into(),
                    path: "D:\\clients\\website".into(),
                    size: Some(3_221_225_472),
                    lines: vec![Line {
                        unread: Some("Looking…"),
                        ..line("new-menu")
                    }],
                },
            ],
        },
        Section {
            id: 1,
            title: "Old place".into(),
            about: "E:\\openAE-worktrees".into(),
            size: None,
            note: Some(
                "This folder isn't there right now. It may be on a drive that isn't connected."
                    .into(),
            ),
            projects: vec![ProjectLines {
                name: "game".into(),
                path: "D:\\code\\game".into(),
                size: None,
                lines: vec![Line {
                    there: false,
                    size: None,
                    ..line("faster-start")
                }],
            }],
        },
        Section {
            id: 2,
            title: "Not made by openAE".into(),
            about: "You or an agent did, or openAE can't tell. Removing them is left to you."
                .into(),
            size: Some(3_221_225_472),
            note: None,
            projects: vec![ProjectLines {
                name: "old-site".into(),
                path: "D:\\code\\old-site".into(),
                size: Some(3_221_225_472),
                lines: vec![Line {
                    ours: false,
                    repo_gone: true,
                    ..line("experiment")
                }],
            }],
        },
    ];
    let unknown = [(
        "C:\\Users\\you\\openAE-worktrees\\notes".into(),
        Some(12_582_912),
    )];
    v_flex()
        .w(px(PAGE))
        .max_w_full()
        .gap(space::s6())
        .children(sections.iter().map(|one| overview::section(one, &on)))
        .child(overview::unknown(&unknown, &show))
}
