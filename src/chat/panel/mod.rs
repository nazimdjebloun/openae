//! A chat tab: one session's conversation. The header names the session and
//! shows its live state and where it works; the transcript replays the
//! history and streams the current turn with compact, expandable activity
//! sections; held permission requests and questions are answered in a drawer
//! that rises out of the composer. Closing the tab keeps the turn running and
//! what was typed; reopening it replays the history from the store.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::ui::Button;
use agent::events::{
    FormValue, HeldRequest, ModelRef, PermissionDecision, PermissionRequest, Question,
    QuestionField, SessionLiveStatus, Usage,
};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::dock::{BasePanel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::input::{InputEvent, InputState, Paste, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, EventEmitter, ExternalPaths, FocusHandle, Focusable,
    FontWeight, MouseButton, PathPromptOptions, Pixels, Rgba, ScrollHandle, SharedString,
    Subscription, TestSupportExt as _, div, px, relative,
};
use sessions::{ExecutionRecord, ExecutionState, HandoffRecord, HandoffState};

use crate::agent_tools::TabLink;
use crate::chat::drafts::{self, Draft, Edited};
use crate::chat::store::{
    ChatEvent, ChatStore, DelegationSummary, FiledAs, HarnessKind, LiveSession, Standing, Watched,
};
use crate::chat::ui::brand::{Harness, display_model_name};
use crate::chat::ui::{
    self as chat_ui, COLUMN_WIDTH, HarnessPicker, ModePicker, TranscriptEvent, TranscriptView,
};
use crate::tab::{TabActivated, TabPanel};
use crate::ui::glyph::{Glyph, glyph, ongoing, resting};
use crate::ui::{self, color, radius, size, space, text};
use crate::when;
use host::log::LogErr as _;

mod activity;
mod answer;
mod banners;
mod compose;
mod drawer;
mod header;
mod held;
mod paste;
mod permission;
pub(crate) mod tab_mark;
#[cfg(test)]
mod tests;
mod usage;
mod waiting;

use activity::{ActivityPanel, DelegatedQuestion};
use answer::question_card;
pub(super) use compose::Attached;
use compose::destination_label;
use drawer::Drawer;
use held::{Answered, card_answers, card_heading, held};
pub(super) use paste::settle;
use permission::permission_card;
use tab_mark::{TabMark, limited};
use usage::{format_usage, usage_tooltip};
use waiting::HeldMessage;

/// The small, owned slice of the session the tab's chrome needs each frame.
/// Keeping entries out of it avoids cloning the whole transcript on every
/// streaming delta; the transcript view reads the store directly.
struct PanelSnapshot {
    harness: HarnessKind,
    title: String,
    status: SessionLiveStatus,
    usage: Usage,
    /// The request in front of the user, and how many wait in total.
    held: Option<HeldRequest>,
    held_count: usize,
    /// A delegated child waiting for the user, with its child and title.
    delegated_held: Option<(String, String, HeldRequest)>,
    activities: Arc<Vec<agent::activity::ActivityInfo>>,
    /// Delegated sub-agents, for the header and tray status.
    delegated: DelegationSummary,
    has_conversation: bool,
    execution: Option<ExecutionRecord>,
    handoff: Option<HandoffRecord>,
    /// The agent being left, while it writes a summary for the next one.
    summary_writer: Option<HarnessKind>,
    pending_provider: Option<HarnessKind>,
    pending_model: Option<ModelRef>,
    /// How the user put it away, if they did.
    filed: Option<FiledAs>,
    /// Its message was sent and has not gone out yet.
    going_out: bool,
    /// No model has been picked yet, so the chat can't send.
    needs_model: bool,
}

/// Files and folders one message can carry.
const MAX_ATTACHMENTS: usize = 20;

/// A chat tab, bound to one stable openAE conversation id. Switching the
/// conversation's provider keeps the same tab and conversation id.
pub struct ChatPanel {
    store: Entity<ChatStore>,
    conversation_id: String,
    title: SharedString,
    input: Entity<TextareaState>,
    /// The harness/model/effort pill's popup, bound to this session.
    picker: Entity<HarnessPicker>,
    /// The mode pill's popup.
    mode_picker: Entity<ModePicker>,
    /// The separate permission pill's popup, for providers with two axes.
    permission_picker: Entity<ModePicker>,
    /// Files/folders queued to ride along with the next message.
    attachments: Vec<Attached>,
    /// The message goes out once its pasted pictures are written.
    send_when_saved: bool,
    /// The stateful transcript: grouping, expansions, scroller.
    transcript: Entity<TranscriptView>,
    /// The question the answer sheet is built for, so a new question
    /// resets it.
    question_id: Option<String>,
    /// A text input per text field of the current question.
    question_inputs: Vec<(String, Entity<InputState>)>,
    /// The current question's toggled answers, keyed by field key.
    answers: BTreeMap<String, FormValue>,
    /// Where a long question's fields are scrolled.
    question_scroll: ScrollHandle,
    /// The message in the composer was sent while it couldn't go out.
    held_message: Option<HeldMessage>,
    /// Whether the failed handoff banner shows the provider's raw error.
    handoff_error_expanded: bool,
    /// The side panel of what this conversation has running.
    activity: ActivityPanel,
    /// Transcript views of delegated children, made when first shown in the
    /// side panel and kept while the parent tab lives.
    delegated_views: HashMap<String, Entity<TranscriptView>>,
    /// Answer sheets of delegated children's structured questions.
    delegated_questions: HashMap<String, Entity<DelegatedQuestion>>,
    /// The answer just given to a held request, and how many were.
    answered: Option<Answered>,
    answer_turn: usize,
    /// The tab has been drawn at least once.
    shown: bool,
    /// The conversation was put away: what is typed here is no draft any
    /// more.
    put_away: bool,
    /// Another tab takes over, so its session stays.
    goes_along: bool,
    /// Keeps the conversation loaded.
    _watched: Arc<Watched>,
    /// The composer's focus handle: focusing the tab focuses the composer.
    focus: FocusHandle,
    _input_sub: Subscription,
    _store_sub: Subscription,
    _focus_in: Subscription,
}

impl EventEmitter<TabActivated> for ChatPanel {}
impl EventEmitter<PanelEvent> for ChatPanel {}

impl Focusable for ChatPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ChatPanel {
    pub fn new(
        store: Entity<ChatStore>,
        conversation_id: String,
        title: SharedString,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let watched = store.update(cx, |store, _| store.watch(&conversation_id));
        let draft = drafts::get(&conversation_id, cx)
            .cloned()
            .unwrap_or_default();
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .submit_on_enter(true)
                .placeholder("Ask anything…");
            if !draft.text.is_empty() {
                input.set_value(draft.text.clone(), window, cx);
            }
            input
        });
        let focus = input.read(cx).focus_handle(cx);
        // The harness/model/effort popup, opened from the composer's pill.
        // It talks to the store directly and hands focus back to the input.
        let picker = cx.new(|cx| {
            HarnessPicker::new(
                store.clone(),
                conversation_id.clone(),
                Some(focus.clone()),
                Some(input.clone()),
                window,
                cx,
            )
        });
        let mode_picker =
            cx.new(|cx| ModePicker::new(store.clone(), conversation_id.clone(), input.clone(), cx));
        let permission_picker = cx.new(|cx| {
            ModePicker::permission(store.clone(), conversation_id.clone(), input.clone(), cx)
        });
        let transcript =
            cx.new(|cx| TranscriptView::new(store.clone(), conversation_id.clone(), cx));
        cx.subscribe(&transcript, |this, _, event, cx| match event {
            TranscriptEvent::ToggleActivity(page) => this.toggle_activity_page(page.clone(), cx),
        })
        .detach();
        // The composer says what the mode being looked at means.
        cx.observe(&mode_picker, |_, _, cx| cx.notify()).detach();
        cx.observe(&permission_picker, |_, _, cx| cx.notify())
            .detach();
        let send_conversation = conversation_id.clone();
        let input_sub = cx.subscribe_in(
            &input,
            window,
            move |this, _, event: &InputEvent, window, cx| match event {
                // Plain Enter and Ctrl/Cmd+Enter send; Shift+Enter inserts a
                // newline (the textarea still emits PressEnter for it, so the
                // shift flag is what keeps it in the composer).
                InputEvent::PressEnter { shift: false, .. } => {
                    this.submit(&send_conversation, window, cx);
                }
                InputEvent::Change => {
                    this.message_edited(cx);
                    if !this.input.read(cx).value().is_empty() {
                        this.store.update(cx, |store, cx| {
                            store.warm_session(&this.conversation_id, cx);
                        });
                    }
                    this.keep_draft(cx);
                    cx.notify();
                }
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
                InputEvent::PressEnter { .. } => {}
            },
        );
        // The store drives everything the panel shows.
        cx.observe_in(&store, window, |this, _, window, cx| {
            this.follow_held_message(window, cx);
            cx.notify();
        })
        .detach();
        // A failed send hands its text back to this composer, unless
        // the user has already typed something new in the meantime.
        let restore_conversation = conversation_id.clone();
        let store_sub = cx.subscribe_in(&store, window, move |this, _, event, window, cx| {
            if let ChatEvent::SendFailed {
                conversation_id,
                text,
            } = event
                && conversation_id == &restore_conversation
            {
                let text = drafts::before(text, &this.input.read(cx).value());
                this.input
                    .update(cx, |input, cx| input.set_value(text, window, cx));
            }
            // A sub-agent of this conversation was clicked in the sidebar.
            if let ChatEvent::ShowActivity { conversation_id } = event
                && *conversation_id == this.conversation_id
            {
                this.open_asked_activity(cx);
            }
        });
        // The click that opened this tab may have asked for one as well.
        cx.defer_in(window, |this, window, cx| {
            this.open_asked_activity(cx);
            this.read_kept_attachments(window, cx);
        });
        // Focus entering the tab marks it active, like every other panel,
        // and acknowledges a finished turn's done check.
        let ack_store = store.clone();
        let ack_id = conversation_id.clone();
        let focus_in = cx.on_focus_in(&focus, window, move |_, _, cx| {
            ack_store.update(cx, |store, cx| {
                store.acknowledge_completion(&ack_id, cx);
            });
            cx.emit(TabActivated);
        });
        Self {
            store,
            conversation_id,
            title,
            input,
            picker,
            mode_picker,
            permission_picker,
            attachments: draft.attachments,
            send_when_saved: false,
            transcript,
            question_id: None,
            question_inputs: Vec::new(),
            answers: BTreeMap::new(),
            question_scroll: ScrollHandle::new(),
            held_message: None,
            handoff_error_expanded: false,
            activity: ActivityPanel::new(cx),
            delegated_views: HashMap::new(),
            delegated_questions: HashMap::new(),
            answered: None,
            answer_turn: 0,
            shown: false,
            put_away: false,
            goes_along: false,
            _watched: watched,
            focus,
            _input_sub: input_sub,
            _store_sub: store_sub,
            _focus_in: focus_in,
        }
    }

    /// Sends the composer's text, if any, and clears it only when the store
    /// accepted the send. Blocked sends (a handoff preparing, a running turn
    /// that takes no messages) keep the draft in the input.
    fn submit(
        &mut self,
        conversation_id: &str,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.input.read(cx).value().trim().to_string();
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        if self.saving() {
            self.send_when_saved = true;
            return;
        }
        // Kept in the composer: Enter sends it once a model is picked.
        if self.store.read(cx).needs_model(conversation_id) {
            self.picker
                .update(cx, |picker, cx| picker.open_to_send(window, cx));
            return;
        }
        let store = self.store.read(cx);
        if !store.steers(conversation_id) && store.send_blocked(conversation_id).is_some() {
            self.hold_message(cx);
            return;
        }
        self.held_message = None;
        if !self.tabs_still_open(window, cx) {
            return;
        }
        // Attachments ride along as paths in the prompt: the agent runs
        // locally in this project, so absolute paths (and a folder's
        // listing) are something it can open or read. Tabs go by the names
        // its tools have for them.
        let lines = |which: fn(&Attached) -> bool| -> Vec<&str> {
            let attached = self.attachments.iter();
            attached
                .filter(|attached| which(attached))
                .map(|attached| attached.line.as_str())
                .collect()
        };
        let files = lines(|attached| attached.tab.is_none());
        let tabs = lines(|attached| attached.tab.is_some() && attached.chat_link().is_none());
        let chats = lines(|attached| attached.chat_link().is_some());
        let prompt = chat_ui::sent::with_lists(&text, &files, &tabs, &chats);
        let accepted = self
            .store
            .update(cx, |store, cx| store.send(conversation_id, prompt, cx));
        if !accepted {
            return;
        }
        self.give_tabs(cx);
        self.attachments.clear();
        self.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.keep_draft(cx);
        self.transcript
            .update(cx, |view, cx| view.scroll_to_latest(cx));
    }

    /// Whether the tabs that would go out are open. One that was closed
    /// leaves the message, and the user sees that before it is sent.
    fn tabs_still_open(&mut self, window: &mut gpui_kit::Window, cx: &mut Context<Self>) -> bool {
        let root = self
            .store
            .read(cx)
            .folder_of(&self.conversation_id)
            .to_path_buf();
        let mut closed = Vec::new();
        self.attachments.retain_mut(|attached| {
            let Some(tab) = attached
                .tab
                .as_ref()
                .filter(|_| attached.chat_link().is_none())
            else {
                return true;
            };
            let now = Attached::tab(tab.clone(), &root, cx);
            if now.is_none() {
                closed.push(attached.chip.name.clone());
            }
            // It may show something else by now.
            now.map(|now| *attached = now).is_some()
        });
        if closed.is_empty() {
            return true;
        }
        self.keep_draft(cx);
        cx.notify();
        let words = format!(
            "{} was closed, so it was taken out of your message. Send it again if that's fine.",
            closed.join(", ")
        );
        window.push_notification(Notification::warning(words).autohide(true), cx);
        false
    }

    /// Lets this chat's agent use the tabs that were just sent to it, and see
    /// the chats.
    fn give_tabs(&self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let root = store.folder_of(&self.conversation_id).to_path_buf();
        let chat = store
            .live(&self.conversation_id)
            .map_or_else(|| self.title.clone(), |live| live.title.clone().into());
        for tab in self
            .attachments
            .iter()
            .filter_map(|attached| attached.tab.as_ref())
        {
            tab.give(&root, &self.conversation_id, &chat, cx);
        }
        let linked: Vec<String> = self
            .attachments
            .iter()
            .filter_map(|attached| match &attached.tab {
                Some(TabLink::Chat { conversation, .. }) => Some(conversation.clone()),
                _ => None,
            })
            .collect();
        self.store.update(cx, |store, cx| {
            for linked in linked {
                store.link_chat(&self.conversation_id, &linked, cx);
            }
        });
    }

    /// Puts what `links` name in the message being written: files as files,
    /// and open tabs for its agent to use once it is sent.
    pub(crate) fn add_links(
        &mut self,
        links: Vec<TabLink>,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let root = self
            .store
            .read(cx)
            .folder_of(&self.conversation_id)
            .to_path_buf();
        let mut files = Vec::new();
        let mut chats = Vec::new();
        let mut missing = false;
        for link in links {
            if let TabLink::File(path) = link {
                files.push(path);
                continue;
            }
            if let TabLink::Chat { conversation, .. } = &link {
                if *conversation == self.conversation_id {
                    let words = "That's a link to this chat. Paste it in another one.";
                    window.push_notification(Notification::warning(words).autohide(true), cx);
                } else {
                    chats.push(link);
                }
                continue;
            }
            let Some(attached) = Attached::tab(link, &root, cx) else {
                missing = true;
                continue;
            };
            let there = |other: &Attached| other.chip.path == attached.chip.path;
            if self.attachments.len() < MAX_ATTACHMENTS && !self.attachments.iter().any(there) {
                self.attachments.push(attached);
            }
        }
        self.add_attachments(files, cx);
        self.look_up_chats(chats, window, cx);
        self.keep_draft(cx);
        cx.notify();
        if missing {
            let words = "That tab was closed, or belongs to another project.";
            window.push_notification(Notification::warning(words).autohide(true), cx);
        }
    }

    /// Reads what the chats `links` name are, and puts them in the message, or
    /// in the place of one that is there. One that is gone is left out.
    fn look_up_chats(
        &mut self,
        links: Vec<TabLink>,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        if links.is_empty() {
            return;
        }
        let store = self.store.read(cx);
        let root = store.root().to_path_buf();
        let read = store.database().ask(move |db| {
            let read = |link: TabLink| {
                let TabLink::Chat { conversation, .. } = &link else {
                    return (link, None);
                };
                let record = db
                    .conversation(conversation)
                    .log_err("chat", "look up a linked chat")
                    .flatten()
                    .filter(|record| record.deleted_at.is_none());
                let attached = record.map(|record| Attached::chat(link.clone(), &record, &root));
                (link, attached)
            };
            links.into_iter().map(read).collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(read) = read.recv().await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                let mut gone = false;
                for (link, attached) in read {
                    let path = std::path::PathBuf::from(link.to_string());
                    let at = this.attachments.iter().position(|a| a.chip.path == path);
                    match (attached, at) {
                        (Some(attached), Some(at)) => this.attachments[at] = attached,
                        (Some(attached), None) if this.attachments.len() < MAX_ATTACHMENTS => {
                            this.attachments.push(attached);
                        }
                        (Some(_), None) => {}
                        (None, at) => {
                            gone = true;
                            at.map(|at| this.attachments.remove(at));
                        }
                    }
                }
                this.keep_draft(cx);
                cx.notify();
                if gone {
                    let words = "That chat was deleted, or is in the Trash.";
                    window.push_notification(Notification::warning(words).autohide(true), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Asks for files and folders to attach to the next message.
    fn attach_files(&mut self, window: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("Attach files or folders".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update_in(cx, |this, _, cx| this.add_attachments(paths, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Remembers what the composer holds, for when the tab is opened again.
    fn keep_draft(&self, cx: &mut Context<Self>) {
        if self.put_away {
            return;
        }
        let draft = Draft {
            text: self.input.read(cx).value().to_string(),
            attachments: self.attachments.clone(),
        };
        let db = self.store.read(cx).database();
        let edited = drafts::keep(&self.conversation_id, draft, &db, cx);
        if edited != Edited::Inside {
            self.store.update(cx, |store, cx| {
                store.draft_edited(&self.conversation_id, edited, cx);
            });
        }
    }

    /// Queues paths as attachments (picker and drag-and-drop share this).
    /// Their sizes, and what folders hold, are read in the background.
    fn add_attachments(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        let mut added = Vec::new();
        for path in paths {
            if self.attachments.len() >= MAX_ATTACHMENTS {
                break;
            }
            if self.attachments.iter().any(|a| a.chip.path == path) {
                continue;
            }
            self.attachments.push(Attached::named(path.clone()));
            added.push(path);
        }
        if added.is_empty() {
            return;
        }
        self.keep_draft(cx);
        cx.notify();
        self.read_attachments(added, cx);
    }

    /// Reads the sizes of attachments that came back with a stored draft,
    /// and what the chats linked in it are.
    fn read_kept_attachments(&mut self, window: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        let chats = self
            .attachments
            .iter()
            .filter_map(|attached| attached.chat_link().cloned())
            .collect();
        self.look_up_chats(chats, window, cx);
        let unread: Vec<_> = self
            .attachments
            .iter()
            .filter(|attached| attached.chip.detail.is_empty())
            .filter_map(|attached| attached.file().map(std::path::Path::to_path_buf))
            .collect();
        if !unread.is_empty() {
            self.read_attachments(unread, cx);
        }
    }

    fn read_attachments(&mut self, added: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        let read = cx.background_spawn(async move {
            added.into_iter().map(Attached::read).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                for attached in read {
                    let queued = this
                        .attachments
                        .iter_mut()
                        .find(|queued| queued.chip.path == attached.chip.path);
                    if let Some(queued) = queued {
                        *queued = attached;
                    }
                }
                this.keep_draft(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn remove_attachment(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.attachments.len() {
            self.attachments.remove(ix);
            self.keep_draft(cx);
            cx.notify();
        }
    }

    fn snapshot(&self, cx: &App) -> Option<PanelSnapshot> {
        let store = self.store.read(cx);
        let live = store.live(&self.conversation_id)?;
        let pending = store.pending_switch(&self.conversation_id);
        let mut activities = (*live.activities).clone();
        activities.extend(live.delegated.iter().cloned());
        let delegated = store.delegation_summary(&self.conversation_id);
        let delegated_held = delegated.needs_user.as_ref().and_then(|run| {
            run.held.clone().map(|held| {
                (
                    run.record.child_chat_id.clone(),
                    run.record.title.clone(),
                    held,
                )
            })
        });
        let waiting_delegated = delegated
            .runs
            .iter()
            .filter(|run| run.phase == crate::chat::store::DelegationPhase::WaitingUser)
            .count();
        Some(PanelSnapshot {
            harness: live.harness,
            title: store
                .shown_title(&self.conversation_id, cx)
                .unwrap_or_default(),
            status: live.status.clone(),
            usage: live.usage,
            held: live.held.first().cloned(),
            held_count: live.held.len() + waiting_delegated,
            delegated_held,
            activities: Arc::new(activities),
            delegated,
            has_conversation: !live.entries.is_empty()
                || !live.streaming_text.is_empty()
                || !live.streaming_thinking.is_empty(),
            execution: live.execution.clone(),
            handoff: live.handoff.clone(),
            summary_writer: store.summary_writer(&self.conversation_id),
            pending_provider: pending.and_then(|pending| pending.provider),
            pending_model: pending.and_then(|pending| pending.model.clone()),
            filed: store.filed_as(&self.conversation_id),
            going_out: store.going_out(&self.conversation_id, cx).is_some(),
            needs_model: store.needs_model(&self.conversation_id),
        })
    }
}

impl ChatPanel {
    /// The openAE conversation this tab shows, for tab identity.
    pub fn conversation_id(&self) -> &str {
        &self.conversation_id
    }

    /// The conversation works in another folder now, and this tab goes there
    /// with it: leaving this one lets go of nothing.
    pub(crate) fn go_along(&mut self, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        self.put_away = true;
        self.goes_along = true;
    }

    /// The tab is in its new folder, where it is a tab like any other.
    pub(crate) fn arrive(&mut self) {
        self.put_away = false;
        self.goes_along = false;
    }

    /// The conversation left the list, and this tab is about to close.
    pub(crate) fn let_go(&mut self) {
        self.put_away = true;
    }
}

impl BasePanel for ChatPanel {
    /// Saved in layouts: never change it.
    fn panel_name(&self) -> &'static str {
        "chat"
    }

    /// Saves which conversation it shows; the rest is in the session
    /// database.
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(serde_json::json!({ "conversation": self.conversation_id }));
        state
    }

    /// The tab closed: its provider can free an idle session. A running
    /// turn carries on.
    fn on_removed(&mut self, _: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        if self.goes_along {
            return;
        }
        self.store.update(cx, |store, cx| {
            store.release_session(&self.conversation_id, cx)
        });
    }
}

impl TabPanel for ChatPanel {
    fn tab_face(&self, cx: &App) -> (SharedString, AnyElement) {
        let store = self.store.read(cx);
        let live = store.live(&self.conversation_id);
        let title = store
            .shown_title(&self.conversation_id, cx)
            .unwrap_or_else(|| self.title.to_string());
        let harness = live
            .map(|live| live.harness)
            .unwrap_or_else(|| store.harness_of_conversation(&self.conversation_id));
        // The session's status mark leads the tab, immediately before
        // the provider's mark and then the label.
        let logo = if store.needs_model(&self.conversation_id) {
            chat_ui::brand::no_agent(size::icon_sm()).into_any_element()
        } else {
            Harness::from(harness)
                .logo(size::icon_sm())
                .into_any_element()
        };
        let unsent = store.unsent(&self.conversation_id, cx);
        let status = if store.standing(&self.conversation_id, cx) == Standing::Draft {
            TabMark::Draft
        } else {
            live.map_or(TabMark::Idle, TabMark::of)
        };
        // At rest the pencil takes the mark's place. A state that says more
        // keeps it, and has the pencil beside it.
        let (status, pencil) = match status {
            TabMark::Idle if unsent => (TabMark::Draft, false),
            status => (status, unsent),
        };
        let pencil = pencil.then(|| TabMark::Draft.draw(&self.conversation_id));
        let status = status.draw(&self.conversation_id);
        (
            title.into(),
            h_flex()
                .gap(space::s1())
                .items_center()
                .flex_shrink_0()
                .child(status)
                .children(pencil)
                .child(logo)
                .into_any_element(),
        )
    }
}

impl Render for ChatPanel {
    fn render(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(snapshot) = self.snapshot(cx) else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(space::s2())
                .child(ui::note("Waiting for the session…"))
                .into_any_element();
        };

        if !self.shown {
            self.shown = true;
            let (store, id) = (self.store.clone(), self.conversation_id.clone());
            cx.defer(move |cx| store.update(cx, |store, cx| store.wake_dormant(&id, cx)));
        }

        // A new question resets the answer sheet: toggled answers back to
        // their defaults, one text input per text field.
        let question = match &snapshot.held {
            Some(HeldRequest::Question(question)) => Some(question.clone()),
            _ => None,
        };
        let question_id = question.as_ref().map(|question| question.id.clone());
        if self.question_id != question_id {
            self.question_id = question_id;
            self.question_scroll.set_offset(Default::default());
            self.question_inputs = question
                .as_ref()
                .map(|question| {
                    question
                        .fields
                        .iter()
                        .filter_map(|field| match field {
                            QuestionField::Text { key, .. } => {
                                let input = cx.new(|cx| InputState::new(window, cx));
                                Some((key.clone(), input))
                            }
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            self.answers = question
                .as_ref()
                .map(|question| {
                    question
                        .fields
                        .iter()
                        .filter_map(|field| match field {
                            QuestionField::Boolean { key, default, .. } => {
                                default.map(|default| (key.clone(), FormValue::Bool(default)))
                            }
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
        }

        let header = self.header(&snapshot, cx);
        let transcript = self.transcript.clone();
        // What was just said goes last, next to the message it is about.
        let drawer = Drawer::default()
            .asks(snapshot.held.as_ref().map(held::tint))
            .part(held(self, &snapshot, window.viewport_size().height, cx))
            .part(self.place_banner(&snapshot, cx))
            .part(self.staged_banner(&snapshot, cx))
            .part(self.handoff_banner(&snapshot, cx))
            .part(self.held_message_part(&snapshot, cx))
            .render(window, cx);
        let activity_tray = self.activity_tray(&snapshot, window, cx);
        let activity_panel = self.activity_panel(&snapshot, window, cx);
        let activity_room = Self::activity_room(cx);
        let preparing = snapshot
            .handoff
            .as_ref()
            .is_some_and(|handoff| handoff.state == HandoffState::Preparing);
        let execution_active = snapshot
            .execution
            .as_ref()
            .is_some_and(|execution| execution.state.is_active());
        let running = execution_active
            || matches!(
                &snapshot.status,
                SessionLiveStatus::Running | SessionLiveStatus::Retrying { .. }
            );
        let steers = self.store.read(cx).steers(&self.conversation_id);
        let hint_override: Option<SharedString> = if preparing {
            let destination = snapshot
                .handoff
                .as_ref()
                .filter(|handoff| handoff.from_provider != handoff.to_provider)
                .map_or_else(
                    || "its new folder".to_owned(),
                    |handoff| destination_label(&handoff.to_provider),
                );
            Some(format!("Preparing conversation for {destination}...").into())
        } else if execution_active
            && snapshot
                .execution
                .as_ref()
                .is_some_and(|execution| execution.state == ExecutionState::Queued)
        {
            Some(SharedString::from("Queued..."))
        } else if running && steers {
            Some(SharedString::from("Enter to send while the agent works"))
        } else {
            None
        };
        let chips: Vec<_> = self
            .attachments
            .iter()
            .map(|attached| attached.chip.clone())
            .collect();
        let input = self.input.clone();
        let picker = self.picker.clone();
        let mode_picker = self.mode_picker.clone();
        let permission_picker = self.permission_picker.clone();
        let focused = self.focus.is_focused(window);
        let written = !input.read(cx).value().trim().is_empty() || !self.attachments.is_empty();
        let can_send = written && !preparing && (!execution_active || steers);
        let place = self.place_choice(cx);
        let send = cx.listener(|this, _, window, cx| {
            let conversation_id = this.conversation_id.clone();
            this.submit(&conversation_id, window, cx);
        });
        let stop = cx.listener(|this, _, _, cx| {
            let conversation_id = this.conversation_id.clone();
            this.store
                .update(cx, |store, cx| store.interrupt(&conversation_id, cx));
        });
        let attach = cx.listener(|this, _, window, cx| this.attach_files(window, cx));
        let remove_weak = cx.weak_entity();
        let remove_attachment =
            move |ix: usize, _: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, cx: &mut App| {
                remove_weak
                    .update(cx, |this, cx| this.remove_attachment(ix, cx))
                    .ok();
            };
        let note = if mode_picker.read(cx).is_open() {
            mode_picker.read(cx).note(cx)
        } else {
            permission_picker
                .read(cx)
                .note(cx)
                .or_else(|| mode_picker.read(cx).note(cx))
        };
        let composer = div()
            .id("chat-composer-drop")
            .capture_action(cx.listener(Self::paste))
            // Files or folders dropped on the composer attach to the next
            // message, like picking them with the paperclip.
            .on_drop::<ExternalPaths>({
                let weak = cx.weak_entity();
                move |paths, _, cx| {
                    let paths = paths.paths().to_vec();
                    weak.update(cx, |this, cx| this.add_attachments(paths, cx))
                        .ok();
                }
            })
            .child(chat_ui::composer::composer(
                &input,
                &picker,
                Some(mode_picker.into_any_element()),
                Some(permission_picker.into_any_element()),
                place,
                // The button stops the agent until there is something to
                // send it.
                running && !(steers && written),
                can_send,
                focused,
                &chips,
                hint_override,
                send,
                stop,
                attach,
                remove_attachment,
                note,
                Some(drawer),
            ));

        h_flex()
            .id("chat-panel-root")
            .relative()
            .size_full()
            .items_stretch()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            // Before the composer sees the key, which would type it.
            .capture_key_down(cx.listener(Self::permission_key))
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.activity.side.open {
                    this.close_activity_panel(cx);
                }
            }))
            .on_mouse_move(cx.listener(Self::drag_activity_panel))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::drop_activity_panel))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::drop_activity_panel))
            .child(activity_room)
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(header)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .w_full()
                            .overflow_hidden()
                            .child(transcript),
                    )
                    .child(activity_tray)
                    .child(composer),
            )
            .child(activity_panel)
            .into_any_element()
    }
}
