//! Asking a Codex thread something on the side: a copy of it that is never
//! stored answers, read only and without a machine to run anything on. A new
//! thread like that writes titles.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::wire::text_of;
use super::{CodexHarness, Shared};
use crate::aside::{self, GiveUp, LOOK};
use crate::events::SessionRef;
use crate::harness::{HarnessError, SessionSetup};
use crate::titles;

/// What happened in a copy that was asked something.
pub(super) enum Heard {
    /// It said something; the last of it is the answer.
    Said(String),
    /// Its turn is over, with why when it failed.
    Over(Option<String>),
    /// It wants to do something instead of answering.
    Acts,
}

/// Passes on what happens in a copy. False when `thread_id` is none.
pub(super) fn heard(shared: &Shared, thread_id: &str, method: &str, params: &Value) -> bool {
    let state = shared.state.lock();
    let Some(listener) = state.asides.get(thread_id) else {
        return false;
    };
    if let Some(heard) = read(method, params) {
        let _ = listener.send(heard);
    }
    true
}

fn read(method: &str, params: &Value) -> Option<Heard> {
    let kind = text_of(params.pointer("/item/type"));
    match method {
        "item/completed" if kind == Some("agentMessage") => {
            text_of(params.pointer("/item/text")).map(|text| Heard::Said(text.to_string()))
        }
        "item/started" => {
            const TALK: [&str; 5] = [
                "userMessage",
                "agentMessage",
                "reasoning",
                "contextCompaction",
                "hookPrompt",
            ];
            (!kind.is_some_and(|kind| TALK.contains(&kind))).then_some(Heard::Acts)
        }
        "turn/completed" => Some(Heard::Over(
            (text_of(params.pointer("/turn/status")) != Some("completed")).then(|| {
                text_of(params.pointer("/turn/error/message"))
                    .unwrap_or("Codex stopped before it answered")
                    .to_string()
            }),
        )),
        _ => None,
    }
}

pub(super) fn ask(
    codex: &CodexHarness,
    session: &SessionRef,
    directory: &Path,
    setup: &SessionSetup,
    prompt: &str,
    give_up: &GiveUp,
) -> Result<String, HarnessError> {
    let mut params = Map::new();
    params.insert("threadId".to_string(), json!(session.provider_session_id));
    params.insert("cwd".to_string(), json!(directory.to_string_lossy()));
    params.insert("ephemeral".to_string(), json!(true));
    params.insert("excludeTurns".to_string(), json!(true));
    params.insert("sandbox".to_string(), json!("read-only"));
    params.insert("approvalPolicy".to_string(), json!("never"));
    // A copy would start with the model of the user's config, not with the
    // thread's.
    let reported = {
        let state = codex.shared.state.lock();
        let thread = state.threads.get(&session.provider_session_id);
        thread.and_then(|thread| thread.reported_model.clone())
    };
    let model = setup
        .model
        .as_ref()
        .map(|model| model.model_id.clone())
        .filter(|id| !id.is_empty())
        .or_else(|| codex.instead_of(reported.as_deref()))
        .or(reported);
    if let Some(model) = &model {
        params.insert("model".to_string(), json!(model));
    }
    let copy = codex.rpc("thread/fork", Some(Value::Object(params)))?;
    if text_of(copy.pointer("/thread/id")) == Some(session.provider_session_id.as_str()) {
        return Err(HarnessError::BadResponse(
            "thread/fork returned no copy".to_string(),
        ));
    }
    ask_unstored(codex, &copy, model.as_deref(), prompt, give_up)
}

/// Has Codex write a title for a session that began with `message`, in a
/// thread of its own that is never stored.
pub(super) fn write_title(
    codex: &CodexHarness,
    directory: &Path,
    message: &str,
    give_up: &GiveUp,
) -> Result<Option<String>, HarnessError> {
    let model = codex.ensure_models()?.small().map(str::to_string);
    let mut params = json!({
        "cwd": directory.to_string_lossy(),
        "ephemeral": true,
        "sandbox": "read-only",
        "approvalPolicy": "never",
        "baseInstructions": titles::RULES,
    });
    if let Some(model) = &model {
        params["model"] = json!(model);
    }
    let thread = codex.rpc("thread/start", Some(params))?;
    let prompt = titles::request(message);
    let answer = ask_unstored(codex, &thread, model.as_deref(), &prompt, give_up)?;
    Ok(titles::cleaned(&answer))
}

