//! openAE's own tools in Codex: offered when a thread starts, and called back
//! over the same connection.
//!
//! Codex asks nobody before it calls one, and its sandbox doesn't reach what
//! the tool does. So openAE asks here, as the thread's mode says.

use std::sync::Arc;

use serde_json::{Value, json};

use super::reader::{first_waiting, hold_own_tool, respond_json};
use super::{OwnToolCall, Shared};
use crate::events::{
    AgentEvent, PermissionDecision, PermissionRequest, SessionLiveStatus, SessionRef, SessionUpdate,
};
use crate::tools::{self, Consent, ToolAnswer, ToolContent, Toolbox};

/// The tools as `thread/start` takes them.
pub(super) fn offer(toolbox: &dyn Toolbox) -> Value {
    toolbox
        .tools()
        .into_iter()
        .map(|tool| {
            json!({
                "type": "function",
                "name": tool.name,
                "description": tool.description,
                "inputSchema": tool.input,
            })
        })
        .collect()
}

/// Handles `item/tool/call`, away from the thread that reads what Codex
/// says. `thread_id` is the conversation it counts for, and `key` the id
/// its request is known by.
pub(super) fn called(
    shared: &Arc<Shared>,
    rpc_id: &Value,
    key: String,
    thread_id: String,
    params: &Value,
) {
    let call = OwnToolCall {
        thread_id,
        tool: params
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        arguments: params.get("arguments").cloned().unwrap_or(json!({})),
    };
    let rpc_id = rpc_id.clone();
    in_background(shared, move |shared| {
        let Some(toolbox) = shared.tools.get() else {
            answer(
                shared,
                &rpc_id,
                ToolAnswer::failed("openAE has no such tool."),
            );
            return;
        };
        let mode = {
            let state = shared.state.lock();
            state
                .threads
                .get(&call.thread_id)
                .map(|thread| thread.mode.clone())
                .unwrap_or_default()
        };
        let consent = toolbox.consent(&call.thread_id, &call.tool, &call.arguments);
        let refusal = match (consent, &mode) {
            (Consent::Refused(why), _) => why,
            (Consent::Free, _) => {
                run(shared, &rpc_id, &call);
                return;
            }
            (Consent::Ask { .. }, mode) if mode.is_full_access() => {
                run(shared, &rpc_id, &call);
                return;
            }
            (Consent::Ask { .. }, mode) if mode.is_read_only() => {
                "This chat is read only, so openAE did not do it.".to_string()
            }
            (Consent::Ask { title, detail }, _) => {
                let request = PermissionRequest {
                    id: key,
                    action: tools::full_name(&call.tool),
                    title,
                    resources: detail,
                };
                if hold_own_tool(shared, &rpc_id, request, call) {
                    return;
                }
                "Nobody is watching this chat to allow it.".to_string()
            }
        };
        answer(shared, &rpc_id, ToolAnswer::failed(refusal));
    });
}

/// The user answered: does what was asked, or tells Codex no.
pub(super) fn decided(
    shared: &Arc<Shared>,
    session: &SessionRef,
    rpc_id: &Value,
    request_id: &str,
    call: OwnToolCall,
    decision: PermissionDecision,
) {
    // Codex says a request is over only once it has the tool's answer, which
    // can take minutes. The card goes now.
    let status = {
        let mut state = shared.state.lock();
        state
            .pending
            .retain(|pending| pending.request.id() != request_id);
        first_waiting(&state, &session.provider_session_id).unwrap_or(SessionLiveStatus::Running)
    };
    for event in [
        AgentEvent::PermissionSettled {
            id: request_id.to_string(),
        },
        AgentEvent::StatusChanged(status),
    ] {
        let _ = shared.tx.send(SessionUpdate {
            session: session.clone(),
            event,
        });
    }
    let rpc_id = rpc_id.clone();
    in_background(shared, move |shared| {
        if decision == PermissionDecision::Deny {
            answer(shared, &rpc_id, ToolAnswer::failed("The user said no."));
            return;
        }
        if decision == PermissionDecision::AllowAlways
            && let Some(toolbox) = shared.tools.get()
        {
            toolbox.remember(&call.thread_id, &call.tool, &call.arguments);
        }
        run(shared, &rpc_id, &call);
    });
}

fn run(shared: &Shared, rpc_id: &Value, call: &OwnToolCall) {
    if let Some(toolbox) = shared.tools.get() {
        let given = toolbox.call(&call.thread_id, &call.tool, &call.arguments);
        answer(shared, rpc_id, given);
    }
}

fn answer(shared: &Shared, rpc_id: &Value, answer: ToolAnswer) {
    let items: Vec<Value> = answer
        .content
        .into_iter()
        .map(|content| match content {
            ToolContent::Text(text) => json!({ "type": "inputText", "text": text }),
            ToolContent::Image { mime, base64 } => json!({
                "type": "inputImage",
                "imageUrl": format!("data:{mime};base64,{base64}"),
            }),
        })
        .collect();
    let _ = respond_json(
        shared,
        rpc_id,
        &json!({ "contentItems": items, "success": !answer.failed }),
    );
}

fn in_background(shared: &Arc<Shared>, work: impl FnOnce(&Arc<Shared>) + Send + 'static) {
    let shared = shared.clone();
    let started = std::thread::Builder::new()
        .name("openae-agent-tool".to_string())
        .spawn(move || work(&shared));
    if let Err(error) = started {
        host::log::error("tools", format_args!("couldn't start a thread: {error}"));
    }
}
