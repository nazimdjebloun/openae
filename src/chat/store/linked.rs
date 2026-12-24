//! Chats the user linked to another one: its agent may look at them, read
//! them and write in them. The link is a chip the user sends; what it allows
//! is kept in the session database, so it holds after a restart.

use std::path::Path;

use sessions::ConversationRecord;
use smol::channel::{Receiver, bounded};

use super::started::Progress;
use super::*;
use crate::chat::ui::activity::doing;
use crate::chat::ui::from_chat::{Sender, signed};

impl ChatStore {
    /// Lets the agent of `conversation_id` see `linked`.
    pub(crate) fn link_chat(
        &mut self,
        conversation_id: &str,
        linked: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(live) = self.chats.live_mut(conversation_id) {
            live.linked.insert(linked.to_owned());
        }
        let (id, linked) = (conversation_id.to_owned(), linked.to_owned());
        let now = when::unix_now();
        self.db
            .write("link a chat", move |db| db.link_chat(&id, &linked, now));
        self.changed(cx);
    }

    /// Takes that back. What was read of it by then can't be.
    pub(crate) fn unlink_chat(
        &mut self,
        conversation_id: &str,
        linked: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(live) = self.chats.live_mut(conversation_id) {
            live.linked.remove(linked);
        }
        let (id, linked) = (conversation_id.to_owned(), linked.to_owned());
        self.db
            .write("unlink a chat", move |db| db.unlink_chat(&id, &linked));
        self.changed(cx);
    }

    /// The chat the agent of `by` calls `given`: one the user linked, by its
    /// link, or one it started itself, by its short name. An error says why
    /// it can't have it.
    pub(crate) fn chat_for_agent(
        &self,
        by: &str,
        given: &str,
    ) -> Receiver<Result<ConversationRecord, String>> {
        let started = self
            .started_by(by, given)
            .map(|started| started.conversation.clone());
        let mine = started.is_some();
        let id = started.unwrap_or_else(|| given.to_owned());
        let by = by.to_owned();
        self.db.ask(move |db| {
            let unread = |error| format!("The chat couldn't be looked up: {error}");
            let allowed = mine || by == id || db.linked_chats(&by).map_err(unread)?.contains(&id);
            if !allowed {
                return Err(
                    "The user didn't link that chat to this one. They can: \"Copy link for \
                     agent\" in its menu, then paste it in a message here."
                        .to_owned(),
                );
            }
            db.conversation(&id)
                .map_err(unread)?
                .filter(|record| record.deleted_at.is_none())
                .ok_or_else(|| "That chat was deleted, or is in the trash.".to_owned())
        })
    }

    /// What a chat of this project is called.
    pub(crate) fn title_of(&self, id: &str) -> Option<&str> {
        let live = self.chats.live(id).map(|live| live.title.as_str());
        live.or_else(|| Some(self.row(id)?.record.title.as_str()))
    }

    /// `message` as the agent of another chat gets it, from the one of `by`.
    /// `to` is the project it goes to.
    pub(crate) fn signed_by(&self, by: &str, to: &Path, message: &str) -> String {
        let title = self.title_of(by).unwrap_or_default().to_owned();
        let sender = Sender {
            agent: Some(self.harness_of_conversation(by)),
            title,
            project: (self.root != to).then(|| self.project_name()),
            conversation: Some(by.to_owned()),
        };
        signed(&sender, message)
    }

    /// Sends the `message` of another chat's agent in this project's chat
    /// `to`, which need not be open. Says whether it is on its way: once the
    /// provider there is connected, so that one that can't be is told.
    pub(crate) fn send_from_chat(
        &mut self,
        to: &str,
        message: String,
        cx: &mut Context<Self>,
    ) -> Receiver<Result<(), String>> {
        let (tx, rx) = bounded(1);
        let id = to.to_owned();
        self.when_loaded(
            to,
            move |this, there, cx| {
                if !there {
                    let gone = "That chat was deleted, or is in the trash.";
                    let _ = tx.try_send(Err(gone.to_owned()));
                    return;
                }
                let kind = this.harness_of_conversation(&id);
                let connected = this.connected(kind, cx);
                cx.spawn(async move |this, cx| {
                    let sent = match connected.recv().await {
                        Ok(Ok(_)) => this
                            .update(cx, |this, cx| this.take_from_chat(&id, message, cx))
                            .unwrap_or_else(|_| Err("Its project was closed.".to_owned())),
                        Ok(Err(why)) => Err(why),
                        Err(_) => Err(format!("{} couldn't be started.", kind.label())),
                    };
                    let _ = tx.try_send(sent);
                })
                .detach();
            },
            cx,
        );
        rx
    }

