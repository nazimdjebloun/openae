//! What chats are called, here and in the agents' own lists.
//!
//! A new chat goes by its first message until its agent has written a title
//! for it. OpenCode, Grok Build and Antigravity do that themselves; Claude and
//! Codex are asked.
//!
//! The agents get the titles too, marked as openAE's, so the user can tell
//! those chats apart over there. Once an agent has one, only the user's
//! renames here follow. Whoever renames the session over there has the last
//! word.

use agent::GiveUp;
use agent::titles::{is_marked, marked, short};
use sessions::ChatTitles;

use super::helpers::{is_meaningful_title, is_placeholder};
use super::*;

/// How long an agent may take to write a title.
const WRITING: Duration = Duration::from_secs(60);

impl ChatStore {
    /// Takes the settings' choice of whether agents get marked titles.
    pub fn set_marking(&mut self, on: bool) {
        self.marking = on;
        if !on {
            self.untold.clear();
        }
    }

    /// Gives `kind` the titles of the chats a turn ended in since the last
    /// time. Its own were read just now.
    pub(super) fn give_titles(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        let chats: Vec<String> = self
            .untold
            .iter()
            .filter(|id| !self.naming.contains(*id))
            .filter(|id| self.chats.live(id).is_none_or(|live| live.harness == kind))
            .cloned()
            .collect();
        for id in chats {
            self.untold.remove(&id);
            self.give_title(&id, false, cx);
        }
    }

    /// Has the agent of a chat that has just begun with `message` write its
    /// title. It goes by `provisional` until then, and when nothing comes of
    /// it.
    pub(super) fn have_titled(
        &mut self,
        conversation_id: &str,
        provisional: String,
        message: String,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.send_target(conversation_id) else {
            return;
        };
        self.naming.insert(conversation_id.to_owned());
        let id = conversation_id.to_owned();
        self.provider_call(
            target.harness,
            move |harness| {
                let give_up = GiveUp::after(WRITING);
                harness.write_title(&target.session, &target.folder, &message, &give_up)
            },
            move |this, written, cx| {
                this.naming.remove(&id);
                let written = written
                    .log_err("chat", "have an agent write a title")
                    .flatten();
                let now = this.title_of(&id).unwrap_or_default();
                match written {
                    // The user may have named it meanwhile.
                    Some(title) if now == provisional && now != title => {
                        this.take_title(&id, title, cx);
                    }
                    written => {
                        let taken = written.is_some_and(|title| now == title);
                        this.give_title(&id, taken, cx);
                    }
                }
            },
            cx,
        );
    }

    /// Calls the chat what its agent did.
    fn take_title(&mut self, conversation_id: &str, title: String, cx: &mut Context<Self>) {
        let shown = title.clone();
        self.change_conversation(
            conversation_id,
            "store the title an agent wrote",
            move |db, id, now| db.auto_title_conversation(id, &title, now),
            move |this, id, cx| {
                if let Some(live) = this.chats.live_mut(id) {
                    live.title = shown;
                }
                this.give_title(id, true, cx);
            },
            cx,
        );
    }

    /// Gives the chat's agent its title, if that is due. `changed` when it has
    /// just got a new one here.
    pub(super) fn give_title(
        &mut self,
        conversation_id: &str,
        changed: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.marking {
            return;
        }
        let kind = self.harness_of_conversation(conversation_id);
        if self
            .harness_for(kind)
            .is_some_and(|harness| !harness.capabilities().title_rename)
        {
            return;
        }
        let id = conversation_id.to_owned();
        self.with_database(
            move |db| {
                db.chat_titles(&id)
                    .log_err("chat", "read what the chat is called")
                    .flatten()
            },
            move |this, titles, cx| {
                let Some(titles) = titles else {
                    return;
                };
                let Some(title) = title_due(&titles, changed) else {
                    return;
                };
                let harness = HarnessKind::from_id(&titles.provider_id)
                    .and_then(|kind| this.harness_for(kind));
                // Tried again after the next turn.
                let Some(harness) = harness else {
                    return;
                };
                if !harness.capabilities().title_rename {
                    return;
                }
                let db = this.db.clone();
                this.provider_call(
                    harness,
                    move |harness| {
                        let native = titles.native_session_id;
                        let session = SessionRef {
                            provider_session_id: native.clone(),
                        };
                        harness.set_title(&session, &title)?;
                        db.write("note the title an agent was given", move |db| {
                            db.note_given_title(&titles.provider_id, &native, &title)
                        });
                        Ok(())
                    },
                    |_, given, _| {
                        given.log_err("chat", "give an agent the title of a chat");
                    },
                    cx,
                );
            },
            cx,
        );
    }
}

/// What the agent should call the session from now on, if it has to be told.
fn title_due(titles: &ChatTitles, changed: bool) -> Option<String> {
    if !is_meaningful_title(&titles.title) {
        return None;
    }
    let found = titles.found.as_deref().map(str::trim);
    let Some(given) = titles.given.as_deref() else {
        let named = found.is_some_and(|found| !is_placeholder(found));
        return (changed || titles.locked || named).then(|| marked(&titles.title));
    };
    // Taken off over there, the mark stays off.
    let title = if found.is_none_or(is_marked) {
        marked(&titles.title)
    } else {
        short(&titles.title)
    };
    let untouched = found.is_none_or(|found| found == given);
    (title != given && (changed || titles.locked && untouched)).then_some(title)
}
