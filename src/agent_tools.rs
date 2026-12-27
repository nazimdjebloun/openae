//! What openAE itself offers its agents: terminals, a browser, the tabs of
//! its window, the project's repo on GitHub, other chats, the one they work
//! in, and a worktree that is done with.
//!
//! They are for showing the user something and for what an agent can't do
//! with its own tools. There are none for reading files, searching or running
//! Git, and none to merge, close or delete anything on GitHub.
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

mod agents;
mod browser;
mod chats;
mod conversation;
pub(crate) mod github;
mod links;
mod sharing;
mod tabs;
mod terminals;
#[cfg(test)]
mod tests;
mod worktrees;

pub(crate) use chats::told as told_chat;
pub(crate) use github::{RepoAsk, ShownRepo};
pub(crate) use links::{TabLink, chat_at, file_address, file_at};
pub(crate) use sharing::{Given, Owner, sharing_line};
pub(crate) use tabs::{FileNote, Opening, Placing, PullDraft, TabAsk, TabWork, Target};

/// The answer to a call nobody is left to make.
const GONE: &str = "The project was closed in openAE.";

/// Said with what a call did, for the reply the agent writes next. Left to
/// themselves, some explain to the user which tool they called, and how.
const PLAINLY: &str = "(In your reply, say this in everyday words: the user sees neither tool \
     names nor ids such as p1, t1 or f2.)";

/// What a tool gave as the user reads it: without what is said to the agent
/// about it. Chats keep only the start of it, so any part can be cut short.
pub(crate) fn for_people(given: &str) -> String {
    let (given, _) = given.split_once("(In your reply,").unwrap_or((given, ""));
    let mut lines = Vec::new();
    let mut after_note = false;
    for line in given.lines() {
        // Which chat it was is in the row over it.
        if chats::told(line).is_some() {
            continue;
        }
        let note = [github::CONTENT, browser::CONTENT, chats::CONTENT]
            .iter()
            .any(|note| note.starts_with(line.trim_end_matches('.')) && line.len() > 20);
        // The line that sets off what follows goes with it.
        if !note && !(after_note && line.starts_with("--")) {
            lines.push(line);
        }
        after_note = note;
    }
    lines.join("\n").trim().to_owned()
}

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
    /// The folder it works in: its project's own, or a worktree's.
    pub(crate) root: PathBuf,
    /// Its project's own folder.
    pub(crate) project: PathBuf,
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

/// Every tool an agent is offered.
pub(crate) fn offered() -> Vec<ToolSpec> {
    let mut tools = terminals::specs();
    tools.extend(browser::specs());
    tools.extend(tabs::specs());
    tools.extend(github::specs());
    tools.extend(chats::specs());
    tools.extend(agents::specs());
    tools.extend(worktrees::specs());
    tools.push(conversation::spec());
    tools
}

impl Toolbox for AppTools {
    fn tools(&self) -> Vec<ToolSpec> {
        offered()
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
                \"below\" under what is beside the chat, such as a terminal under a page \
                (more go there as tabs of one place: give \"of\" to stack them); \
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
/// line: what follows it may be a page's or a program's own words. `moved` is
/// where it went from there, if it did.
fn placed(mut answer: ToolAnswer, place: Place, moved: Option<String>) -> ToolAnswer {
    let place = moved.unwrap_or_else(|| place.words().to_owned());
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

/// The tools that go together.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kit {
    Terminals,
    Browser,
    Tabs,
    GitHub,
    Chats,
    Agents,
    ThisChat,
    Worktrees,
}

impl Kit {
    /// The one `tool` belongs to. Terminals say that there is no such tool.
    fn of(tool: &str) -> Self {
        match tool {
            sessions::READ_TOOL => Self::ThisChat,
            "worktree_remove" => Self::Worktrees,
            "file_open" | "file_note" | "diff_open" | "history_open" | "tab_list" | "tab_show"
            | "tab_close" => Self::Tabs,
            "github_open" | "github_list" | "pr_read" | "pr_reply" | "pr_draft" | "issue_read"
            | "ci_read" | "ci_wait" | "ci_rerun" => Self::GitHub,
            "chat_start" | "chat_look" | "chat_wait" | "chat_send" => Self::Chats,
            "agent_spawn" | "agent_wait" | "agent_message" | "agent_cancel" | "agent_list"
            | "agent_options" => Self::Agents,
            tool if tool.starts_with("browser_") => Self::Browser,
            _ => Self::Terminals,
        }
    }
}

fn answer(
    store: &mut ChatStore,
    caller: Option<Caller>,
    asked: Asked,
    cx: &mut Context<ChatStore>,
) {
    const NO_CHAT: &str = "openAE doesn't know this session's chat.";
    let kit = Kit::of(&asked.tool);
    let (tool, arguments) = (asked.tool.as_str(), &asked.arguments);
    match asked.reply {
        Reply::Consent(reply) => {
            let allow_all = caller.as_ref().is_some_and(|caller| caller.allow_all);
            let consent = match &caller {
                Some(caller) => match kit {
                    // The user is asked for good when it comes to it.
                    Kit::Tabs | Kit::ThisChat | Kit::Worktrees | Kit::Agents => {
                        Task::ready(Consent::Free)
                    }
                    Kit::GitHub => github::consent(caller, tool, arguments, cx),
                    Kit::Chats => chats::consent(store, caller, tool, arguments, cx),
                    Kit::Browser => Task::ready(browser::consent(caller, tool, arguments, cx)),
                    Kit::Terminals => Task::ready(terminals::consent(caller, tool, arguments, cx)),
                },
                None => Task::ready(Consent::Refused(NO_CHAT.to_owned())),
            };
            cx.background_executor()
                .spawn(async move {
                    let consent = match consent.await {
                        // They said yes to all of it with the chat's mode.
                        // What openAE refuses stays refused.
                        Consent::Ask { .. } if allow_all => Consent::Free,
                        consent => consent,
                    };
                    let _ = reply.try_send(consent);
                })
                .detach();
        }
        Reply::Answer(reply) => {
            if let Some(caller) = &caller {
                links::rename(caller, cx);
            }
            let given = match &caller {
                Some(caller) => match kit {
                    Kit::ThisChat => conversation::call(store, caller, arguments, cx),
                    Kit::Worktrees => worktrees::call(store, caller, arguments, cx),
                    Kit::Tabs => tabs::call(caller, tool, arguments, cx),
                    Kit::GitHub => github::call(caller, tool, arguments, cx),
                    Kit::Chats => chats::call(store, caller, tool, arguments, cx),
                    Kit::Agents => agents::call(store, caller, tool, arguments, cx),
                    Kit::Browser => browser::call(caller, tool, arguments, cx),
                    Kit::Terminals => terminals::call(caller, tool, arguments, cx),
                },
                None => Task::ready(ToolAnswer::failed(NO_CHAT)),
            };
            cx.background_executor()
                .spawn(async move {
                    let _ = reply.try_send(given.await);
                })
                .detach();
        }
        // Only a site can be allowed ahead of time.
        Reply::Remember => {
            if let Some(caller) = caller.filter(|_| kit == Kit::Browser) {
                browser::remember(&caller, tool, arguments, cx);
            }
        }
    }
}
