//! What openAE itself offers its agents: terminals, a browser, and the chat
//! they work in.
//!
//! A provider calls [`AppTools`] from its own threads. Each call travels to
//! the UI thread, where both live, and its answer travels back; the
//! provider's thread waits meanwhile. The store of the chat's project
//! answers ([`serve`]), as it knows which chat a session belongs to.

use std::path::PathBuf;
use std::sync::Arc;

use agent::{Consent, ToolAnswer, ToolContent, ToolSpec, Toolbox};
use gpui_kit::prelude::*;
use gpui_kit::{SharedString, Task};
use serde_json::{Value, json};
use smol::channel::{Receiver, Sender};

use crate::chat::store::{ChatStore, HarnessKind};

mod browser;
mod conversation;
mod links;
mod sharing;
mod terminals;
#[cfg(test)]
mod tests;

pub(crate) use links::{TabLink, file_address, file_at};
pub(crate) use sharing::{Given, Owner, sharing_line};

/// The answer to a call nobody is left to make.
const GONE: &str = "The project was closed in openAE.";

/// Said with what a call did, for the reply the agent writes next. Left to
/// themselves, some explain to the user which tool they called, and how.
const PLAINLY: &str = "(In your reply, say this in everyday words: the user sees neither tool \
     names nor ids such as p1 or t1.)";

/// Something a provider wants to know or have done.
pub(crate) struct Asked {
    session: String,
    tool: String,
    arguments: Value,
    reply: Reply,
}

enum Reply {
    Consent(Sender<Consent>),
    Answer(Sender<ToolAnswer>),
    /// The user said yes for the rest of the session.
    Remember,
}

/// The chat a call comes from.
#[derive(Debug, Clone)]
pub(crate) struct Caller {
    /// Its project's folder.
    pub(crate) root: PathBuf,
    /// The openAE conversation.
    pub(crate) conversation: String,
    /// What the chat is called.
    pub(crate) chat: SharedString,
    /// The user let the chat's agent do anything without asking.
    pub(crate) allow_all: bool,
}

/// The provider's end.
struct AppTools(Sender<Asked>);

/// The tools for one connection to a provider, and what is asked of them.
pub(crate) fn toolbox() -> (Arc<dyn Toolbox>, Receiver<Asked>) {
    let (tx, rx) = smol::channel::unbounded();
    (Arc::new(AppTools(tx)), rx)
}

impl AppTools {
    fn ask<T>(
        &self,
        session: &str,
        tool: &str,
        arguments: &Value,
        reply: impl FnOnce(Sender<T>) -> Reply,
    ) -> Option<T> {
        let (tx, rx) = smol::channel::bounded(1);
        self.0
            .try_send(Asked {
                session: session.to_owned(),
                tool: tool.to_owned(),
                arguments: arguments.clone(),
                reply: reply(tx),
            })
            .ok()?;
        rx.recv_blocking().ok()
    }
}

impl Toolbox for AppTools {
    fn tools(&self) -> Vec<ToolSpec> {
        let mut tools = terminals::specs();
        tools.extend(browser::specs());
        tools.push(conversation::spec());
        tools
    }

    fn consent(&self, session: &str, tool: &str, arguments: &Value) -> Consent {
        self.ask(session, tool, arguments, Reply::Consent)
            .unwrap_or_else(|| Consent::Refused(GONE.to_owned()))
    }

    fn remember(&self, session: &str, tool: &str, arguments: &Value) {
        let _ = self.0.try_send(Asked {
            session: session.to_owned(),
            tool: tool.to_owned(),
            arguments: arguments.clone(),
            reply: Reply::Remember,
        });
    }

    fn call(&self, session: &str, tool: &str, arguments: &Value) -> ToolAnswer {
        self.ask(session, tool, arguments, Reply::Answer)
            .unwrap_or_else(|| ToolAnswer::failed(GONE))
    }
}

/// Where an agent wants a tab.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Place {
    /// With its chat's own tab, behind it.
    #[default]
    Tab,
    /// Next to its chat, both on show.
    Beside,
    /// Under what is next to its chat, or under the chat itself.
    Below,
}

