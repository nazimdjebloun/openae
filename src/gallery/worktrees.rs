//! What a chat says about the folder it works in, and every kind of row in
//! the Worktrees tab and its settings page. The buttons do nothing.

use std::rc::Rc;

use forge::PrState;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, SharedString, div, px};
use sessions::{HandoffRecord, HandoffState};

use super::{exhibit, group_label};
use crate::chat::store::{FolderChats, HarnessKind, Making};
use crate::chat::ui::place::{self, OnPlace};
use crate::chat::ui::switching::{self, OnSwitch};
use crate::ui::{color, radius, space};
use crate::when;
use crate::worktrees::overview::{self, OnFolder, OnRow, ProjectLines, Section};
use crate::worktrees::rows::{Line, row};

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
    let on: OnPlace = Rc::new(|_, _| {});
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
            Some(place::making(&Making::Worktree, &on)),
        ),
        ("The setup command runs", Some(place::making(&setup, &on))),
        (
            "Its worktree was removed",
            Some(place::lost("fix-login", true, &on)),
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

fn list() -> Div {
    let lines = [
        Line {
            name: "ADE".into(),
            is_main: true,
            shown: true,
            there: true,
            branch: Some("main".to_owned()),
            chats: FolderChats {
                count: 3,
                working: vec![HarnessKind::Claude],
                waiting: Vec::new(),
            },
            ..Line::default()
        },
        Line {
            name: "fix-login".into(),
            there: true,
            ours: true,
            branch: Some("fix-login".to_owned()),
            changed: 4,
            chats: FolderChats {
                count: 1,
                working: Vec::new(),
                waiting: vec![HarnessKind::Codex],
            },
            ..Line::default()
        },
        Line {
            name: "settings-page".into(),
            there: true,
            ours: true,
            branch: Some("settings-page".to_owned()),
            own_commits: 3,
            pull: Some((12, PrState::Merged)),
            size: Some(6_657_199_309),
            chats: FolderChats {
                count: 2,
                ..FolderChats::default()
            },
            ..Line::default()
        },
        Line {
            name: "docs".into(),
            there: true,
            ours: true,
            branch: Some("docs".to_owned()),
            doing: Some("Running npm install".into()),
            ..Line::default()
        },
        Line {
            name: "agent-experiment".into(),
            there: true,
            locked: true,
            branch: Some("try-something".to_owned()),
            own_commits: 1,
            ..Line::default()
        },
        Line {
            name: "old-test".into(),
            ours: true,
            chats: FolderChats {
                count: 1,
                ..FolderChats::default()
            },
            ..Line::default()
        },
    ];
    v_flex()
        .w(px(LIST))
        .max_w_full()
        .rounded(radius::LG)
        .border_1()
        .border_color(color::border_subtle())
        .children(
            lines
                .iter()
                .enumerate()
                .map(|(ix, line)| row(ix, line, |_, _| {})),
        )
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