    fn take_from_chat(
        &mut self,
        id: &str,
        message: String,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        // Sending is what makes a picked agent or model count.
        if self.pending_switch(id).is_some() {
            return Err(
                "The user picked another agent or model for that chat and hasn't sent anything \
                 yet, so it can't be written to. Tell them."
                    .to_owned(),
            );
        }
        if !self.steers(id)
            && let Some(why) = self.send_blocked(id)
        {
            return Err(if self.turn_active(id) {
                "Its agent is at work and takes no messages until it is done. Wait with \
                 chat_wait, then send it."
                    .to_owned()
            } else {
                why.to_owned()
            });
        }
        self.send(id, message, cx)
            .then_some(())
            .ok_or_else(|| "The message couldn't be sent.".to_owned())
    }

    /// How the chat `id` of this project stands, and what it has running
    /// outside its turn.
    pub(crate) fn how_it_stands(&self, id: &str) -> (String, Vec<String>) {
        let live = self.chats.live(id);
        let now = match self.progress(id) {
            Progress::Waiting => {
                "waits for the user, to allow something or answer a question".to_owned()
            }
            Progress::Working => {
                let doing = live.and_then(|live| {
                    live.entries.iter().rev().find_map(|entry| match entry {
                        TranscriptEntry::Tool {
                            name,
                            summary,
                            ok: None,
                            ..
                        } => Some(doing(name, summary).1),
                        _ => None,
                    })
                });
                let since = live
                    .and_then(|live| live.execution.as_ref())
                    .map(|turn| when::unix_now() - turn.started_at.unwrap_or(turn.created_at));
                let mut now = "at work".to_owned();
                if let Some(since) = since {
                    now.push_str(&format!(" for {}", when::elapsed(since.max(0))));
                }
                if let Some(doing) = doing {
                    now.push_str(&format!(": {doing}"));
                }
                now
            }
            Progress::Done => "at rest, nothing is running in it".to_owned(),
            Progress::Failed(Some(why)) => format!("stopped before it was done: {why}"),
            Progress::Failed(None) => "stopped before it was done".to_owned(),
        };
        let background = live
            .into_iter()
            .flat_map(|live| live.activities.iter())
            .filter(|activity| activity.status.is_active())
            .map(|activity| activity.title.clone())
            .collect();
        (now, background)
    }

    /// A store for another project, with the settings of this one.
    pub(crate) fn for_project(&self, project: ProjectId, root: &Path) -> Self {
        let mut other = Self::with_store(project, root.to_path_buf(), self.db.clone());
        other.folders = self.folders.clone();
        other.filter = self.filter;
        other.default_chat = self.default_chat.clone();
        other.steering = self.steering;
        other.summaries = self.summaries;
        other.marking = self.marking;
        other.unfold_steps = self.unfold_steps;
        other.warn_limits = self.warn_limits;
        other.hidden_limits = self.hidden_limits.clone();
        other.provider_prefs = self.provider_prefs.clone();
        other
    }

    /// Opens a chat linked in `from`: beside it, or where its own project is
    /// on show.
    pub(crate) fn request_open_chat(&mut self, from: &str, linked: &str, cx: &mut Context<Self>) {
        let from = from.to_owned();
        let id = linked.to_owned();
        if self.has_conversation(linked) {
            self.when_loaded(
                linked,
                move |this, there, cx| {
                    let title = this
                        .chats
                        .live(&id)
                        .filter(|_| there)
                        .map(|live| live.title.clone());
                    let Some(title) = title else {
                        return this.warn(&from, GONE, cx);
                    };
                    this.acknowledge_completion(&id, cx);
                    cx.emit(ChatEvent::OpenLinked {
                        from,
                        conversation_id: id.clone(),
                        title,
                    });
                    this.wake(&id, cx);
                },
                cx,
            );
            return;
        }
        self.with_database(
            move |db| {
                db.conversation(&id)
                    .log_err("chat", "look up a linked chat")
                    .flatten()
                    .filter(|record| record.deleted_at.is_none())
            },
            move |this, record, cx| match record {
                Some(record) if record.project_id != this.project.as_str() => {
                    cx.emit(ChatEvent::OpenElsewhere {
                        root: record.project_root.into(),
                        conversation_id: record.id,
                    });
                }
                _ => this.warn(&from, GONE, cx),
            },
            cx,
        );
    }
}

const GONE: &str = "That chat was deleted, or is in the Trash.";
