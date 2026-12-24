//! Tabs agents open, move and close, and what they are told about those
//! that are open.
//!
//! The user asked to see something, and stays where they are: a tab is
//! opened and arranged around them without taking the keyboard or the tab
//! they are on. An agent closes only what it opened. Terminals and pages the
//! user doesn't share stay out of what it is told.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use forge::{WebItem, WebLink};
use gpui_kit::component::Placement;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dock::{BasePanelView, DockPlacement, NodeId, PaneNode, PaneRef, PanelId};
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::*;
use gpui_kit::{App, Axis, Entity, Window};
use projects::state::relative_path;

use super::{Pane, Workspace};
use crate::agent_tools::{
    Opening, Place, Placing, PullDraft, RepoAsk, ShownRepo, TabAsk, TabWork, Target,
};
use crate::browser::{self, BrowserPanel};
use crate::chat::{ChatPanel, at_work};
use crate::editor::file_panel::FilePanel;
use crate::git::diff_panel::{DiffPanel, DiffTarget};
use crate::git::history_panel::{HistoryPanel, HistoryScope};
use crate::github::compose_panel::{ComposeKind, ComposePanel};
use crate::github::forge_store::ForgeStore;
use crate::github::issue_panel::IssuePanel;
use crate::github::pr_panel::PullRequestPanel;
use crate::github::run_panel::RunPanel;
use crate::tab::{self, TabKind};
use crate::terminals::{self, TerminalPanel};

/// How many parts agents may split the window into. The user can go on.
const MOST_PANES: usize = 8;

/// How long a tab's name gets in what an agent is told.
const LONGEST_NAME: usize = 120;

/// What agents call the open tabs, and which of them they opened.
#[derive(Default)]
pub(super) struct AgentTabs {
    names: HashMap<PanelId, String>,
    named: usize,
    /// The conversation whose agent opened each.
    opened: HashMap<PanelId, String>,
}

impl Workspace {
    /// Whether the chat works in the folder on show, whose tabs and repo its
    /// agent may ask about. Without an answer it is told that the user looks
    /// at something else.
    fn works_here(&self, chat: &str, cx: &App) -> bool {
        self.chats.read(cx).folder_of(chat) == self.root
    }

    /// Does what an agent asked about the tabs, and answers it.
    pub(super) fn tabs_asked(&mut self, ask: &TabAsk, window: &mut Window, cx: &mut Context<Self>) {
        let chat = &ask.conversation;
        if !self.works_here(chat, cx) {
            return;
        }
        let given = match &ask.work {
            TabWork::Open(opening) => self.open_for_agent(chat, opening, window, cx),
            TabWork::Move { tab, to } => self.move_for_agent(chat, tab, to, window, cx),
            TabWork::Close(tab) => self.close_for_agent(chat, tab, window, cx),
            TabWork::List => Ok(self.tabs_in_words(chat, cx)),
        };
        ask.answer(given);
    }

    /// Says which repo the window shows.
    pub(super) fn repo_asked(&self, ask: &RepoAsk, cx: &App) {
        if !self.works_here(&ask.conversation, cx) {
            return;
        }
        let slot = self.selected_repo();
        ask.answer(ShownRepo {
            folder: slot.root.clone(),
            remote: slot.forge.read(cx).remote().map(|(_, repo)| repo.clone()),
        });
    }

