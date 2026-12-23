//! The tools for asking another agent: starting a chat with one, waiting for
//! its answer and writing to it again.
//!
//! It is a chat like the user's own, on show in the list and in a tab. The
//! user is asked with the exact message each time, as it spends their plan,
//! and it is never allowed more than the chat it comes from.

use std::time::{Duration, Instant};

use agent::{Consent, ToolAnswer, ToolSpec};
use gpui_kit::Task;
use gpui_kit::prelude::*;
use serde_json::{Value, json};
use sessions::MessageKind;

use super::tabs::{self, Opening, Placing, Target, placed_input};
use super::terminals::{ending, text, visible};
use super::{Caller, PLAINLY, Place};
use crate::chat::store::{ChatStore, HarnessKind, Progress, Started};

/// How many seconds `chat_wait` waits unless told, and at most.
const WAIT: u64 = 300;
const MOST_WAIT: u64 = 600;
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// How long a chat's title gets.
const LONGEST_TITLE: usize = 60;

pub(super) fn specs() -> Vec<ToolSpec> {
    let chat = json!({
        "type": "string",
        "description": "The chat's id, such as \"a1\", from chat_start."
    });
    vec![
        ToolSpec {
            name: "chat_start",
            title: "Ask another agent",
            description: "Starts a new chat with another agent in this project and sends it a \
                message. The user sees the chat and can join in, and is asked first. Only when \
                they want another agent on something, such as a second opinion or a review; use \
                your own subagents otherwise. It knows nothing of this chat: say all it needs. \
                Returns at once; chat_wait gives its answer.",
            input: placed_input(
                json!({
                    "message": { "type": "string", "description": "What to ask it." },
                    "agent": {
                        "type": "string",
                        "enum": ["claude", "codex", "opencode"],
                        "description": "Which agent. The same as you unless given."
                    },
                    "title": {
                        "type": "string",
                        "description": "A short name for the chat, in the user's language."
                    }
                }),
                &["message", "title"],
            ),
        },
        ToolSpec {
            name: "chat_wait",
            title: "Wait for another agent",
            description: "Waits until the agent of a chat you started is done, and gives its last \
                answer.",
            input: json!({
                "type": "object",
                "properties": {
                    "chat": chat,
                    "seconds": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MOST_WAIT,
                        "description": "How long to wait at most. 300 unless given."
                    }
                },
                "required": ["chat"]
            }),
        },
        ToolSpec {
            name: "chat_send",
            title: "Write to another agent",
            description: "Sends another message in a chat you started. The user is asked first.",
            input: json!({
                "type": "object",
                "properties": {
                    "chat": chat,
                    "message": { "type": "string" }
                },
                "required": ["chat", "message"]
            }),
        },
    ]
}

fn message(arguments: &Value) -> Result<String, String> {
    text(arguments, "message")
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "Give \"message\", what to ask.".to_owned())
}

fn title(arguments: &Value) -> Result<String, String> {
    let title = text(arguments, "title").unwrap_or_default();
    let title = visible(&title.split_whitespace().collect::<Vec<_>>().join(" "));
    if title.is_empty() {
        return Err("Give \"title\", a short name for the chat.".to_owned());
    }
    Ok(title.chars().take(LONGEST_TITLE).collect())
}

fn agent(store: &ChatStore, caller: &Caller, arguments: &Value) -> Result<HarnessKind, String> {
    match text(arguments, "agent").filter(|agent| !agent.is_empty()) {
        Some(agent) => HarnessKind::from_id(agent)
            .ok_or_else(|| "\"agent\" is \"claude\", \"codex\" or \"opencode\".".to_owned()),
        None => Ok(store.harness_of_conversation(&caller.conversation)),
    }
}

fn started<'a>(
    store: &'a ChatStore,
    caller: &Caller,
    arguments: &Value,
) -> Result<&'a Started, String> {
    let handle = text(arguments, "chat").unwrap_or_default().trim();
    store
        .started_by(&caller.conversation, handle)
        .ok_or_else(|| {
            format!(
                "You started no chat \"{}\" since openAE was opened.",
                visible(handle)
            )
        })
}

/// Whether the user has to agree first, and to what exactly.
pub(super) fn consent(
    store: &ChatStore,
    caller: &Caller,
    tool: &str,
    arguments: &Value,
) -> Consent {
    let asks = || {
        let shown = |message: String| message.lines().map(visible).collect::<Vec<_>>();
        Ok::<_, String>(match tool {
            "chat_start" => {
                let kind = agent(store, caller, arguments)?;
                store.may_start(&caller.conversation, kind)?;
                Consent::Ask {
                    title: format!(
                        "Start a chat with {} called \u{201c}{}\u{201d}?",
                        kind.label(),
                        title(arguments)?
                    ),
                    detail: shown(message(arguments)?),
                }
            }
            "chat_send" => Consent::Ask {
                title: format!(
                    "Send this in the chat \u{201c}{}\u{201d}?",
                    started(store, caller, arguments)?.title
                ),
                detail: shown(message(arguments)?),
            },
            _ => Consent::Free,
        })
    };
    asks().unwrap_or_else(Consent::Refused)
}