/// Asks the thread that was just `opened`, and lets go of it.
fn ask_unstored(
    codex: &CodexHarness,
    opened: &Value,
    model: Option<&str>,
    prompt: &str,
    give_up: &GiveUp,
) -> Result<String, HarnessError> {
    let id = text_of(opened.pointer("/thread/id"))
        .filter(|id| !id.is_empty())
        .ok_or_else(|| HarnessError::BadResponse("Codex opened no thread".to_string()))?
        .to_string();
    // A Codex that doesn't know such threads would have stored this one.
    if opened.pointer("/thread/ephemeral").and_then(Value::as_bool) != Some(true) {
        let _ = codex.rpc("thread/archive", Some(json!({ "threadId": id })));
        return Err(HarnessError::Failed(
            "this version of Codex cannot be asked on the side".to_string(),
        ));
    }
    let (tx, rx) = crossbeam_channel::unbounded();
    codex.shared.state.lock().asides.insert(id.clone(), tx);
    let answered = answer(codex, &id, model, prompt, give_up, &rx);
    codex.shared.state.lock().asides.remove(&id);
    // It is only in memory: nobody listening is the end of it.
    let _ = codex.rpc("thread/unsubscribe", Some(json!({ "threadId": id })));
    answered
}

fn answer(
    codex: &CodexHarness,
    id: &str,
    model: Option<&str>,
    prompt: &str,
    give_up: &GiveUp,
    heard: &crossbeam_channel::Receiver<Heard>,
) -> Result<String, HarnessError> {
    let mut params = json!({
        "threadId": id,
        "input": [{ "type": "text", "text": prompt }],
        // Nowhere to run a command or change a file.
        "environments": [],
    });
    if let Some(effort) = model.and_then(|model| codex.shared.models.lock().quick_effort(model)) {
        params["effort"] = json!(effort);
    }
    let started = codex.rpc("turn/start", Some(params))?;
    let turn = text_of(started.pointer("/turn/id")).unwrap_or_default();
    let mut said = String::new();
    let failed = loop {
        match heard.recv_timeout(LOOK) {
            Ok(Heard::Said(text)) => said = text,
            Ok(Heard::Over(None)) => return aside::answer(&said),
            Ok(Heard::Over(Some(why))) => return Err(HarnessError::Failed(why)),
            Ok(Heard::Acts) => {
                break HarnessError::Failed("it used a tool instead of answering".to_string());
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                if let Err(over) = give_up.check() {
                    break over;
                }
                if codex.shared.writer.lock().is_none() {
                    return Err(HarnessError::Unreachable("Codex stopped".to_string()));
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                break HarnessError::Unreachable("Codex stopped".to_string());
            }
        }
    };
    let _ = codex.rpc(
        "turn/interrupt",
        Some(json!({ "threadId": id, "turnId": turn })),
    );
    Err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_may_talk_but_not_act() {
        let item = |kind: &str| json!({ "item": { "type": kind, "text": "Hello" } });
        assert!(matches!(
            read("item/completed", &item("agentMessage")),
            Some(Heard::Said(text)) if text == "Hello"
        ));
        assert!(read("item/started", &item("reasoning")).is_none());
        for act in ["commandExecution", "fileChange", "mcpToolCall"] {
            assert!(matches!(
                read("item/started", &item(act)),
                Some(Heard::Acts)
            ));
        }
        let over = |turn: Value| match read("turn/completed", &json!({ "turn": turn })) {
            Some(Heard::Over(why)) => why,
            _ => panic!("the turn is over"),
        };
        assert_eq!(over(json!({ "status": "completed" })), None);
        let limit = json!({ "status": "failed", "error": { "message": "usage limit" } });
        assert_eq!(over(limit).as_deref(), Some("usage limit"));
    }
}
