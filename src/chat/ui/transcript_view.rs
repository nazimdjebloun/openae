//! The stateful transcript view: a tail-following conversation with
//! expandable activity groups and tool details.
//!
//! Message data stays in [`ChatStore`]; this view only owns presentation
//! state (which groups and tool rows are open, and the scroll position) and
//! derives its rows from the store's [`LiveSession`] whenever the store
//! changes.

mod jump;
mod links;
mod message_rail;
mod rows;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use agent::events::{ErrorCategory, SessionLiveStatus};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::TextSelection;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, DismissEvent, Entity, EventEmitter, Focusable, MouseButton,
    MouseDownEvent, Pixels, Point, Render, ScrollHandle, SharedString, Subscription, Window, div,
    point, px,
};

use self::links::FileLinks;
use self::message_rail::Rail;
use self::rows::RowView;
use crate::agent_tools::TabLink;
use crate::chat::store::{ChatEvent, ChatStore};
use crate::chat::ui::activity::ActivityTool;
use crate::chat::ui::sent;
use crate::chat::ui::transcript::{self, ChatRow, RowMark};
use crate::ui::pictures::is_picture;
use crate::ui::{self, ActionMenu, space};

/// What the transcript asks of the tab around it.
pub enum TranscriptEvent {
    /// Show the activity panel, at one activity when it names one, or close
    /// it when that is what it shows.
    ToggleActivity(Option<String>),
}

/// A page of the activity panel: one activity by its id, or all of them.
pub type ActivityPage = Option<String>;

/// How long a row that just arrived may play its entrance.
const ARRIVING: Duration = Duration::from_millis(600);

/// How long a picture stays on show once the agent has looked at it.
const LOOKING: Duration = Duration::from_secs(4);

/// The times nobody sends along: openAE measures how long a tool call takes
/// from what it sees, so calls from an old session have none.
#[derive(Clone, Default)]
struct Clocks {
    /// Tool calls going on, by key.
    running: HashMap<String, Instant>,
    /// How long calls took that ended while this view was there.
    took: HashMap<String, Duration>,
    /// When those calls ended that looked at pictures, for a moment.
    looked: HashMap<String, Instant>,
    /// Rows that arrived in front of the reader.
    arrived: HashMap<String, Instant>,
    /// The row keys, in order.
    keys: Vec<String>,
}

impl Clocks {
    fn running(&self, tool: &str) -> Option<Duration> {
        self.running.get(tool).map(Instant::elapsed)
    }

    fn took(&self, tool: &str) -> Option<Duration> {
        self.took.get(tool).copied()
    }

    /// The time of a whole group, when every call in it was seen.
    fn total(&self, tools: &[ActivityTool]) -> Option<Duration> {
        tools.iter().map(|tool| self.took(&tool.key)).sum()
    }

    fn key(&self, index: usize) -> &str {
        self.keys.get(index).map_or("", String::as_str)
    }

    fn is_fresh(&self, index: usize) -> bool {
        self.arrived
            .get(self.key(index))
            .is_some_and(|at| at.elapsed() < ARRIVING)
    }

    /// Whether the pictures a call looks at show by themselves: while it
    /// runs, and a moment longer, as most are over before anyone saw them.
    fn shows_pictures(&self, tool: &str) -> bool {
        self.running.contains_key(tool)
            || self
                .looked
                .get(tool)
                .is_some_and(|ended| ended.elapsed() < LOOKING)
    }

    /// Whether they show, or just folded away.
    fn showed_pictures(&self, tool: &str) -> bool {
        self.running.contains_key(tool) || self.looked.contains_key(tool)
    }

    /// Starts and stops the clocks of `rows`' tool calls. Returns whether one
    /// ended that looked at a picture.
    fn follow(&mut self, rows: &[ChatRow]) -> bool {
        self.looked.retain(|_, at| at.elapsed() < LOOKING * 2);
        let mut looked = false;
        let tools = rows.iter().filter_map(|row| match row {
            ChatRow::Activity(group) => Some(&group.tools),
            _ => None,
        });
        for tool in tools.flatten() {
            if tool.state.is_running() {
                self.running
                    .entry(tool.key.clone())
                    .or_insert_with(Instant::now);
            } else if let Some(started) = self.running.remove(&tool.key) {
                self.took.insert(tool.key.clone(), started.elapsed());
                let path = tool.about.as_deref().unwrap_or(&tool.summary);
                if !tool.images.is_empty() || is_picture(Path::new(path.trim())) {
                    self.looked.insert(tool.key.clone(), Instant::now());
                    looked = true;
                }
            }
        }
        looked
    }
}