/// Does what was asked.
pub(super) fn call(
    store: &mut ChatStore,
    caller: &Caller,
    tool: &str,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Task<ToolAnswer> {
    let done = match tool {
        "chat_start" => start(store, caller, arguments, cx),
        "chat_wait" => started(store, caller, arguments)
            .cloned()
            .map(|started| wait(started, arguments, cx)),
        "chat_send" => send(store, caller, arguments, cx),
        _ => Err(format!("openAE has no tool called {tool}.")),
    };
    done.unwrap_or_else(|why| Task::ready(ToolAnswer::failed(why)))
}

fn start(
    store: &mut ChatStore,
    caller: &Caller,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Result<Task<ToolAnswer>, String> {
    let kind = agent(store, caller, arguments)?;
    let (title, message) = (title(arguments)?, message(arguments)?);
    let mut to = Placing::read(arguments)?;
    if to.of.is_none() {
        to.place.get_or_insert(Place::Tab);
    }
    store.may_start(&caller.conversation, kind)?;
    let ready = store.when_ready(kind, cx);
    let by = caller.conversation.clone();
    Ok(cx.spawn(async move |this, cx| {
        if let Err(why) = ready.await {
            return ToolAnswer::failed(why);
        }
        let begun = this.update(cx, |store, cx| {
            let started = store.start_for_agent(&by, kind, title, &message, cx)?;
            let target = Target::Chat {
                conversation: started.conversation.clone(),
                title: started.title.clone(),
            };
            let opened = tabs::open(&by, Opening { target, to }, cx);
            Ok::<_, String>((started, opened))
        });
        match begun {
            Ok(Ok((started, opened))) => {
                // Where its tab is matters less than that it has begun.
                opened.await;
                ToolAnswer::text(format!(
                    "{} is at work in the new chat \"{}\", which you call {}. chat_wait gives its \
                     answer.\n{PLAINLY}",
                    kind.label(),
                    started.title,
                    started.handle
                ))
            }
            Ok(Err(why)) => ToolAnswer::failed(why),
            Err(_) => ToolAnswer::failed(super::GONE),
        }
    }))
}

fn send(
    store: &mut ChatStore,
    caller: &Caller,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Result<Task<ToolAnswer>, String> {
    let started = started(store, caller, arguments)?.clone();
    store.send_for_agent(&caller.conversation, &started, &message(arguments)?, cx)?;
    Ok(Task::ready(ToolAnswer::text(
        "Sent. chat_wait gives its answer.",
    )))
}

fn wait(started: Started, arguments: &Value, cx: &mut Context<ChatStore>) -> Task<ToolAnswer> {
    let seconds = arguments
        .get("seconds")
        .and_then(Value::as_u64)
        .unwrap_or(WAIT)
        .clamp(1, MOST_WAIT);
    cx.spawn(async move |this, cx| {
        let began = Instant::now();
        let failed = loop {
            let progress = this.read_with(cx, |store, _| store.progress(&started.conversation));
            let over = began.elapsed() >= Duration::from_secs(seconds);
            match progress {
                Err(_) => return ToolAnswer::failed(super::GONE),
                Ok(Progress::Done) => break None,
                Ok(Progress::Failed(why)) => break Some(why),
                Ok(Progress::Waiting) => {
                    return ToolAnswer::text(format!(
                        "It waits for the user, to answer a question or allow something in the \
                         chat \"{}\". Tell them, and wait again once they have.",
                        started.title
                    ));
                }
                Ok(Progress::Working) if over => {
                    return ToolAnswer::text(format!("Still at work after {seconds} seconds."));
                }
                Ok(Progress::Working) => {}
            }
            cx.background_executor().timer(LOOK_EVERY).await;
        };
        let said = this.read_with(cx, |store, _| store.said_so_far(&started.conversation));
        let Ok(said) = said else {
            return ToolAnswer::failed(super::GONE);
        };
        let messages = match said.recv().await {
            Ok(Ok(messages)) => messages,
            _ => return ToolAnswer::failed("Its answer couldn't be read."),
        };
        // Only what it said since it was last written to.
        let said: Vec<String> = messages
            .iter()
            .rev()
            .take_while(|message| message.kind != MessageKind::User)
            .filter(|message| message.kind == MessageKind::Assistant)
            .map(|message| message.text.clone())
            .collect();
        let answer: Vec<String> = said
            .iter()
            .rev()
            .flat_map(|text| text.lines().map(str::to_owned))
            .collect();
        let answer = ending(&answer);
        match failed {
            None => ToolAnswer::text(format!("Its answer:\n---\n{answer}")),
            Some(why) => ToolAnswer::failed(format!(
                "It stopped before it was done{}.\n---\n{answer}",
                why.map(|why| format!(": {why}")).unwrap_or_default()
            )),
        }
    })
}
