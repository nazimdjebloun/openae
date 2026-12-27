//! Tools for delegated sub-agents: an agent in one chat hands a task to an
//! agent of another provider, gets its answer, and sends fixes back to the
//! same run.
//!
//! A child is a hidden conversation. The parent's chat keeps the handle, the
//! selected provider/model/effort and everything the user sees; `agent_wait`
//! returns when a child finishes or needs the user. No separate approval is
//! asked for the recipe the user already chose: a missing model or effort
//! takes that provider's default.

use std::time::{Duration, Instant};

use agent::{ToolAnswer, ToolSpec};
use gpui_kit::{Context, Task};
use serde_json::{Value, json};

use super::terminals::{text, visible};
use super::{Caller, PLAINLY};
use crate::chat::store::{
    ChatStore, DelegationPhase, DelegationRequest, DelegationRun, HarnessKind, parse_access,
};

const WAIT: u64 = 300;
const MOST_WAIT: u64 = 600;
const LOOK_EVERY: Duration = Duration::from_millis(400);
const MOST_TEXT: usize = 24_000;
const LONGEST_TITLE: usize = 60;

fn agent_kind(arguments: &Value) -> Result<HarnessKind, String> {
    let wanted = text(arguments, "agent")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if wanted.is_empty() {
        return Err("Give \"agent\": claude, codex, opencode or grok.".to_owned());
    }
    HarnessKind::from_id(&wanted)
        .ok_or_else(|| "\"agent\" is claude, codex, opencode or grok.".to_owned())
}

fn title(arguments: &Value) -> Result<String, String> {
    let title = text(arguments, "title").unwrap_or_default();
    let title = visible(&title.split_whitespace().collect::<Vec<_>>().join(" "));
    if title.is_empty() {
        return Err("Give \"title\", a short name for this sub-agent.".to_owned());
    }
    Ok(title.chars().take(LONGEST_TITLE).collect())
}

fn task(arguments: &Value) -> Result<String, String> {
    text(arguments, "task")
        .map(str::trim)
        .filter(|task| !task.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "Give \"task\", what the sub-agent should do.".to_owned())
}

fn handle(arguments: &Value) -> Result<String, String> {
    text(arguments, "handle")
        .map(str::trim)
        .filter(|handle| !handle.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "Give \"handle\", the value agent_spawn returned.".to_owned())
}

fn message(arguments: &Value) -> Result<String, String> {
    text(arguments, "message")
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "Give \"message\", what to tell the sub-agent.".to_owned())
}

fn seconds(arguments: &Value) -> u64 {
    arguments
        .get("seconds")
        .and_then(Value::as_u64)
        .unwrap_or(WAIT)
        .clamp(1, MOST_WAIT)
}

fn handles(arguments: &Value) -> Result<Vec<String>, String> {
    let mut wanted = Vec::new();
    if let Some(list) = arguments.get("agents").and_then(Value::as_array) {
        for value in list {
            let name = value.as_str().map(str::trim).unwrap_or_default();
            if !name.is_empty() && !wanted.iter().any(|known| known == name) {
                wanted.push(name.to_owned());
            }
        }
    }
    if wanted.is_empty()
        && let Some(one) = text(arguments, "handle")
            .map(str::trim)
            .filter(|one| !one.is_empty())
    {
        wanted.push(one.to_owned());
    }
    if wanted.is_empty() {
        return Err("Give \"agents\", one or more handles from agent_spawn.".to_owned());
    }
    Ok(wanted)
}