impl Place {
    /// How a tool takes one.
    fn input() -> Value {
        json!({
            "type": "string",
            "enum": ["tab", "beside", "below"],
            "description": "\"beside\" puts it next to this chat, so the user sees both; \
                \"below\" under what is beside the chat, such as a terminal under a page; \
                \"tab\" makes it a tab in the background."
        })
    }

    /// The one a call asks for, if it does.
    fn read(arguments: &Value) -> Result<Option<Self>, String> {
        match terminals::text(arguments, "where") {
            Some("tab") => Ok(Some(Self::Tab)),
            Some("beside") => Ok(Some(Self::Beside)),
            Some("below") => Ok(Some(Self::Below)),
            Some(_) => Err("\"where\" is \"tab\", \"beside\" or \"below\".".to_owned()),
            None => Ok(None),
        }
    }

    fn words(self) -> &'static str {
        match self {
            Self::Tab => "Its tab is in the background, behind this chat.",
            Self::Beside => "Its tab is beside this chat.",
            Self::Below => "Its tab is below what is beside this chat.",
        }
    }

    /// The answer to a call that moved a tab here.
    fn moved(self) -> ToolAnswer {
        ToolAnswer::text(format!("{}\n{PLAINLY}", self.words()))
    }
}

/// `answer` saying where the tab of what was just opened is, under its first
/// line: what follows it may be a page's or a program's own words.
fn placed(mut answer: ToolAnswer, place: Place, show: &str) -> ToolAnswer {
    let place = match place {
        Place::Tab => format!("{} {show} can put it beside the chat.", place.words()),
        place => place.words().to_owned(),
    };
    if let Some(ToolContent::Text(text)) = answer.content.first_mut() {
        let line = text.find('\n').unwrap_or(text.len());
        text.insert_str(line, &format!("\n{place}\n{PLAINLY}"));
    }
    answer
}

/// Answers what `kind`'s agents ask until the connection ends.
pub(crate) fn serve(kind: HarnessKind, asks: Receiver<Asked>, cx: &mut Context<ChatStore>) {
    cx.spawn(async move |this, cx| {
        while let Ok(asked) = asks.recv().await {
            let answered = this.update(cx, |store, cx| {
                let caller = store.caller(kind, &asked.session);
                answer(store, caller, asked, cx);
            });
            if answered.is_err() {
                break;
            }
        }
    })
    .detach();
}

fn answer(store: &ChatStore, caller: Option<Caller>, asked: Asked, cx: &mut Context<ChatStore>) {
    const NO_CHAT: &str = "openAE doesn't know this session's chat.";
    let web = asked.tool.starts_with("browser_");
    let reads_chat = asked.tool == sessions::READ_TOOL;
    match asked.reply {
        Reply::Consent(reply) => {
            let consent = match caller {
                Some(_) if reads_chat => Consent::Free,
                Some(caller) => {
                    let consent = if web {
                        browser::consent(&caller, &asked.tool, &asked.arguments, cx)
                    } else {
                        terminals::consent(&caller, &asked.tool, &asked.arguments, cx)
                    };
                    match consent {
                        // They said yes to all of it with the chat's mode.
                        // What openAE refuses stays refused.
                        Consent::Ask { .. } if caller.allow_all => Consent::Free,
                        consent => consent,
                    }
                }
                None => Consent::Refused(NO_CHAT.to_owned()),
            };
            let _ = reply.try_send(consent);
        }
        Reply::Answer(reply) => {
            if let Some(caller) = &caller {
                links::rename(caller, cx);
            }
            let given = match caller {
                Some(caller) if reads_chat => {
                    conversation::call(store, &caller, &asked.arguments, cx)
                }
                Some(caller) if web => browser::call(&caller, &asked.tool, &asked.arguments, cx),
                Some(caller) => terminals::call(&caller, &asked.tool, &asked.arguments, cx),
                None => Task::ready(ToolAnswer::failed(NO_CHAT)),
            };
            cx.background_executor()
                .spawn(async move {
                    let _ = reply.try_send(given.await);
                })
                .detach();
        }
        // Nothing done in a terminal is allowed ahead of time.
        Reply::Remember => {
            if let Some(caller) = caller.filter(|_| web) {
                browser::remember(&caller, &asked.tool, &asked.arguments, cx);
            }
        }
    }
}
