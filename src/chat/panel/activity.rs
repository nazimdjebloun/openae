//! The activity side panel: the sub-agents, background tasks, dev servers
//! and other processes of this conversation.
//!
//! The transcript lists them where they were started and the agent sidebar
//! under their thread; a click in either opens the panel at that one, and
//! the header's button opens all of them. It slides in beside the chat (see
//! [`ui::side_panel`]) and has two pages: the overview, grouped by what runs
//! and what is over, and one activity in full. What is selected survives
//! live updates because activities are addressed by their stable ids. While
//! it is closed, what runs is also in the [`tray`] above the composer.

mod console;
mod delegated;
mod delegated_question;
mod detail;
mod header;
mod overview;
mod page;
mod steps;
mod tray;

use std::collections::HashSet;

use agent::activity::ActivityInfo;
use gpui_kit::component::notification::Notification;
use gpui_kit::{
    AnimationExt as _, Global, MouseMoveEvent, MouseUpEvent, ScrollHandle, Window, canvas,
    ease_out_quint,
};

use super::*;
use crate::chat::ui::ActivityPage;
use crate::chat::ui::activity::listed_file;
use crate::chat::ui::activity_monitor::now_ms;
use crate::ui::SidePanelState;
use crate::ui::glyph::once;
use crate::ui::tokens;
use overview::Filter;
use page::Page;
use tray::Tray;

pub(in crate::chat::panel) use delegated_question::DelegatedQuestion;

/// The width the panel was last dragged to, for every chat.
struct PanelWidth(Pixels);

impl Global for PanelWidth {}

/// What the panel shows, and where it is.
pub(super) struct ActivityPanel {
    pub(super) side: SidePanelState,
    /// The card above the composer, for when the panel is closed.
    pub(super) tray: Tray,
    /// The activity shown in full, by stable id; none for the overview.
    pub(super) selected: Option<String>,
    /// What it showed when it was closed, while it slides out.
    leaving: Option<String>,
    filter: Filter,
    /// Sections and steps turned from how they start.
    flipped: HashSet<SharedString>,
    /// Where the list of what is over is scrolled to.
    over: ScrollHandle,
    /// How tall the tab is.
    tall: Pixels,
    /// Counts page turns; `forward` says which way the last one went.
    turn: usize,
    forward: bool,
    /// The console of the activity shown, and what it had printed when it
    /// was last drawn. It stays at its end until scrolled away from it.
    console: ScrollHandle,
    printed: Option<(String, usize)>,
}

impl ActivityPanel {
    pub(super) fn new(cx: &App) -> Self {
        let width = cx
            .try_global::<PanelWidth>()
            .map_or_else(size::activity_panel, |width| width.0);
        Self {
            side: SidePanelState::new(width),
            tray: Tray::new(cx),
            selected: None,
            leaving: None,
            filter: Filter::All,
            flipped: HashSet::new(),
            over: ScrollHandle::new(),
            tall: tokens::chat::PANEL_GUESS,
            turn: 0,
            forward: true,
            console: ScrollHandle::new(),
            printed: None,
        }
    }

    fn turn_to(&mut self, selected: Option<String>, forward: bool) {
        if self.selected != selected {
            self.selected = selected;
            self.forward = forward;
            self.turn += 1;
        }
    }

    /// Keeps the console at its end while more is printed, unless the
    /// reader scrolled up in it.
    fn follow_console(&mut self, shown: &ActivityInfo) {
        let now = (shown.id.clone(), shown.output.len());
        if self.printed.as_ref() == Some(&now) {
            return;
        }
        let other = self.printed.as_ref().is_none_or(|(id, _)| *id != now.0);
        let left = self.console.max_offset().y + self.console.offset().y;
        if other || left < tokens::chat::CONSOLE_FOLLOWS {
            self.console.scroll_to_bottom();
        }
        self.printed = Some(now);
    }
}

impl ChatPanel {
    /// Opens the activity panel, at one activity when `select` names one.
    pub(super) fn open_activity_panel(&mut self, select: Option<String>, cx: &mut Context<Self>) {
        self.activity.side.open = true;
        if let Some(id) = select {
            self.activity.turn_to(Some(id), true);
        }
        self.mark_beside(cx);
        cx.notify();
    }

    /// Opens the panel at `page`, turns it there, or closes it when that is
    /// what it shows.
    pub(super) fn toggle_activity_page(&mut self, page: ActivityPage, cx: &mut Context<Self>) {
        if self.activity.side.open && self.activity.selected == page {
            self.close_activity_panel(cx);
        } else {
            if page.is_none() {
                self.activity.turn_to(None, false);
            }
            self.open_activity_panel(page, cx);
        }
    }

    /// Has the transcript mark the row the panel is about.
    fn mark_beside(&self, cx: &mut Context<Self>) {
        let beside = (self.activity.side.open).then(|| self.activity.selected.clone());
        self.transcript
            .update(cx, |transcript, cx| transcript.show_beside(beside, cx));
    }

    /// Opens it at the sub-agent clicked in the agent sidebar, if one was.
    pub(super) fn open_asked_activity(&mut self, cx: &mut Context<Self>) {
        let id = self.conversation_id.clone();
        let asked = self
            .store
            .update(cx, |store, _| store.take_asked_activity(&id));
        if let Some(select) = asked {
            if select.is_none() {
                self.activity.turn_to(None, false);
            }
            self.open_activity_panel(select, cx);
        }
    }