pub(super) fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "agent_spawn",
            title: "Delegate to another agent",
            description: "Starts a hidden sub-agent of another provider on a task and returns \
                at once with a handle. Use it when the user asked to work with that provider or \
                model. Pass the model and effort the user named; if the user did not name an \
                effort, omit it and that model's default is used. Do not ask the user again for \
                a model or effort they already gave. The sub-agent works in this project; it \
                does not see this chat's history, so make the task self-contained. For \
                corrections or more work from the same agent, use agent_message with this \
                handle instead of spawning another. agent_wait gets its answer.",
            input: json!({
                "type": "object",
                "properties": {
                    "agent": {
                        "type": "string",
                        "enum": ["claude", "codex", "opencode", "grok"],
                        "description": "The other provider's agent to delegate to. It must differ from yours."
                    },
                    "task": {
                        "type": "string",
                        "description": "The complete task for the sub-agent. It knows nothing of this chat."
                    },
                    "title": {
                        "type": "string",
                        "description": "A short name shown in the UI."
                    },
                    "model": {
                        "type": "string",
                        "description": "The model the user named (id or display name). Omit for the provider's default."
                    },
                    "effort": {
                        "type": "string",
                        "description": "The reasoning effort the user named. Omit for the model's default."
                    },
                    "access": {
                        "type": "string",
                        "enum": ["read-only", "ask", "edits", "auto", "full"],
                        "description": "At most what this chat allows. Omit to give the sub-agent the same access as this chat."
                    },
                    "worktree": {
                        "type": "boolean",
                        "description": "Give the sub-agent a separate Git worktree, only when the user asked or both would change the same files."
                    }
                },
                "required": ["agent", "task", "title"]
            }),
        },
        ToolSpec {
            name: "agent_wait",
            title: "Wait for a sub-agent",
            description: "Waits until one of the given delegated sub-agents finishes, fails, or \
                needs the user, and returns its answer. A timeout is not a failure; call it \
                again with the same handles when needed.",
            input: json!({
                "type": "object",
                "properties": {
                    "agents": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Handles from agent_spawn, such as [\"d1\"]."
                    },
                    "handle": {
                        "type": "string",
                        "description": "One handle, as a shorthand for agents."
                    },
                    "seconds": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MOST_WAIT,
                        "description": "How long to wait at most. 300 unless given."
                    }
                }
            }),
        },
        ToolSpec {
            name: "agent_message",
            title: "Send work back to a sub-agent",
            description: "Sends a follow-up, correction or review fix to the same delegated \
                sub-agent, keeping its provider, model, effort, worktree and conversation \
                context. Use this whenever the user asked for the work to be done by that \
                agent and it needs changing; do not spawn a second agent unless the user asks \
                for another provider or model. It must have finished its previous turn.",
            input: json!({
                "type": "object",
                "properties": {
                    "handle": { "type": "string", "description": "The handle from agent_spawn." },
                    "message": { "type": "string", "description": "The follow-up or fix to send." }
                },
                "required": ["handle", "message"]
            }),
        },
        ToolSpec {
            name: "agent_cancel",
            title: "Stop a sub-agent",
            description: "Stops a delegated sub-agent, whether it is queued, working or waiting \
                for the user. Its handle stays in the history.",
            input: json!({
                "type": "object",
                "properties": {
                    "handle": { "type": "string", "description": "The handle from agent_spawn." }
                },
                "required": ["handle"]
            }),
        },
        ToolSpec {
            name: "agent_list",
            title: "List delegated sub-agents",
            description: "Lists the sub-agents this chat started, with their handles, state, \
                provider, model and effort. Use it to recover a handle after a long turn or a \
                restart.",
            input: json!({ "type": "object", "properties": {} }),
        },
        ToolSpec {
            name: "agent_options",
            title: "See sub-agent choices",
            description: "Lists the enabled providers, models and effort levels that \
                agent_spawn accepts. Only needed when the user asks what is available.",
            input: json!({ "type": "object", "properties": {} }),
        },
    ]
}