    /// Opens the tabs agents asked for while another folder was on show.
    pub(super) fn open_kept_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let kept = self
            .chats
            .update(cx, |store, _| store.take_kept_tabs(&root));
        for (chat, opening) in kept {
            if let Err(why) = self.open_for_agent(&chat, &opening, window, cx) {
                host::log::warn(
                    "tabs",
                    format!("a tab an agent asked for didn't open: {why}"),
                );
            }
        }
    }

    /// Opens what a link in a chat leads to beside that chat. A repo that
    /// isn't in this project, or that openAE isn't signed in for, opens in
    /// the browser.
    pub(super) fn open_web_link(
        &mut self,
        chat: &str,
        link: &WebLink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let forge = self
            .repos
            .iter()
            .map(|slot| slot.forge.clone())
            .find(|forge| {
                let forge = forge.read(cx);
                forge.forge(cx).is_some()
                    && forge.remote().is_some_and(|(_, repo)| {
                        repo.full_name()
                            .eq_ignore_ascii_case(&link.repo.full_name())
                            && repo.host.eq_ignore_ascii_case(&link.repo.host)
                    })
            });
        let Some(forge) = forge else {
            cx.open_url(&link.url());
            return;
        };
        let target = match link.item {
            WebItem::Pull(number) => Target::Pull(number),
            WebItem::Issue(number) => Target::Issue(number),
            WebItem::Run(id) => Target::Run(id),
        };
        self.open_beside(chat, &target, &forge, window, cx);
    }

    /// Opens a chat that is linked in the chat `from` beside it.
    pub(super) fn open_linked_chat(
        &mut self,
        from: &str,
        conversation: &str,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = Target::Chat {
            conversation: conversation.to_owned(),
            title: title.to_owned(),
        };
        let forge = self.selected_repo().forge.clone();
        self.open_beside(from, &target, &forge, window, cx);
    }

    /// Opens a chat of the project at `root` where that project is on show, or
    /// shows it here first.
    pub(super) fn open_chat_elsewhere(
        &mut self,
        root: &Path,
        conversation: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = self
            .projects
            .read(cx)
            .recent_first()
            .into_iter()
            .find(|project| project.path == root);
        let Some(project) = project else {
            let words = format!(
                "That chat's project isn't in openAE any more: {}",
                root.display()
            );
            window.push_notification(Notification::warning(words).autohide(true), cx);
            return;
        };
        let here = window.window_handle().window_id();
        let elsewhere = crate::windows::window_showing(&project.id, Some(here), cx);
        if let Some(other) = elsewhere
            && let Some(chats) = at_work::store_of(root, cx)
        {
            chats.update(cx, |store, cx| store.open_conversation(conversation, cx));
            crate::windows::focus(other, cx);
            return;
        }
        self.chat_to_open = Some((project.id.clone(), conversation.to_owned()));
        self.open_project(project.id, window, cx);
    }

    fn open_beside(
        &mut self,
        chat: &str,
        target: &Target,
        forge: &Entity<ForgeStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = match self.tab_showing(target, forge, cx) {
            Some(panel) => {
                self.bring_out(panel, chat, window, cx);
                panel
            }
            None => {
                let view = self.panel_for_agent(target, forge, window, cx);
                let beside = self.chat_pane(chat, cx).map(|(_, pane)| pane.node);
                self.put_beside(view, beside, window, cx)
            }
        };
        self.activate(panel, window, cx);
        self.schedule_save(cx);
    }

    fn open_for_agent(
        &mut self,
        chat: &str,
        opening: &Opening,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let to = &opening.to;
        let next_to = self.next_to(chat, to, cx)?;
        let forge = self.selected_repo().forge.clone();
        let shown = self.tab_showing(&opening.target, &forge, cx);
        if let (Some(shown), Target::NewPull(draft)) = (shown, &opening.target) {
            self.refill_form(shown, draft, window, cx)?;
        }
        let panel = match shown {
            Some(panel) => {
                if to.place.is_some() || to.of.is_some() {
                    self.put(panel, chat, next_to, to, window, cx)?;
                } else {
                    self.bring_out(panel, chat, window, cx);
                }
                panel
            }
            None => {
                let view = self.panel_for_agent(&opening.target, &forge, window, cx);
                let panel = view.panel_id(cx);
                let home = Some((chat.to_owned(), Place::Tab));
                self.add_agents_tab(view, home, window, cx);
                self.agent_tabs.opened.insert(panel, chat.to_owned());
                self.put(panel, chat, next_to, to, window, cx)?;
                panel
            }
        };
        self.point_out(panel, &opening.target, window, cx);
        self.schedule_save(cx);
        cx.notify();
        let name = self.tab_words(panel, chat, cx);
        Ok(format!(
            "Open: {name}.\n{}",
            self.whereabouts(panel, chat, to, cx)
        ))
    }

    fn move_for_agent(
        &mut self,
        chat: &str,
        tab: &str,
        to: &Placing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let panel = self.tab_named(tab, chat, cx)?;
        let next_to = self.next_to(chat, to, cx)?;
        self.put(panel, chat, next_to, to, window, cx)?;
        self.schedule_save(cx);
        cx.notify();
        Ok(self.whereabouts(panel, chat, to, cx))
    }

    fn close_for_agent(
        &mut self,
        chat: &str,
        tab: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let panel = self.tab_named(tab, chat, cx)?;
        let view = self.panel(panel, cx).ok_or("That tab is closed already.")?;
        if view.as_any().is::<Entity<TerminalPanel>>() {
            return Err("That is a terminal: close it with terminal_close.".to_owned());
        }
        if view.as_any().is::<Entity<BrowserPanel>>() {
            return Err("That is a page: close it with browser_close.".to_owned());
        }
        if self.agent_tabs.opened.get(&panel).map(String::as_str) != Some(chat) {
            return Err("You didn't open that tab, so it is the user's to close.".to_owned());
        }
        if tab::unsaved(&view, cx).is_some() {
            return Err("Something in it isn't saved, so it is the user's to close.".to_owned());
        }
        if self.active_panel == Some(panel) {
            self.close_now(panel, window, cx);
        } else {
            self.remove_panel(panel, window, cx);
            cx.notify();
        }
        self.agent_tabs.opened.remove(&panel);
        self.agent_tabs.names.remove(&panel);
        Ok("Closed.".to_owned())
    }

    // Where tabs go ----------------------------------------------------------

    /// The tab `to` is meant from, once it is sure there is room.
    fn next_to(&mut self, chat: &str, to: &Placing, cx: &App) -> Result<Option<PanelId>, String> {
        let next_to = to
            .of
            .as_deref()
            .map(|of| self.tab_named(of, chat, cx))
            .transpose()?;
        let splits = next_to.is_some() && to.place != Some(Place::Tab);
        if splits && self.panes(cx).len() >= MOST_PANES {
            return Err(format!(
                "The window is split into {MOST_PANES} parts already. Use \"tab\" to put it \
                 behind that one instead."
            ));
        }
        Ok(next_to)
    }

    fn put(
        &mut self,
        panel: PanelId,
        chat: &str,
        next_to: Option<PanelId>,
        to: &Placing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(anchor) = next_to else {
            let place = to.place.unwrap_or(Place::Beside);
            self.place_tab(panel, chat, place, window, cx);
            return Ok(());
        };
        if anchor == panel {
            return Err("A tab can't be placed from itself: give another in \"of\".".to_owned());
        }
        let (Some(from), Some(at)) = (self.pane_of(panel, cx), self.pane_of(anchor, cx)) else {
            return Err("That tab was closed meanwhile.".to_owned());
        };
        let before = self.shown_tab(cx);
        match to.place.unwrap_or(Place::Below) {
            Place::Tab if from.node == at.node => {}
            Place::Tab => self.move_tab(panel, at.node, false, window, cx),
            Place::Beside => self.split_off(panel, at.node, Placement::Right, window, cx),
            Place::Below if self.is_under(&from, panel, at.node, cx) => {}
            Place::Below => self.split_off(panel, at.node, Placement::Bottom, window, cx),
        }
        // Its old place shows the chat, not whichever tab was next to it.
        if from.displayed() == Some(panel)
            && let Some((chat, pane)) = self.chat_pane(chat, cx)
            && pane.node == from.node
        {
            self.select(chat, window, cx);
        }
        if let Some(before) = before.filter(|before| *before != panel) {
            self.select(before, window, cx);
        }
        Ok(())
    }

    /// Whether `panel` is alone in the pane `from`, right under `node`.
    fn is_under(&self, from: &Pane, panel: PanelId, node: NodeId, cx: &App) -> bool {
        let column = self.column(node, cx);
        let under = column.iter().skip_while(|other| **other != node).nth(1);
        under == Some(&from.node) && from.panels == [panel]
    }

    /// Shows a tab that is open already, where it is. One behind the chat
    /// goes beside it: the user would lose sight of the chat otherwise.
    fn bring_out(
        &mut self,
        panel: PanelId,
        chat: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.pane_of(panel, cx).map(|pane| pane.node);
        let chats = self.chat_pane(chat, cx).map(|(_, pane)| pane.node);
        if chats.is_some() && pane == chats {
            self.place_tab(panel, chat, Place::Beside, window, cx);
            return;
        }
        let before = self.shown_tab(cx);
        self.select(panel, window, cx);
        if let Some(before) = before
            && self.pane_of(before, cx).map(|pane| pane.node) != pane
        {
            self.select(before, window, cx);
        }
    }

    // What tabs show ----------------------------------------------------------

    /// The open tab that shows `target`, on `forge` when that is where it is.
    fn tab_showing(
        &self,
        target: &Target,
        forge: &Entity<ForgeStore>,
        cx: &App,
    ) -> Option<PanelId> {
        let document = |path| self.documents.read(cx).id_for_path(path);
        let of_kind = |kind: TabKind| {
            self.panes(cx)
                .into_iter()
                .flat_map(|pane| pane.panels)
                .find(|panel| self.kind_of_panel(*panel, cx) == Some(kind))
        };
        let history = |wanted: HistoryScope| {
            let slot = match &wanted {
                HistoryScope::File(path) => self.repo_slot(path),
                HistoryScope::Repo => self.selected_repo(),
            };
            self.find_tab(cx, |history: &HistoryPanel| {
                *history.scope() == wanted && *history.repo() == slot.store
            })
        };
        match target {
            Target::File { path, .. } => of_kind(TabKind::File(document(path)?)),
            Target::Diff { path, source } => of_kind(TabKind::Diff(document(path)?, *source)),
            Target::History(_) => history(HistoryScope::Repo),
            Target::FileHistory(path) => history(HistoryScope::File(path.clone())),
            Target::Pull(number) => self.find_tab(cx, |pull: &PullRequestPanel| {
                pull.number() == *number && pull.store() == forge
            }),
            Target::Issue(number) => self.find_tab(cx, |issue: &IssuePanel| {
                issue.number() == *number && issue.store() == forge
            }),
            Target::Run(id) => {
                self.find_tab(cx, |run: &RunPanel| run.id() == *id && run.store() == forge)
            }
            Target::NewPull(draft) => {
                let kind = ComposeKind::PullRequest {
                    head: draft.head.clone(),
                };
                self.find_tab(cx, |form: &ComposePanel| {
                    form.store() == forge && *form.kind() == kind
                })
            }
            Target::Chat { conversation, .. } => self.find_tab(cx, |chat: &ChatPanel| {
                chat.conversation_id() == conversation
            }),
        }
    }

    /// A new tab for `target`.
    fn panel_for_agent(
        &mut self,
        target: &Target,
        forge: &Entity<ForgeStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Arc<dyn BasePanelView> {
        match target {
            Target::File { path, .. } => self.file_panel(path, window, cx),
            Target::Diff { path, source } => {
                self.diff_panel(&DiffTarget::new(path, *source), window, cx)
            }
            Target::History(_) => Arc::new(self.history_panel(HistoryScope::Repo, window, cx)),
            Target::FileHistory(path) => {
                Arc::new(self.history_panel(HistoryScope::File(path.clone()), window, cx))
            }
            Target::Pull(number) => Arc::new(self.pull_request_panel(forge, *number, window, cx)),
            Target::Issue(number) => Arc::new(self.issue_panel(forge, *number, window, cx)),
            Target::Run(id) => Arc::new(self.run_panel(forge, *id, window, cx)),
            Target::NewPull(draft) => {
                let kind = ComposeKind::PullRequest {
                    head: draft.head.clone(),
                };
                Arc::new(self.compose_panel(forge, kind, Some(draft), window, cx))
            }
            Target::Chat {
                conversation,
                title,
            } => Arc::new(self.chat_tab(conversation.clone(), title.clone(), window, cx)),
        }
    }

    fn refill_form(
        &mut self,
        panel: PanelId,
        draft: &PullDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let form = self
            .as_panel::<ComposePanel>(panel, cx)
            .ok_or("The form was closed meanwhile.")?;
        let filled = form.update(cx, |form, cx| form.refill(draft, window, cx));
        filled.then_some(()).ok_or_else(|| {
            "The form for a new pull request is open, and the user has written in it. Ask them \
             before writing over it."
                .to_owned()
        })
    }

    fn as_panel<T: 'static>(&self, panel: PanelId, cx: &App) -> Option<Entity<T>> {
        let panel = self.panel(panel, cx)?;
        panel.as_any().downcast_ref::<Entity<T>>().cloned()
    }

    /// Goes to the part of a tab that was asked for.
    fn point_out(
        &mut self,
        panel: PanelId,
        target: &Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            Target::File { lines, notes, .. } => {
                let Some(file) = self.as_panel::<FilePanel>(panel, cx) else {
                    return;
                };
                file.update(cx, |file, cx| {
                    if !notes.is_empty() {
                        file.set_notes(notes.clone(), cx);
                    } else if let Some((from, to)) = *lines {
                        file.show_lines(from, to, cx);
                    }
                });
            }
            Target::History(Some(commit)) => {
                if let Some(history) = self.as_panel::<HistoryPanel>(panel, cx) {
                    history.update(cx, |history, cx| history.show_commit(*commit, window, cx));
                }
            }
            _ => {}
        }
    }

    // In words ----------------------------------------------------------------

    /// The open tab an agent calls `name`, if it may know of it.
    fn tab_named(&mut self, name: &str, chat: &str, cx: &App) -> Result<PanelId, String> {
        let known = self
            .panes(cx)
            .into_iter()
            .flat_map(|pane| pane.panels)
            .find(|panel| self.agents_name(*panel, chat, cx).as_deref() == Some(name));
        known.ok_or_else(|| {
            let name: String = name.chars().take(20).collect();
            format!("There is no tab \"{name}\" you can use. tab_list says which there are.")
        })
    }

    /// What agents call `panel`. `None` for a terminal or a page the one of
    /// `chat` may not use.
    fn agents_name(&mut self, panel: PanelId, chat: &str, cx: &App) -> Option<String> {
        if let Some(terminal) = self.as_panel::<TerminalPanel>(panel, cx) {
            let terminal = terminal.read(cx).terminal().read(cx);
            return terminals::list::open_to(terminal, chat, cx).then(|| terminal.handle());
        }
        if let Some(page) = self.as_panel::<BrowserPanel>(panel, cx) {
            let page = page.read(cx).page().read(cx);
            return browser::list::open_to(page, chat, cx).then(|| page.handle());
        }
        if let Some(name) = self.agent_tabs.names.get(&panel) {
            return Some(name.clone());
        }
        let view = self.panel(panel, cx)?;
        let view = view.as_any();
        let letter = if view.is::<Entity<FilePanel>>() {
            'f'
        } else if view.is::<Entity<DiffPanel>>() {
            'd'
        } else if view.is::<Entity<ChatPanel>>() {
            'c'
        } else if view.is::<Entity<HistoryPanel>>() {
            'h'
        } else {
            'g'
        };
        self.agent_tabs.named += 1;
        let name = format!("{letter}{}", self.agent_tabs.named);
        self.agent_tabs.names.insert(panel, name.clone());
        Some(name)
    }

    /// A tab in a few words, starting with what agents call it.
    fn tab_words(&mut self, panel: PanelId, chat: &str, cx: &App) -> String {
        let Some(name) = self.agents_name(panel, chat, cx) else {
            let is_terminal = self.as_panel::<TerminalPanel>(panel, cx).is_some();
            let what = if is_terminal { "terminal" } else { "page" };
            return format!("a {what} that isn't shared with you");
        };
        let Some(view) = self.panel(panel, cx) else {
            return name;
        };
        if let Some(other) = self.as_panel::<ChatPanel>(panel, cx) {
            // What other chats are about is not this one's business.
            let mine = other.read(cx).conversation_id() == chat;
            return format!("{name} {}", if mine { "this chat" } else { "another chat" });
        }
        let path = match tab::kind_of(&view, cx) {
            Some(TabKind::File(id) | TabKind::Diff(id, _)) => self.document_path(id, cx),
            _ => None,
        };
        let (label, ..) = tab::face(&view, cx);
        let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
        let label: String = label.chars().take(LONGEST_NAME).collect();
        let what = match path.and_then(|path| relative_path(&self.root, &path)) {
            Some(path) if self.as_panel::<DiffPanel>(panel, cx).is_some() => {
                format!("{label} ({path})")
            }
            Some(path) => path,
            None if self.as_panel::<TerminalPanel>(panel, cx).is_some() => {
                format!("terminal \"{label}\"")
            }
            None if self.as_panel::<BrowserPanel>(panel, cx).is_some() => {
                format!("page \"{label}\"")
            }
            None => label,
        };
        let selected = self
            .as_panel::<FilePanel>(panel, cx)
            .and_then(|file| file.read(cx).selected_lines(cx));
        match selected {
            Some((from, to)) if from == to => format!("{name} {what}, line {from} selected"),
            Some((from, to)) => format!("{name} {what}, lines {from} to {to} selected"),
            None => format!("{name} {what}"),
        }
    }

    /// Where a tab ended up, as the user sees it.
    fn whereabouts(&mut self, panel: PanelId, chat: &str, to: &Placing, cx: &App) -> String {
        let pane = self.pane_of(panel, cx);
        let others: Vec<String> = pane
            .iter()
            .flat_map(|pane| &pane.panels)
            .filter(|other| **other != panel)
            .filter_map(|other| self.agents_name(*other, chat, cx))
            .collect();
        let chats = self.chat_pane(chat, cx).map(|(_, pane)| pane.node);
        let shown = pane.as_ref().and_then(Pane::displayed) == Some(panel);
        if pane.is_some_and(|pane| Some(pane.node) == chats) {
            return "It is in the background, behind this chat.".to_owned();
        }
        let place = match (&to.of, to.place) {
            (Some(of), Some(Place::Tab)) => format!("in the same place as {of}"),
            (Some(of), Some(Place::Beside)) => format!("beside {of}"),
            (Some(of), _) => format!("below {of}"),
            (None, Some(Place::Below)) => "below what is beside this chat".to_owned(),
            (None, Some(Place::Beside)) => "beside this chat".to_owned(),
            (None, _) => "in another part of the window than this chat".to_owned(),
        };
        let mut words = if shown {
            format!("It is {place}, on show.")
        } else {
            format!("It is {place}, behind the tab on show there.")
        };
        if !others.is_empty() {
            let _ = write!(words, " It shares that place with {}.", others.join(", "));
        }
        words
    }

    /// The open tabs as they are arranged.
    fn tabs_in_words(&mut self, chat: &str, cx: &App) -> String {
        let open: Vec<PanelId> = self
            .panes(cx)
            .into_iter()
            .flat_map(|pane| pane.panels)
            .collect();
        self.agent_tabs
            .names
            .retain(|panel, _| open.contains(panel));
        self.agent_tabs
            .opened
            .retain(|panel, _| open.contains(panel));
        if open.is_empty() {
            return "No tabs are open.".to_owned();
        }
        let root = self
            .dock
            .read(cx)
            .layout(DockPlacement::Center)
            .map(|tree| tree.root().clone());
        let mut words = String::new();
        if let Some(root) = root {
            self.arranged(&root, 0, chat, &mut words, cx);
        }
        if let Some(active) = self.shown_tab(cx) {
            let _ = write!(
                words,
                "The user was last in {}.",
                self.tab_words(active, chat, cx)
            );
        }
        words
    }

    fn arranged(
        &mut self,
        node: &PaneNode,
        depth: usize,
        chat: &str,
        words: &mut String,
        cx: &App,
    ) {
        let indent = "  ".repeat(depth);
        match node.kind() {
            PaneRef::Split { axis, children, .. } => {
                let how = match axis {
                    Axis::Horizontal => "Side by side, from the left:",
                    Axis::Vertical => "One above the other, from the top:",
                };
                let _ = writeln!(words, "{indent}{how}");
                for child in children {
                    self.arranged(child, depth + 1, chat, words, cx);
                }
            }
            PaneRef::Tabs { panels, active_ix } => {
                let _ = writeln!(words, "{indent}Tabs in one place:");
                for (ix, panel) in panels.iter().enumerate() {
                    let shown = if ix == active_ix { " (on show)" } else { "" };
                    let tab = self.tab_words(*panel, chat, cx);
                    let _ = writeln!(words, "{indent}  - {tab}{shown}");
                }
            }
        }
    }
}