    pub(super) fn close_activity_panel(&mut self, cx: &mut Context<Self>) {
        self.activity.side.close();
        self.activity.leaving = self.activity.selected.take();
        self.mark_beside(cx);
        cx.notify();
        // Once it is out of sight there is nothing left to draw.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ui::SLIDE).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn toggle_activity_panel(&mut self, cx: &mut Context<Self>) {
        if self.activity.side.open {
            self.close_activity_panel(cx);
        } else {
            self.open_activity_panel(None, cx);
        }
    }

    /// Goes from one activity back to all of them.
    fn back_to_activity_overview(&mut self, cx: &mut Context<Self>) {
        self.activity.turn_to(None, false);
        self.mark_beside(cx);
        cx.notify();
    }

    fn flip_section(&mut self, key: impl Into<SharedString>, cx: &mut Context<Self>) {
        let key = key.into();
        if !self.activity.flipped.remove(&key) {
            self.activity.flipped.insert(key);
        }
        cx.notify();
    }

    fn filter_activities(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.activity.filter = filter;
        cx.notify();
    }

    /// Opens the file a step names, beside the chat.
    fn open_named_file(
        &mut self,
        named: String,
        edited: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = self
            .store
            .read(cx)
            .folder_of(&self.conversation_id)
            .to_path_buf();
        let find = cx.background_spawn(async move { listed_file(&root, &named) });
        cx.spawn_in(window, async move |this, cx| {
            let found = find.await;
            this.update_in(cx, |this, window, cx| {
                let Some((path, line)) = found else {
                    window.push_notification(
                        Notification::warning("That file isn't there any more.").autohide(true),
                        cx,
                    );
                    return;
                };
                let conversation_id = this.conversation_id.clone();
                this.store.update(cx, |store, cx| {
                    store.request_open_listed_file(&conversation_id, path, line, edited, cx);
                });
            })
            .ok();
        })
        .detach();
    }

    /// The panel's place at the right of the chat, with what it shows while
    /// there is anything to see of it.
    pub(super) fn activity_panel(
        &mut self,
        snapshot: &PanelSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = self
            .activity
            .side
            .is_drawn()
            .then(|| self.activity_content(snapshot, window, cx));
        let (grab, leave) = (cx.weak_entity(), cx.weak_entity());
        ui::side_panel(
            "activity-panel",
            &self.activity.side,
            content,
            move |x, _, cx| {
                grab.update(cx, |this, cx| {
                    this.activity.side.grab(x);
                    cx.notify();
                })
                .ok();
            },
            move |_, cx| {
                leave
                    .update(cx, |this, cx| this.close_activity_panel(cx))
                    .ok();
            },
        )
    }

    /// Tells the panel how wide the tab is, which decides whether it floats,
    /// and how tall, which limits what is over.
    pub(super) fn activity_room(cx: &mut Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        canvas(
            move |bounds, _, cx| {
                view.update(cx, |this, cx| {
                    let taller = this.activity.tall != bounds.size.height;
                    this.activity.tall = bounds.size.height;
                    if this.activity.side.set_room(bounds.size.width) || taller {
                        cx.notify();
                    }
                })
                .ok();
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    pub(super) fn drag_activity_panel(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.activity.side.drag_to(event.position.x) {
            cx.notify();
        }
    }

    pub(super) fn drop_activity_panel(
        &mut self,
        _: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(width) = self.activity.side.release() {
            cx.set_global(PanelWidth(width));
            cx.notify();
        }
    }

    fn activity_page(&self, cx: &mut Context<Self>) -> Page {
        Page {
            view: cx.weak_entity(),
            now: now_ms(),
            filter: self.activity.filter,
            flipped: self.activity.flipped.clone(),
            over: self.activity.over.clone(),
            root: self
                .store
                .read(cx)
                .folder_of(&self.conversation_id)
                .to_path_buf(),
            tall: self.activity.tall,
            console: self.activity.console.clone(),
        }
    }

    fn activity_content(
        &mut self,
        snapshot: &PanelSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = if self.activity.side.open {
            self.activity.selected.clone()
        } else {
            self.activity.leaving.clone()
        };
        let selected = id
            .as_ref()
            .and_then(|id| snapshot.activities.iter().find(|info| info.id == *id));
        if let Some(info) = selected {
            self.activity.follow_console(info);
        }
        let page = self.activity_page(cx);
        let header = self.activity_header(id.is_some(), selected, snapshot, cx);
        let body = match (selected, id) {
            (Some(info), _) if info.id.starts_with("delegation:") => {
                self.delegated_detail(info, window, cx)
            }
            (Some(info), _) => page.detail(info, window, cx),
            // What was selected is gone: say so, with a way back, instead
            // of silently showing something else.
            (None, Some(_)) => page.missing(),
            (None, None) => page.overview(&snapshot.activities, window, cx),
        };
        let from = if self.activity.forward { 28. } else { -28. };
        v_flex()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .child(header)
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(body)
                    .with_animation(
                        SharedString::from(format!("activity-page-{}", self.activity.turn)),
                        once(260).with_easing(ease_out_quint()),
                        move |page, t| page.left(px(from * (1. - t))).opacity(t),
                    ),
            )
            .into_any_element()
    }
}