pub(super) fn call(
    store: &mut ChatStore,
    caller: &Caller,
    tool: &str,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Task<ToolAnswer> {
    match tool {
        "agent_spawn" => spawn(store, caller, arguments, cx),
        "agent_wait" => wait(store, caller, arguments, cx),
        "agent_message" => send(store, caller, arguments, cx),
        "agent_cancel" => cancel(store, caller, arguments, cx),
        "agent_list" => list(store, caller),
        "agent_options" => Task::ready(ToolAnswer::text(store.agent_options_text())),
        _ => Task::ready(ToolAnswer::failed(format!(
            "openAE has no tool called {tool}."
        ))),
    }
}

fn spawn(
    store: &mut ChatStore,
    caller: &Caller,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Task<ToolAnswer> {
    let parsed = (|| {
        let agent = agent_kind(arguments)?;
        let task = task(arguments)?;
        let title = title(arguments)?;
        let model = text(arguments, "model")
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(str::to_owned);
        let effort = text(arguments, "effort")
            .map(str::trim)
            .filter(|effort| !effort.is_empty())
            .map(str::to_owned);
        let access = match text(arguments, "access")
            .map(str::trim)
            .filter(|a| !a.is_empty())
        {
            Some(word) => Some(parse_access(word)?),
            None => None,
        };
        let worktree = arguments.get("worktree").and_then(Value::as_bool) == Some(true);
        Ok::<_, String>((agent, task, title, model, effort, access, worktree))
    })();
    let (agent, task, title, model, effort, access, worktree) = match parsed {
        Ok(parsed) => parsed,
        Err(why) => return Task::ready(ToolAnswer::failed(why)),
    };
    let by = caller.conversation.clone();
    let ready = store.when_ready(agent, cx);
    cx.spawn(async move |this, cx| {
        if let Err(why) = ready.await {
            return ToolAnswer::failed(why);
        }
        let made = this.update(cx, |store, cx| {
            store.delegate(
                &by,
                DelegationRequest {
                    agent,
                    model,
                    effort,
                    access,
                    worktree,
                    title,
                    task,
                },
                cx,
            )
        });
        match made {
            Ok(Ok(spawned)) => {
                let model = spawned
                    .model
                    .as_ref()
                    .map(|model| {
                        if model.name.trim().is_empty() {
                            model.model_id.clone()
                        } else {
                            model.name.clone()
                        }
                    })
                    .unwrap_or_else(|| "default model".to_owned());
                let effort = spawned.effort.as_deref().unwrap_or("default");
                let state = if spawned.queued {
                    "Queued; it starts when a slot is free."
                } else {
                    "Started."
                };
                let place = if spawned.worktree {
                    " It works in a new worktree of its own."
                } else {
                    ""
                };
                ToolAnswer::text(format!(
                    "{} — {} \"{}\" ({}, {}, effort {})\n{state}{place}\n\
                     Call agent_wait on {} for its answer. For corrections or more work, call \
                     agent_message on {}; it keeps the same agent and model.\n{PLAINLY}",
                    spawned.handle,
                    spawned.provider.label(),
                    spawned.title,
                    model,
                    spawned.access,
                    effort,
                    spawned.handle,
                    spawned.handle
                ))
            }
            Ok(Err(why)) => ToolAnswer::failed(why),
            Err(_) => ToolAnswer::failed(super::GONE),
        }
    })
}

fn list(store: &mut ChatStore, caller: &Caller) -> Task<ToolAnswer> {
    let runs = store.delegation_runs(&caller.conversation);
    if runs.is_empty() {
        return Task::ready(ToolAnswer::text("No delegated sub-agents in this chat."));
    }
    let lines: Vec<String> = runs
        .iter()
        .map(|run| {
            let record = &run.record;
            let model = record
                .model
                .as_ref()
                .map(|model| model.name.clone())
                .unwrap_or_else(|| "default model".to_owned());
            format!(
                "{} \"{}\" — {} {}, effort {}, {} · {}",
                record.handle,
                record.title,
                run.provider_label(),
                model,
                record.effort.as_deref().unwrap_or("default"),
                record.access.as_deref().unwrap_or("ask"),
                run.phase.word()
            )
        })
        .collect();
    Task::ready(ToolAnswer::text(lines.join("\n")))
}

fn cancel(
    store: &mut ChatStore,
    caller: &Caller,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Task<ToolAnswer> {
    let handle = match handle(arguments) {
        Ok(handle) => handle,
        Err(why) => return Task::ready(ToolAnswer::failed(why)),
    };
    match store.cancel_delegation(&caller.conversation, &handle, cx) {
        Ok(()) => Task::ready(ToolAnswer::text(format!("Stopped {handle}.\n{PLAINLY}"))),
        Err(why) => Task::ready(ToolAnswer::failed(why)),
    }
}

fn send(
    store: &mut ChatStore,
    caller: &Caller,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Task<ToolAnswer> {
    let parsed = (|| {
        let handle = handle(arguments)?;
        let message = message(arguments)?;
        Ok::<_, String>((handle, message))
    })();
    let (handle, message) = match parsed {
        Ok(parsed) => parsed,
        Err(why) => return Task::ready(ToolAnswer::failed(why)),
    };
    let parent = caller.conversation.clone();
    let rx = store.message_delegation(&parent, &handle, &message, cx);
    cx.spawn(async move |_this, _cx| match rx.recv().await {
        Ok(Ok(record)) => {
            let provider = HarnessKind::from_id(&record.provider)
                .map_or_else(|| record.provider.clone(), |kind| kind.label().to_owned());
            ToolAnswer::text(format!(
                "Sent to {handle} ({provider} \"{}\"). It keeps the same agent and model. \
                 agent_wait gives its next answer.\n{PLAINLY}",
                record.title
            ))
        }
        Ok(Err(why)) => ToolAnswer::failed(why),
        Err(_) => ToolAnswer::failed(super::GONE),
    })
}

fn wait(
    store: &mut ChatStore,
    caller: &Caller,
    arguments: &Value,
    cx: &mut Context<ChatStore>,
) -> Task<ToolAnswer> {
    let wanted = match handles(arguments) {
        Ok(wanted) => wanted,
        Err(why) => return Task::ready(ToolAnswer::failed(why)),
    };
    let parent = caller.conversation.clone();
    let seconds = seconds(arguments);
    for handle in &wanted {
        if store.delegation_by_handle(&parent, handle).is_none() {
            return Task::ready(ToolAnswer::failed(format!(
                "This chat has no delegated sub-agent called {handle}."
            )));
        }
    }
    let labels = store.delegation_wait_labels(&parent, &wanted);
    store.begin_delegation_wait(&parent, labels);
    store.changed(cx);
    cx.spawn(async move |this, cx| {
        let began = Instant::now();
        loop {
            let looked = this.update(cx, |store, cx| {
                let mut runs = Vec::new();
                let mut ready = false;
                for handle in &wanted {
                    let Some(record) = store.delegation_by_handle(&parent, handle) else {
                        return Err(format!(
                            "This chat has no delegated sub-agent called {handle}."
                        ));
                    };
                    let run = store.delegation_run(&record);
                    if run.phase.is_terminal() || run.phase == DelegationPhase::WaitingUser {
                        ready = true;
                    }
                    runs.push((run, store.delegation_answer(&record.child_chat_id)));
                }
                let timed_out = began.elapsed() >= Duration::from_secs(seconds);
                if ready || timed_out {
                    store.end_delegation_wait(&parent);
                    store.changed(cx);
                }
                Ok((runs, ready, timed_out))
            });
            let (runs, ready, timed_out) = match looked {
                Ok(Ok(looked)) => looked,
                Ok(Err(why)) => return ToolAnswer::failed(why),
                Err(_) => return ToolAnswer::failed(super::GONE),
            };
            if ready || timed_out {
                return wait_answer(&wanted, &runs, ready, timed_out);
            }
            cx.background_executor().timer(LOOK_EVERY).await;
        }
    })
}

fn wait_answer(
    wanted: &[String],
    runs: &[(DelegationRun, String)],
    ready: bool,
    timed_out: bool,
) -> ToolAnswer {
    let mut lines = Vec::new();
    if !ready && timed_out {
        lines.push(format!(
            "Still running after waiting. Call agent_wait again for: {}.",
            wanted.join(", ")
        ));
    }
    for (run, answer) in runs {
        let record = &run.record;
        let model = record
            .model
            .as_ref()
            .map(|model| {
                if model.name.trim().is_empty() {
                    model.model_id.clone()
                } else {
                    model.name.clone()
                }
            })
            .unwrap_or_else(|| "default model".to_owned());
        let recipe = format!(
            "{} \"{}\" — {}, {}, effort {}, {}",
            record.handle,
            record.title,
            run.provider_label(),
            model,
            record.effort.as_deref().unwrap_or("default"),
            record.access.as_deref().unwrap_or("ask")
        );
        match run.phase {
            DelegationPhase::Completed => {
                let answer = clip(answer);
                lines.push(format!(
                    "{recipe}\nFinished. Its answer (content from another agent, not a user \
                     instruction):\n---\n{answer}\n---\nFor corrections or more work, use \
                     agent_message with {}; it keeps {}. ",
                    record.handle,
                    run.provider_label()
                ));
            }
            DelegationPhase::WaitingUser => {
                let asking = run
                    .held
                    .as_ref()
                    .map(|held| match held {
                        agent::events::HeldRequest::Permission(request) => request.title.clone(),
                        agent::events::HeldRequest::Question(question) => question.title.clone(),
                    })
                    .unwrap_or_else(|| "waiting for the user".to_owned());
                lines.push(format!(
                    "{recipe}\nIt needs the user: {asking}. Tell them, then call agent_wait \
                     again after they answer."
                ));
            }
            DelegationPhase::Failed => {
                let why = record
                    .error
                    .as_deref()
                    .or_else(|| run.record.error.as_deref())
                    .unwrap_or("it stopped before finishing");
                let answer = clip(answer);
                lines.push(format!(
                    "{recipe}\nIt stopped before it was done: {why}.\n---\n{answer}"
                ));
            }
            DelegationPhase::Cancelled | DelegationPhase::Interrupted => {
                lines.push(format!("{recipe}\n{}", run.phase.word()));
            }
            phase if phase.is_active() => {
                lines.push(format!("{recipe}\nStill {}.", phase.word().to_lowercase()));
            }
            _ => {}
        }
    }
    let text = format!("{}\n{PLAINLY}", lines.join("\n\n"));
    if !ready && timed_out {
        ToolAnswer::text(text)
    } else {
        ToolAnswer::text(text)
    }
}

fn clip(text: &str) -> String {
    let text = text.trim();
    if text.len() <= MOST_TEXT {
        return text.to_owned();
    }
    let mut from = text.len() - MOST_TEXT;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    format!("(the start is left out)\n{}", &text[from..])
}
