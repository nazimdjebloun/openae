//! Has the agents call openAE's chats by their titles here, marked as
//! openAE's, so the user can tell them apart in the agents' own lists.
//!
//! An agent gets a title once it has found one itself: a session that has a
//! name is never given another. From then on only the user's renames here
//! follow. Whoever renames the session over there has the last word.

use agent::titles::{is_marked, marked, short};
use sessions::ChatTitles;

use super::helpers::is_meaningful_title;
use super::*;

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
            .filter(|id| self.chats.live(id).is_none_or(|live| live.harness == kind))
            .cloned()
            .collect();
        for id in chats {
            self.untold.remove(&id);
            self.give_title(&id, false, cx);
        }
    }

    /// Gives the chat's agent its title, if that is due. `renamed` when the
    /// user has just changed it.
    pub(super) fn give_title(
        &mut self,
        conversation_id: &str,
        renamed: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.marking {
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
                let Some(title) = title_due(&titles, renamed) else {
                    return;
                };
                let harness = HarnessKind::from_id(&titles.provider_id)
                    .and_then(|kind| this.harness_for(kind));
                // Tried again after the next turn.
                let Some(harness) = harness else {
                    return;
                };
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
fn title_due(titles: &ChatTitles, renamed: bool) -> Option<String> {
    if !is_meaningful_title(&titles.title) {
        return None;
    }
    let found = titles.found.as_deref().map(str::trim);
    let Some(given) = titles.given.as_deref() else {
        let named = titles.locked || found.is_some_and(is_meaningful_title);
        return named.then(|| marked(&titles.title));
    };
    // Taken off over there, the mark stays off.
    let title = if found.is_none_or(is_marked) {
        marked(&titles.title)
    } else {
        short(&titles.title)
    };
    let untouched = found.is_none_or(|found| found == given);
    (titles.locked && title != given && (renamed || untouched)).then_some(title)
}
