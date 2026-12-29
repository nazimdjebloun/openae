//! Chats agents start: one asks another agent to do something, in a chat of
//! its own that the user can read, steer and stop like any other.
//!
//! Also the tabs agents asked for while no window showed the project.

use std::path::{Path, PathBuf};

use super::helpers::model_spec_from_ref;
use super::{
    Chat, ChatStore, Context, Duration, ExecutionState, HarnessKind, LiveSession, ModeAccess,
    ModelRef, NewConversation, Task, new_conversation_id, when,
};
use crate::agent_tools::Opening;

/// How many chats one chat may have at work at a time.
const MOST_AT_WORK: usize = 3;

/// A chat an agent started.
#[derive(Debug, Clone)]
pub(crate) struct Started {
    /// What the agent that started it calls it, such as `a1`.
    pub(crate) handle: String,
    pub(crate) conversation: String,
    pub(crate) title: String,
    /// The conversation it was started from.
    by: String,
}

/// How a chat that was started goes.
pub(crate) enum Progress {
    Working,
    /// Its agent waits for the user: to allow something, or to answer.
    Waiting,
    Done,
    /// It ended without an answer, and why if it is known.
    Failed(Option<String>),
}

/// What a new conversation starts with.
pub(super) struct Draft {
    pub(super) kind: HarnessKind,
    pub(super) title: String,
    pub(super) model: Option<ModelRef>,
    pub(super) effort: Option<String>,
    pub(super) mode: Option<String>,
    pub(super) permission: Option<String>,
    /// The checkout it works in, and its folder. `None` for the project's
    /// main one.
    pub(super) place: Option<(i64, PathBuf)>,
    /// Hidden because it is a delegated sub-agent's conversation.
    pub(super) delegated: bool,
}

impl ChatStore {
    /// Makes a conversation, which is a local draft until something is sent
    /// in it. No tab is asked for.
    pub(super) fn make_draft(&mut self, draft: Draft, cx: &mut Context<Self>) -> String {
        let Draft {
            kind,
            title,
            model,
            effort,
            mode,
            permission,
            place,
            delegated,
        } = draft;
        let (checkout_id, folder) = match place {
            Some((checkout, folder)) => (Some(checkout), folder),
            None => (None, self.root.clone()),
        };
        let id = new_conversation_id();
        let conversation = NewConversation {
            id: id.clone(),
            project_id: self.project.as_str().to_owned(),
            checkout_id,
            title: title.clone(),
            active_provider: kind.id().to_owned(),
            active_native_session_id: None,
            agent: mode.clone(),
            permission: permission.clone(),
            // Saved with the draft, so the default still holds after a
            // restart.
            model: model.as_ref().map(model_spec_from_ref),
            adopted: false,
            created_at: when::unix_now(),
        };
        self.with_database(
            move |db| db.create_conversation(conversation),
            move |this, saved, cx| {
                if let Err(error) = saved {
                    this.providers[kind].error =
                        Some(format!("couldn't save conversation: {error}").into());
                    this.changed(cx);
                }
            },
            cx,
        );
        let mut live = LiveSession::blank(id.clone(), kind, folder);
        live.title = title;
        live.agent = mode;
        live.permission = permission;
        live.model = model;
        self.chats.load(live);
        if effort.is_some() {
            self.store_effort(&id, effort.as_deref());
        }
        if !delegated {
            self.reload_row(&id, cx);
        }
        id
    }

    /// Whether the agent of `by` may start one more chat now, or why not.
    pub(crate) fn may_start(&self, by: &str, kind: HarnessKind) -> Result<(), String> {
        if self.is_delegated(by) {
            return Err("A delegated sub-agent cannot start another chat or sub-agent.".to_owned());
        }
        if self
            .started
            .iter()
            .any(|started| started.conversation == by)
        {
            return Err(
                "This chat was started by another agent, so it can't start chats itself."
                    .to_owned(),
            );
        }
        if let Some(why) = self.provider_unavailable(kind) {
            return Err(why);
        }
        if let Some(why) = self.delegation_unavailable(kind) {
            return Err(why);
        }
        let at_work = self
            .started
            .iter()
            .filter(|started| started.by == by && self.at_work(&started.conversation))
            .count();
        if at_work >= MOST_AT_WORK {
            return Err(format!(
                "{MOST_AT_WORK} chats you started are still at work. Wait for one with chat_wait."
            ));
        }
        Ok(())
    }

    /// Connects `kind`, and answers once it has said what it offers.
    pub(crate) fn when_ready(
        &mut self,
        kind: HarnessKind,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        /// How long a provider gets to say what it offers.
        const TRIES: usize = 60;
        let connected = self.connected(kind, cx);
        cx.spawn(async move |this, cx| {
            match connected.recv().await {
                Ok(connected) => connected.map(|_| ())?,
                Err(_) => return Err(format!("{} couldn't be started.", kind.label())),
            }
            for _ in 0..TRIES {
                let known = this.read_with(cx, |this, _| this.providers[kind].catalog.is_some());
                if known.unwrap_or(false) {
                    return Ok(());
                }
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
            }
            Err(format!("{} didn't say what it offers.", kind.label()))
        })
    }

