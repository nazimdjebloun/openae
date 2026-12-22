//! What openAE itself offers its agents: terminals and a browser.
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
use serde_json::Value;
use smol::channel::{Receiver, Sender};

use crate::chat::store::{ChatStore, HarnessKind};

mod browser;
mod links;
mod sharing;
mod terminals;
#[cfg(test)]
mod tests;

pub(crate) use links::TabLink;
pub(crate) use sharing::{Given, Owner, sharing_line};

/// The answer to a call nobody is left to make.
const GONE: &str = "The project was closed in openAE.";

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

/// The chat what a call opens goes next to, when it is to.
fn beside(caller: &Caller, arguments: &Value) -> Option<String> {
    let beside = arguments.get("beside").and_then(Value::as_bool) == Some(true);
    beside.then(|| caller.conversation.clone())
}

/// The places a tab can be shown, as agents name them.
const PLACES: [&str; 2] = ["beside", "tab"];

/// Whether a call wants a tab next to its chat, or as a tab like the others.
fn to_beside(arguments: &Value) -> Result<bool, String> {
    match terminals::text(arguments, "where") {
        Some("beside") => Ok(true),
        Some("tab") => Ok(false),
        _ => Err("Give \"where\": \"beside\" or \"tab\".".to_owned()),
    }
}

/// What an agent is told after it moved a tab.
fn moved(beside: bool) -> ToolAnswer {
    ToolAnswer::text(if beside {
        "Its tab goes beside this chat, where the user sees both."
    } else {
        "It is a tab behind this chat now."
    })
}

/// `answer` saying where the tab of what was just opened is, under its first
/// line: what follows it may be a page's or a program's own words.
fn placed(mut answer: ToolAnswer, beside: bool, show: &str) -> ToolAnswer {
    let place = if beside {
        "Its tab is beside this chat.".to_owned()
    } else {
        format!("Its tab is in the background. {show} puts it beside this chat.")
    };
    if let Some(ToolContent::Text(text)) = answer.content.first_mut() {
        let line = text.find('\n').unwrap_or(text.len());
        text.insert_str(line, &format!("\n{place}"));
    }
    answer
}

/// Answers what `kind`'s agents ask until the connection ends.
pub(crate) fn serve(kind: HarnessKind, asks: Receiver<Asked>, cx: &mut Context<ChatStore>) {
    cx.spawn(async move |this, cx| {
        while let Ok(asked) = asks.recv().await {
            let answered = this.update(cx, |store, cx| {
                let caller = store.caller(kind, &asked.session);
                answer(caller, asked, cx);
            });
            if answered.is_err() {
                break;
            }
        }
    })
    .detach();
}

fn answer(caller: Option<Caller>, asked: Asked, cx: &mut Context<ChatStore>) {
    const NO_CHAT: &str = "openAE doesn't know this session's chat.";
    let web = asked.tool.starts_with("browser_");
    match asked.reply {
        Reply::Consent(reply) => {
            let consent = match caller {
                Some(caller) if web => browser::consent(&caller, &asked.tool, &asked.arguments, cx),
                Some(caller) => terminals::consent(&caller, &asked.tool, &asked.arguments, cx),
                None => Consent::Refused(NO_CHAT.to_owned()),
            };
            let _ = reply.try_send(consent);
        }
        Reply::Answer(reply) => {
            if let Some(caller) = &caller {
                links::rename(caller, cx);
            }
            let given = match caller {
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