/// What the reader opened or folded, by row key.
#[derive(Clone, Default)]
struct Opened {
    /// Whether activity groups start unfolded, from settings.
    unfold_steps: bool,
    /// Activity groups and sub-agent blocks the user turned from how they
    /// start: groups as `unfold_steps` says, blocks open while something in
    /// them runs.
    turned_groups: HashSet<String>,
    /// Groups showing every tool row rather than the preview cap.
    show_all_groups: HashSet<String>,
    /// Tool rows whose original output is expanded.
    tools: HashSet<String>,
    /// Error and retry cards whose provider details are expanded.
    errors: HashSet<String>,
}

/// Adds `key` to the set, or takes it out when it is there.
fn flip(set: &mut HashSet<String>, key: &str) {
    if !set.remove(key) {
        set.insert(key.to_owned());
    }
}

pub struct TranscriptView {
    store: Entity<ChatStore>,
    conversation_id: String,
    scroll: ScrollHandle,
    /// A row moved by an anchor that was partway down it: the offset inside
    /// the row is applied on the frame after the scroll lands at its top.
    pending_row_offset: Option<(usize, Pixels)>,
    rows: Rc<Vec<ChatRow>>,
    keys: Vec<String>,
    /// One for each row.
    marks: Vec<RowMark>,
    /// Shared with the rows while they draw, so a frame copies nothing.
    opened: Rc<Opened>,
    /// The files the tool rows name, looked up off the UI thread.
    links: FileLinks,
    clocks: Rc<Clocks>,
    /// What the activity panel beside shows; `None` while it is closed.
    beside: Option<ActivityPage>,
    /// The chats the agent may see, for the chips that name them.
    linked: Rc<HashSet<String>>,
    /// What the other chats named here are called now, by conversation. Their
    /// messages and chips say what they were called then.
    names: Rc<HashMap<String, String>>,
    /// The ones that were looked up, found or not.
    named: HashSet<String>,
    rail: Rail,
    /// Something came in below while the reader was scrolled up.
    unseen: bool,
    /// A sync is already waiting for the end of this round of events.
    sync_due: bool,
    /// A task checking the scroll position while older history loads.
    watching_older: bool,
    /// A row's right-click menu, where it opened, and its dismissal.
    menu: Option<(Point<Pixels>, Entity<ActionMenu>, Subscription)>,
    /// Where smooth wheel scrolling is heading.
    wheel_target: Option<Pixels>,
    /// The task easing toward `wheel_target` while it runs.
    smoothing: Option<gpui_kit::Task<()>>,
    _observe: Subscription,
    _transcript_sub: Subscription,
}

impl EventEmitter<TranscriptEvent> for TranscriptView {}

impl TranscriptView {
    pub fn new(store: Entity<ChatStore>, conversation_id: String, cx: &mut Context<Self>) -> Self {
        let unfold_steps = store.read(cx).unfold_steps();
        let observe = cx.observe(&store, |this, _, cx| {
            this.sync_soon(cx);
        });
        let transcript_sub = cx.subscribe(&store, |this, _, event: &ChatEvent, cx| {
            if let ChatEvent::TranscriptUpdated { conversation_id } = event
                && conversation_id == &this.conversation_id
            {
                this.sync_soon(cx);
            }
        });
        let mut this = Self {
            store,
            conversation_id,
            scroll: ScrollHandle::new(),
            pending_row_offset: None,
            rows: Rc::new(Vec::new()),
            keys: Vec::new(),
            marks: Vec::new(),
            opened: Rc::new(Opened {
                unfold_steps,
                ..Opened::default()
            }),
            links: FileLinks::default(),
            clocks: Rc::default(),
            beside: None,
            linked: Rc::default(),
            names: Rc::default(),
            named: HashSet::new(),
            rail: Rail::default(),
            unseen: false,
            sync_due: false,
            watching_older: false,
            menu: None,
            wheel_target: None,
            smoothing: None,
            _observe: observe,
            _transcript_sub: transcript_sub,
        };
        this.sync(cx);
        this
    }

