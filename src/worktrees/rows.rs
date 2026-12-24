//! One folder in the Worktrees tab: what it is called, what is in it, who
//! works there, and what can be done with it. They only draw.

use std::path::PathBuf;
use std::rc::Rc;

use forge::PrState;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, FontWeight, Rgba, SharedString, div};

use crate::chat::store::FolderChats;
use crate::ui::{Button, chip, color, size, space, text};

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

/// What a row's buttons do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAction {
    Open,
    Remove,
    CleanUp,
}

impl Line {
    /// Whether nothing would be missed if it went: all of its work is
    /// somewhere else, and nobody works in it.
    pub fn safe(&self) -> bool {
        let merged = matches!(self.pull, Some((_, PrState::Merged)));
        self.ours
            && self.there
            && !self.locked
            && self.doing.is_none()
            && self.unread.is_none()
            && self.changed == 0
            && (merged || self.own_commits == 0)
            && self.chats.working.is_empty()
            && self.chats.waiting.is_empty()
    }

    /// What there is to say about it, each in its color.
    fn facts(&self) -> Vec<(String, Rgba)> {
        let quiet = color::text_secondary();
        if let Some(doing) = &self.doing {
            return vec![(doing.to_string(), color::accent())];
        }
        let mut facts = Vec::new();
        if self.is_main {
            facts.push(("project folder".to_owned(), quiet));
        }
        if self.repo_gone {
            facts.push(("its repository is gone".to_owned(), color::warning()));
        } else if let Some(why) = self.unread.filter(|_| self.there) {
            facts.push((why.to_owned(), color::text_tertiary()));
        } else if self.there {
            // Its folder is named after it, unless Git was told otherwise.
            let branch = self
                .branch
                .as_ref()
                .filter(|branch| self.is_main || **branch != *self.name);
            facts.extend(branch.map(|branch| (branch.clone(), quiet)));
            if self.changed > 0 {
                facts.push((count(self.changed, "changed file"), color::warning()));
            }
            if let Some((number, state)) = self.pull {
                let (words, tint) = match state {
                    PrState::Open => ("open", color::success()),
                    PrState::Merged => ("merged", color::accent()),
                    PrState::Closed => ("closed", color::danger()),
                };
                facts.push((format!("PR #{number} {words}"), tint));
            }
            let merged = matches!(self.pull, Some((_, PrState::Merged)));
            if self.own_commits > 0 && !self.is_main && !merged {
                let words = count(self.own_commits, "commit");
                facts.push((format!("{words} only here"), quiet));
            }
            if !self.is_main && self.changed == 0 && self.own_commits == 0 && self.pull.is_none() {
                facts.push(("no changes".to_owned(), quiet));
            }
        } else {
            facts.push(("folder not found".to_owned(), color::warning()));
        }
        if self.chats.count > 0 {
            facts.push((count(self.chats.count, "chat"), quiet));
        }
        for kind in &self.chats.waiting {
            facts.push((
                format!("{} waiting for you", kind.label()),
                color::warning(),
            ));
        }
        for kind in &self.chats.working {
            facts.push((format!("{} working", kind.label()), color::accent()));
        }
        facts.extend(self.size.map(|size| (disk_size(size), quiet)));
        if self.safe() {
            facts.push(("safe to remove".to_owned(), color::success()));
        }
        if self.locked {
            facts.push(("locked".to_owned(), quiet));
        }
        facts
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

/// Row `ix` of the list.
pub fn row(ix: usize, line: &Line, on: impl Fn(RowAction, &mut App) + 'static) -> AnyElement {
    let on = Rc::new(on);
    let button = |id: &'static str, label: &'static str, action: RowAction| {
        let on = on.clone();
        Button::new((id, ix))
            .label(label)
            .small()
            .on_click(move |_, _, cx| on(action, cx))
    };
    let resting = line.doing.is_none() && !line.repo_gone;
    let icon = if line.is_main {
        IconName::Folder
    } else {
        IconName::GitBranch
    };
    let facts = line.facts();
    let last = facts.len().saturating_sub(1);
    let words = h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .text_size(text::sm())
        .children(facts.into_iter().enumerate().map(|(at, (fact, tint))| {
            h_flex()
                .flex_shrink_0()
                .child(div().text_color(tint).child(fact))
                .when(at < last, |fact| {
                    fact.child(
                        div()
                            .px(space::s1())
                            .text_color(color::text_tertiary())
                            .child("·"),
                    )
                })
        }));
    let path = line.path.display().to_string();
    h_flex()
        .id(("worktree", ix))
        .w_full()
        .min_w_0()
        .px(space::s3())
        .py(space::s2())
        .gap(space::s3())
        .items_center()
        .when(ix > 0, |row| {
            row.border_t_1().border_color(color::separator())
        })
        .child(
            Icon::new(icon)
                .size(size::icon())
                .flex_shrink_0()
                .text_color(color::text_secondary()),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .min_w_0()
                        .gap(space::s2())
                        .items_center()
                        .child(
                            div()
                                .id(("worktree-name", ix))
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .tooltip(move |window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new(path.clone())
                                        .build(window, cx)
                                })
                                .child(line.name.clone()),
                        )
                        .when(line.shown, |name| {
                            name.child(chip("Open here", color::accent()))
                        }),
                )
                .child(words),
        )
        .child(
            h_flex()
                .flex_shrink_0()
                .gap(space::s1())
                .when(line.there && !line.shown && resting, |row| {
                    row.child(button("worktree-open", "Open", RowAction::Open).secondary())
                })
                .when(line.there && line.ours && resting, |row| {
                    row.child(button("worktree-remove", "Remove", RowAction::Remove).ghost())
                })
                .when(!line.there && !line.is_main && resting, |row| {
                    row.child(button("worktree-clean", "Clean up", RowAction::CleanUp).secondary())
                }),
        )
        .into_any_element()
}