    /// Starts a chat with `kind` for the agent of `by`, and sends `message`
    /// in it, in a `new_worktree` if asked. It may do no more without asking
    /// than the chat it comes from.
    pub(crate) fn start_for_agent(
        &mut self,
        by: &str,
        kind: HarnessKind,
        title: String,
        message: &str,
        new_worktree: bool,
        cx: &mut Context<Self>,
    ) -> Result<Started, String> {
        self.may_start(by, kind)?;
        let same = self.harness_of_conversation(by) == kind;
        let (mode, permission) = self.modes_no_looser(by, kind)?;
        let model = same.then(|| self.active_model_of(by)).flatten();
        let model = model.or_else(|| self.preferred_model(kind));
        // It works where the one that starts it does.
        let place = self
            .row(by)
            .map(|row| (row.record.checkout_id, row.record.folder.clone().into()));
        let conversation = self.make_draft(
            Draft {
                kind,
                title: title.clone(),
                model,
                effort: None,
                mode: Some(mode),
                permission,
                place,
                delegated: false,
            },
            cx,
        );
        self.chats.entry(&conversation).new_worktree = new_worktree;
        // Its agent would name it after the line that says who wrote.
        self.rename_conversation(&conversation, &title, cx);
        let message = self.signed_by(by, &self.root, message);
        self.changed(cx);
        if !self.send(&conversation, message, cx) {
            return Err("The chat was made, but the message couldn't be sent in it.".to_owned());
        }
        self.agents_started += 1;
        let started = Started {
            handle: format!("a{}", self.agents_started),
            conversation,
            title,
            by: by.to_owned(),
        };
        self.started.push(started.clone());
        Ok(started)
    }

    /// The chat the agent of `by` started and calls `handle`.
    pub(crate) fn started_by(&self, by: &str, handle: &str) -> Option<&Started> {
        self.started
            .iter()
            .find(|started| started.by == by && started.handle == handle)
    }

    pub(crate) fn progress(&self, conversation: &str) -> Progress {
        let live = self.chats.live(conversation);
        if live.is_some_and(|live| !live.held.is_empty()) {
            return Progress::Waiting;
        }
        let sending = self.chats.get(conversation).is_some_and(Chat::sending);
        if sending || self.at_work(conversation) {
            return Progress::Working;
        }
        let state = live
            .and_then(|live| live.execution.as_ref())
            .or_else(|| self.row(conversation)?.execution.as_ref())
            .map(|execution| execution.state);
        match state {
            Some(ExecutionState::Completed) => Progress::Done,
            // Nothing was ever asked in it.
            None if live.is_none_or(|live| live.errors.is_empty()) => Progress::Done,
            _ => Progress::Failed(
                live.and_then(|live| live.errors.last())
                    .map(|error| error.detail.clone()),
            ),
        }
    }

    /// The modes for a chat with `kind` that allow no more than `by`'s own.
    fn modes_no_looser(
        &self,
        by: &str,
        kind: HarnessKind,
    ) -> Result<(String, Option<String>), String> {
        let unknown = || format!("{} didn't say what it offers.", kind.label());
        let catalog = self.providers[kind].catalog.as_ref().ok_or_else(unknown)?;
        if self.harness_of_conversation(by) == kind {
            let live = self.chats.live(by);
            let mode = live
                .and_then(|live| live.agent.clone())
                .or_else(|| catalog.agents.first().map(|mode| mode.id.clone()))
                .ok_or_else(unknown)?;
            let permission = if catalog.permissions.is_empty() {
                None
            } else {
                Some(
                    live.and_then(|live| live.permission.clone())
                        .or_else(|| catalog.permissions.first().map(|mode| mode.id.clone()))
                        .ok_or_else(unknown)?,
                )
            };
            return Ok((mode, permission));
        }
        let access = if self.allows_all(by) {
            ModeAccess::Full
        } else {
            // One that can't say what it allows is taken to ask.
            self.picked_access(by).unwrap_or(ModeAccess::Ask)
        };
        let chosen_mode = catalog.mode_for_access(Some(access)).ok_or_else(|| {
            format!(
                "{} would be allowed more than this chat is, so it can't be started from here. \
                 Leave out \"agent\" to start one like yourself.",
                kind.label()
            )
        })?;
        let chosen_permission = if catalog.permissions.is_empty() {
            None
        } else {
            Some(catalog.permission_for_access(Some(access)).ok_or_else(|| {
                format!(
                    "{} would be allowed more than this chat is, so it can't be started from \
                     here. Leave out \"agent\" to start one like yourself.",
                    kind.label()
                )
            })?)
        };
        let allowed = if let Some(allows) = chosen_mode.access {
            allows <= access
        } else if let Some(permission) = chosen_permission {
            permission.access.is_some_and(|allows| allows <= access)
        } else {
            access == ModeAccess::Full
        };
        if !allowed {
            return Err(format!(
                "{} would be allowed more than this chat is, so it can't be started from here. \
                 Leave out \"agent\" to start one like yourself.",
                kind.label()
            ));
        }
        Ok((
            chosen_mode.id.clone(),
            chosen_permission.map(|permission| permission.id.clone()),
        ))
    }

    // Tabs that wait ---------------------------------------------------------

    /// Keeps a tab the agent of `conversation` asked for until a window shows
    /// the folder it works in.
    pub(crate) fn keep_tab(&mut self, conversation: String, opening: Opening) {
        /// More than anyone goes through on coming back.
        const MOST: usize = 12;
        self.kept_tabs.push((conversation, opening));
        let over = self.kept_tabs.len().saturating_sub(MOST);
        self.kept_tabs.drain(..over);
    }

    /// Takes those that wait for `folder` to be on show.
    pub(crate) fn take_kept_tabs(&mut self, folder: &Path) -> Vec<(String, Opening)> {
        let (here, elsewhere) = std::mem::take(&mut self.kept_tabs)
            .into_iter()
            .partition(|(conversation, _)| self.folder_of(conversation) == folder);
        self.kept_tabs = elsewhere;
        here
    }
}