    /// Whether the viewport is at (or within a pixel of) the end.
    fn at_bottom(&self) -> bool {
        let max = self.scroll.max_offset().y;
        max <= px(0.5) || self.scroll.offset().y <= -max + px(1.)
    }

    /// Whether the reader is away from the end of a transcript that scrolls.
    fn scrolled_up(&self) -> bool {
        self.scroll.max_offset().y > px(0.5) && !self.at_bottom()
    }

    /// The row at the top of the viewport and how far into it the viewport is.
    fn top_row(&self) -> (usize, Pixels) {
        let index = self.scroll.top_item();
        let offset = self
            .scroll
            .bounds_for_item(index)
            .map(|bounds| {
                (self.scroll.bounds().top() - self.scroll.offset().y - bounds.top()).max(px(0.))
            })
            .unwrap_or(px(0.));
        (index, offset)
    }

    /// Marks the row whose page the activity panel shows.
    pub fn show_beside(&mut self, beside: Option<ActivityPage>, cx: &mut Context<Self>) {
        if self.beside != beside {
            self.beside = beside;
            cx.notify();
        }
    }

    /// Syncs once after the running round of events: one change usually
    /// arrives both as a notification and as an event.
    fn sync_soon(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.sync_due, true) {
            return;
        }
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            view.update(cx, |this, cx| {
                this.sync_due = false;
                if this.sync(cx) || this.is_counting() {
                    cx.notify();
                }
            })
            .ok();
        });
    }

    /// Folds or unfolds every group when the setting for it was changed.
    /// Returns whether it was.
    fn follow_folding(&mut self, cx: &mut Context<Self>) -> bool {
        let unfold_steps = self.store.read(cx).unfold_steps();
        if self.opened.unfold_steps == unfold_steps {
            return false;
        }
        let opened = Rc::make_mut(&mut self.opened);
        opened.unfold_steps = unfold_steps;
        opened.turned_groups.clear();
        true
    }

    /// Derives the rows again and tells the scroll view what changed.
    /// Returns whether anything did.
    fn sync(&mut self, cx: &mut Context<Self>) -> bool {
        let refolded = self.follow_folding(cx);
        let rows = {
            let store = self.store.read(cx);
            let mut rows = store
                .live(&self.conversation_id)
                .map(transcript::build_rows)
                .unwrap_or_default();
            // It shows as said from the moment it is sent.
            rows.extend(
                store
                    .going_out(&self.conversation_id, cx)
                    .map(|text| ChatRow::User {
                        text,
                        message: None,
                    }),
            );
            rows
        };
        let store = self.store.read(cx);
        let relinked = store
            .live(&self.conversation_id)
            .is_some_and(|live| live.linked != *self.linked);
        if relinked && let Some(live) = store.live(&self.conversation_id) {
            self.linked = Rc::new(live.linked.clone());
        }
        // One of this project may have been renamed since it was looked up.
        let renamed: Vec<(String, String)> = self
            .named
            .iter()
            .filter_map(|chat| Some((chat.clone(), sessions::short_title(store.title_of(chat)?))))
            .filter(|(chat, title)| self.names.get(chat) != Some(title))
            .collect();
        let relinked = relinked || refolded || !renamed.is_empty();
        if !renamed.is_empty() {
            Rc::make_mut(&mut self.names).extend(renamed);
        }
        // Most rounds are about another chat, or add a few words to the last
        // row: what stayed is only compared, which is far cheaper than
        // reading it all again.
        if rows == *self.rows {
            return relinked;
        }
        let mut said_more = false;
        let marks: Vec<RowMark> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| match self.marks.get(index) {
                Some(mark) if self.rows.get(index) == Some(row) => mark.clone(),
                _ => {
                    said_more |= !matches!(
                        row,
                        ChatRow::Assistant {
                            streaming: true,
                            ..
                        } | ChatRow::Working { .. }
                    );
                    RowMark::new(row)
                }
            })
            .collect();
        let keys = transcript::stable_row_keys(&marks);
        let follow_tail = self.at_bottom();

        let old_len = self.keys.len();
        let new_len = keys.len();
        let shortest = old_len.min(new_len);
        let prefix = (0..shortest)
            .take_while(|&index| self.keys[index] == keys[index])
            .count();
        let suffix = (1..=shortest - prefix)
            .take_while(|&back| self.keys[old_len - back] == keys[new_len - back])
            .count();
        let cut = matches!(self.rows.get(1), Some(ChatRow::Earlier));
        let restructured = keys != self.keys;
        // Keep the reader on the same row when history is added above or a
        // row above them is replaced. Exact layout keeps every height, so
        // only a row that changed place needs to be anchored again.
        let anchor = if follow_tail || !restructured || old_len == 0 {
            None
        } else {
            let (old_top, old_offset) = self.top_row();
            self.keys.get(old_top).and_then(|key| {
                let index = keys.iter().position(|candidate| candidate == key);
                match index {
                    Some(index) if index == old_top && prefix > old_top => None,
                    Some(index) => Some((index, old_offset)),
                    None => (old_top + 1..old_len)
                        .chain((0..old_top).rev())
                        .find_map(|old| {
                            let candidate = &self.keys[old];
                            keys.iter()
                                .position(|new| new == candidate)
                                .map(|index| (index, px(0.)))
                        }),
                }
            })
        };
        if follow_tail {
            self.pending_row_offset = None;
            self.scroll.scroll_to_bottom();
        } else if let Some((index, offset)) = anchor {
            self.scroll.scroll_to_top_of_item(index);
            self.pending_row_offset = (offset > px(0.5)).then_some((index, offset));
        }

        if old_len > 0 && keys.last() != self.keys.last()
            || marks.last().map(|mark| mark.fingerprint)
                != self.marks.last().map(|mark| mark.fingerprint)
        {
            self.unseen = !follow_tail && self.scrolled_up();
        }

        let clocks = Rc::make_mut(&mut self.clocks);
        let looked = clocks.follow(&rows);
        clocks.arrived.retain(|_, at| at.elapsed() < ARRIVING);
        // Rows under ones that were there are new; older history arrives
        // above them, or under the start of a long turn, and a finished reply
        // takes the streaming one's place.
        let older = cut && prefix <= 2 && suffix > 0;
        if prefix > 0 && !older {
            clocks.arrived.extend(
                keys[prefix..new_len - suffix]
                    .iter()
                    .filter(|key| !key.starts_with("assistant:") && !key.starts_with("working:"))
                    .map(|key| (key.clone(), Instant::now())),
            );
        }
        clocks.keys.clone_from(&keys);
        if looked {
            self.fold_pictures_later(cx);
        }

        self.rows = Rc::new(rows);
        self.keys = keys;
        self.marks = marks;
        // A reply is looked through once it is whole.
        if said_more {
            self.look_up_links(cx);
            self.look_up_names(cx);
        }
        true
    }

    /// Draws again once pictures that just showed have to fold away.
    fn fold_pictures_later(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            // A little more than it takes, so that it is over by then.
            let wait = LOOKING + Duration::from_millis(50);
            cx.background_executor().timer(wait).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// Looks up what the other chats named here are called now.
    fn look_up_names(&mut self, cx: &mut Context<Self>) {
        let mut wanted = Vec::new();
        for row in self.rows.iter() {
            match row {
                ChatRow::FromChat { from, .. } => wanted.extend(from.conversation.clone()),
                ChatRow::User { text, .. } => wanted.extend(sent::linked_chats(text)),
                _ => {}
            }
        }
        wanted.retain(|chat| self.named.insert(chat.clone()));
        if wanted.is_empty() {
            return;
        }
        let read = self.store.read(cx).database().ask(move |db| {
            let name = |chat: String| {
                let record = db.conversation(&chat).ok().flatten()?;
                Some((chat, sessions::short_title(&record.title)))
            };
            wanted.into_iter().filter_map(name).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            if let Ok(found) = read.recv().await {
                this.update(cx, |this, cx| {
                    Rc::make_mut(&mut this.names).extend(found);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Whether a row shows a running clock, which has to be drawn again as
    /// it runs.
    fn is_counting(&self) -> bool {
        self.rows.iter().any(|row| match row {
            ChatRow::Activity(group) => group.is_running(),
            ChatRow::Agents(block) => block.working() > 0,
            ChatRow::Working { .. } | ChatRow::Retry { .. } => true,
            _ => false,
        })
    }

    /// Sends the last message once more, after a turn that failed.
    fn try_again(&mut self, cx: &mut Context<Self>) {
        let conversation_id = self.conversation_id.clone();
        self.store.update(cx, |store, cx| {
            store.send_again(&conversation_id, cx);
        });
        self.scroll_to_latest(cx);
    }

    /// Scrolls to the newest row and resumes tail-following.
    pub fn scroll_to_latest(&mut self, cx: &mut Context<Self>) {
        self.unseen = false;
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Scrolls to one transcript row.
    fn jump_to_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(bounds) = self.scroll.bounds_for_item(index) {
            let top = bounds.top() - self.scroll.bounds().top();
            self.scroll.set_offset(point(px(0.), -top));
        } else {
            self.scroll.scroll_to_top_of_item(index);
        }
        cx.notify();
    }

    /// The reader reached or left the scrolled-up state: start watching for
    /// the top edge so older history can load as they scroll.
    fn on_scrolled(&mut self, cx: &mut Context<Self>) {
        if self.scrolled_up() {
            self.ensure_older_watcher(cx);
        }
        cx.notify();
    }

    /// While scrolled away from the tail with older history left, check the
    /// viewport's top edge and load the next page when it reaches the start.
    fn ensure_older_watcher(&mut self, cx: &mut Context<Self>) {
        if self.watching_older {
            return;
        }
        if self.at_bottom()
            || !self
                .store
                .read(cx)
                .has_older_messages(&self.conversation_id)
        {
            return;
        }
        self.watching_older = true;
        let store = self.store.clone();
        let conversation_id = self.conversation_id.clone();
        cx.spawn(async move |this, cx| {
            // Load one page when the reader reaches the top, then wait until
            // they have moved down again before loading another: otherwise a
            // long turn keeps loading page after page under the same spot.
            let mut armed = true;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let Ok(keep) = this.update(cx, |view, cx| {
                    if !view
                        .store
                        .read(cx)
                        .has_older_messages(&view.conversation_id)
                    {
                        return false;
                    }
                    if view.at_bottom() {
                        return false;
                    }
                    let top_px = -view.scroll.offset().y;
                    if top_px > px(4.) {
                        armed = true;
                        return true;
                    }
                    if !armed {
                        return true;
                    }
                    armed = false;
                    let requested = store.update(cx, |store, cx| {
                        store.load_older_messages(&conversation_id, cx)
                    });
                    if !requested {
                        armed = true;
                    }
                    true
                }) else {
                    break;
                };
                if !keep {
                    break;
                }
            }
            let _ = this.update(cx, |view, _| view.watching_older = false);
        })
        .detach();
    }

    fn toggle_group(&mut self, _index: usize, key: &str, cx: &mut Context<Self>) {
        flip(&mut Rc::make_mut(&mut self.opened).turned_groups, key);
        cx.notify();
    }

    /// Folds or unfolds a block of sub-agents.
    fn toggle_block(&mut self, key: &str, cx: &mut Context<Self>) {
        flip(&mut Rc::make_mut(&mut self.opened).turned_groups, key);
        cx.notify();
    }

    fn toggle_show_all(&mut self, _index: usize, key: &str, cx: &mut Context<Self>) {
        flip(&mut Rc::make_mut(&mut self.opened).show_all_groups, key);
        cx.notify();
    }

    fn toggle_tool(&mut self, _index: usize, key: &str, cx: &mut Context<Self>) {
        flip(&mut Rc::make_mut(&mut self.opened).tools, key);
        cx.notify();
    }

    fn toggle_error(&mut self, _index: usize, key: &str, cx: &mut Context<Self>) {
        flip(&mut Rc::make_mut(&mut self.opened).errors, key);
        cx.notify();
    }

    /// Smoothly scrolls by a wheel delta, easing toward a target offset.
    fn wheel_scroll(&mut self, delta: Pixels, cx: &mut Context<Self>) {
        let current = self.wheel_target.unwrap_or(self.scroll.offset().y);
        let max = self.scroll.max_offset().y;
        let target = (current + delta).clamp(-max, px(0.));
        self.wheel_target = Some(target);
        if self.smoothing.is_some() {
            cx.notify();
            return;
        }
        self.smoothing = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep = this
                    .update(cx, |view, cx| {
                        let Some(target) = view.wheel_target else {
                            return false;
                        };
                        let current = view.scroll.offset().y;
                        let diff = target - current;
                        if diff.abs() <= px(0.5) {
                            view.wheel_target = None;
                            view.scroll.set_offset(point(px(0.), target));
                        } else {
                            view.scroll.set_offset(point(px(0.), current + diff * 0.28));
                        }
                        view.on_scrolled(cx);
                        cx.notify();
                        view.wheel_target.is_some()
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
            this.update(cx, |view, _| {
                view.smoothing = None;
                view.wheel_target = None;
            })
            .ok();
        }));
    }

    /// Opens the context menu of a transcript row at `at`.
    fn open_menu(
        &mut self,
        at: Point<Pixels>,
        build: impl FnOnce(ActionMenu) -> ActionMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = window.focused(cx);
        let menu = cx.new(|cx| build(ActionMenu::new(cx)));
        menu.focus_handle(cx).focus(window, cx);
        let closed = cx.subscribe_in(
            &menu,
            window,
            move |this, _, _: &DismissEvent, window, cx| {
                this.menu = None;
                if let Some(before) = &before {
                    before.focus(window, cx);
                }
                cx.notify();
            },
        );
        self.menu = Some((at, menu, closed));
        cx.notify();
    }
}

impl Render for TranscriptView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.rows.is_empty() {
            return v_flex()
                .size_full()
                .child(transcript::empty_chat())
                .into_any_element();
        }

        if let Some((row, offset)) = self.pending_row_offset {
            let (top, top_offset) = self.top_row();
            if top == row && top_offset <= px(1.) {
                self.pending_row_offset = None;
                self.scroll
                    .set_offset(point(px(0.), self.scroll.offset().y - offset));
            }
        }
        if self.at_bottom() {
            self.scroll.scroll_to_bottom();
        } else if self
            .store
            .read(cx)
            .has_older_messages(&self.conversation_id)
        {
            self.ensure_older_watcher(cx);
        }

        let rows = self.rows.clone();
        let view = cx.entity().downgrade();
        let (turn_since, retry_at) = {
            let store = self.store.read(cx);
            let live = store.live(&self.conversation_id);
            let running = live
                .and_then(|live| live.execution.as_ref())
                .filter(|execution| execution.state.is_active());
            let resting = running.is_none()
                && live.is_some_and(|live| matches!(live.status, SessionLiveStatus::Idle))
                && store.last_message(&self.conversation_id).is_some();
            let last_error = || {
                let at = rows.iter().rposition(
                    |row| matches!(row, ChatRow::Error(error) if can_retry(error.category)),
                )?;
                // One the agent went on after has nothing to try again.
                let went_on = rows[at..]
                    .iter()
                    .any(|row| matches!(row, ChatRow::Assistant { .. } | ChatRow::Activity(_)));
                (!went_on).then_some(at)
            };
            (
                running.map(|execution| execution.started_at.unwrap_or(execution.created_at)),
                resting.then(last_error).flatten(),
            )
        };
        let row_view = RowView {
            view,
            root: self.store.read(cx).folder_of(&self.conversation_id).into(),
            opened: self.opened.clone(),
            links: self.links.found(),
            pictures: self.links.pictures(),
            replies: self.links.replies(),
            clocks: self.clocks.clone(),
            beside: self.beside.clone(),
            conversation: self.conversation_id.as_str().into(),
            linked: self.linked.clone(),
            names: self.names.clone(),
            turn_since,
            retry_at,
        };
        let count = rows.len();
        let conversation = self.conversation_id.clone();
        let mut children: Vec<AnyElement> = Vec::with_capacity(count);
        for (index, row) in rows.iter().enumerate() {
            let content = row_view.row(index, row, window, cx);
            let menu_data = match row {
                ChatRow::User { text, message } => Some((text.clone(), *message, false)),
                ChatRow::Assistant {
                    text,
                    message,
                    streaming,
                } => Some((text.clone(), *message, !*streaming)),
                ChatRow::FromChat { text, .. } => Some((text.clone(), None, false)),
                _ => None,
            };
            let content = div()
                .w_full()
                .min_w_0()
                .px(space::s3())
                .when(index + 1 < count, |row| row.pb(space::s8()))
                .child(content)
                .when_some(menu_data, |row, (text, message, can_link)| {
                    let conversation = conversation.clone();
                    row.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let text = text.clone();
                            let selected = {
                                let picked = TextSelection::selected_text(window, cx);
                                let picked = picked.trim();
                                (!picked.is_empty()).then(|| picked.to_owned())
                            };
                            let link = can_link.then_some(message).flatten().map(|message| {
                                TabLink::Chat {
                                    conversation: conversation.clone(),
                                    message: Some(message),
                                }
                            });
                            this.open_menu(
                                event.position,
                                move |menu| {
                                    let text = text.clone();
                                    let mut menu = match selected {
                                        Some(selected) => {
                                            menu.action(Lucide::Copy, "Copy", move |_, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    selected.clone(),
                                                ));
                                            })
                                        }
                                        None => menu.action(
                                            Lucide::Copy,
                                            "Copy message",
                                            move |_, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    text.clone(),
                                                ));
                                            },
                                        ),
                                    };
                                    if let Some(link) = link {
                                        menu = menu.action(
                                            Lucide::Link,
                                            "Copy link to this message for agent",
                                            move |_, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    link.to_string(),
                                                ));
                                            },
                                        );
                                    }
                                    menu
                                },
                                window,
                                cx,
                            );
                        }),
                    )
                });
            children.push(
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .when(index == 0, |row| row.pt(space::s4()))
                    .when(index + 1 == count, |row| row.pb(space::s4()))
                    .child(content)
                    .into_any_element(),
            );
        }
        let scroll = self.scroll.clone();
        let pan_handle = self.scroll.clone();
        let scroller = div()
            .id(SharedString::from(format!(
                "chat-transcript-{}",
                self.conversation_id
            )))
            .absolute()
            .inset_0()
            .overflow_hidden()
            .track_scroll(&scroll)
            .flex()
            .flex_col()
            .on_scroll(
                cx.listener(|this, event: &gpui_kit::ScrollEvent, window, cx| {
                    let delta = event.delta.pixel_delta(window.line_height()).y;
                    if delta == px(0.) {
                        return;
                    }
                    cx.stop_propagation();
                    this.wheel_scroll(delta, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.wheel_target = None;
                    this.smoothing = None;
                    ui::scroll_pan::begin(event, &pan_handle, window);
                }),
            )
            .children(children);

        div()
            .relative()
            .size_full()
            .min_h_0()
            .child(scroller)
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::vertical(&scroll)
                        .viewport_from_layout()
                        .mode(ScrollbarMode::Always),
                ),
            )
            .child(Self::rail_room(cx))
            .child(self.jump_button(cx))
            .children(self.message_rail(cx))
            .children(
                self.menu
                    .as_ref()
                    .map(|(at, menu, _)| ui::menu_at(menu, *at, window)),
            )
            .into_any_element()
    }
}

/// Whether sending the same message again could end differently.
fn can_retry(category: ErrorCategory) -> bool {
    !matches!(
        category,
        ErrorCategory::ContextWindow
            | ErrorCategory::InvalidRequest
            | ErrorCategory::PolicyRefusal
            | ErrorCategory::Billing
    )
}
