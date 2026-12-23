//! Tools openAE itself gives to agents, such as its terminals.
//!
//! The app implements [`Toolbox`]; each provider offers it to its agent over
//! the connection it already has, so there is no port to connect to and a
//! call always says which session made it. Claude Code speaks the Model
//! Context Protocol inside its control messages ([`mcp_reply`]), and OpenCode
//! over a socket openAE opens to it; Codex takes the tools when a thread
//! starts.
//!
//! Whether the user has to agree to a call is the toolbox's to say
//! ([`Toolbox::consent`]), and the provider's permission mode is applied on
//! top.

use serde_json::{Value, json};

/// What the tools are called together, in front of each one's name.
pub const SERVER: &str = "openae";

/// How to use the tools, for agents whose app passes this on.
const GUIDE: &str = "These are the terminals and browser pages of openAE, the app the user talks \
    to you in, and conversation_read, which gives you earlier messages of this chat. The user sees them as tabs. When you tell the user about one, use its name or say \
    \"the terminal\" or \"the page\": the user sees neither tool names, their arguments, nor ids \
    such as p1 or t1.";

/// One tool, as an agent sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSpec {
    /// Its name, such as `terminal_open`.
    pub name: &'static str,
    /// Its name for people.
    pub title: &'static str,
    /// What it does and when to use it, for the agent.
    pub description: &'static str,
    /// Its arguments, as a JSON schema.
    pub input: Value,
}

/// Something a tool gives back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolContent {
    /// Text.
    Text(String),
    /// A picture.
    Image {
        /// Its media type, such as `image/png`.
        mime: &'static str,
        /// Its bytes in base64.
        base64: String,
    },
}

/// What a tool call came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolAnswer {
    /// What the agent gets.
    pub content: Vec<ToolContent>,
    /// The call did not work; `content` says why.
    pub failed: bool,
}

impl ToolAnswer {
    /// A plain answer.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![ToolContent::Text(text.into())],
            failed: false,
        }
    }

    /// Why the call did not work.
    pub fn failed(text: impl Into<String>) -> Self {
        Self {
            failed: true,
            ..Self::text(text)
        }
    }
}

/// Whether the user has to agree to a call first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Consent {
    /// It touches nothing of the user's.
    Free,
    /// Ask, saying exactly what will happen.
    Ask {
        /// What the agent wants to do.
        title: String,
        /// The text it will type, or the address it will open.
        detail: Vec<String>,
    },
    /// It can't be done, whatever the user says.
    Refused(String),
}

/// The tools the app offers. Both calls block, and are made off the UI
/// thread and off the threads that read what providers say.
pub trait Toolbox: Send + Sync {
    /// Every tool.
    fn tools(&self) -> Vec<ToolSpec>;

    /// Whether the user has to agree before `session` calls `tool`.
    fn consent(&self, session: &str, tool: &str, arguments: &Value) -> Consent;

    /// The user agreed for the rest of the session.
    fn remember(&self, session: &str, tool: &str, arguments: &Value);

    /// Does what `session` asked.
    fn call(&self, session: &str, tool: &str, arguments: &Value) -> ToolAnswer;
}

/// The tool an action or tool name means, when it is one of openAE's.
pub fn own_tool(action: &str) -> Option<&str> {
    action
        .strip_prefix("mcp__")?
        .strip_prefix(SERVER)?
        .strip_prefix("__")
}

/// The one of openAE's browser tools that does what a tool of an agent's own
/// browser does. OpenCode comes with one, whose tools are `browser.click` and
/// the like; the chat has the same words for both.
pub fn browser_twin(action: &str) -> Option<&'static str> {
    Some(match action.strip_prefix("mcp__browser__")? {
        "tabs_open" | "open" => "browser_open",
        "tabs_list" => "browser_list",
        "tabs_close" | "close" => "browser_close",
        "tabs_select" | "tabs_focus" => "browser_show",
        "navigate" | "back" | "forward" | "reload" => "browser_navigate",
        "snapshot" | "read" | "text" => "browser_read",
        "click" => "browser_click",
        "fill" | "type" | "select" => "browser_fill",
        "press" => "browser_press",
        "hover" => "browser_hover",
        "scroll" => "browser_scroll",
        "wait" => "browser_wait",
        "screenshot" => "browser_screenshot",
        "console" => "browser_console",
        "network" => "browser_network",
        "evaluate" => "browser_run",
        "upload" => "browser_upload",
        "resize" => "browser_resize",
        "dialog" => "browser_dialog",
        _ => return None,
    })
}

/// The full name of one of openAE's tools, as permission requests carry it.
pub fn full_name(tool: &str) -> String {
    format!("mcp__{SERVER}__{tool}")
}

/// Whether agreeing to `action` can cover the rest of the session. Typing
/// into a terminal can do anything, and files given to a site are out of the
/// user's hands, so each time is asked on its own.
pub fn can_remember(action: &str) -> bool {
    !own_tool(action).is_some_and(|tool| tool.starts_with("terminal_") || tool == "browser_upload")
}

/// Answers one Model Context Protocol message from `session`.
pub(crate) fn mcp_reply(toolbox: &dyn Toolbox, session: &str, message: &Value) -> Value {
    let id = message.get("id").cloned().unwrap_or(json!(0));
    let params = message.get("params").unwrap_or(&Value::Null);
    let method = message.get("method").and_then(Value::as_str);
    let result = match method.unwrap_or_default() {
        "initialize" => json!({
            "protocolVersion": params.get("protocolVersion").cloned()
                .unwrap_or_else(|| json!("2025-06-18")),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") },
            "instructions": GUIDE,
        }),
        "tools/list" => json!({
            "tools": toolbox.tools().iter().map(|tool| json!({
                "name": tool.name,
                "title": tool.title,
                "description": tool.description,
                "inputSchema": tool.input,
            })).collect::<Vec<_>>(),
        }),
        "tools/call" => {
            let tool = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
            mcp_answer(toolbox.call(session, tool, &arguments))
        }
        method if method == "ping" || method.starts_with("notifications/") => json!({}),
        method => {
            return json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("no such method: {method}") },
            });
        }
    };
    mcp_result(&id, result)
}

/// The message that answers request `id` with `result`.
pub(crate) fn mcp_result(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// What a call came to, as the protocol says it.
pub(crate) fn mcp_answer(answer: ToolAnswer) -> Value {
    let content: Vec<Value> = answer
        .content
        .into_iter()
        .map(|content| match content {
            ToolContent::Text(text) => json!({ "type": "text", "text": text }),
            ToolContent::Image { mime, base64 } => {
                json!({ "type": "image", "mimeType": mime, "data": base64 })
            }
        })
        .collect();
    json!({ "content": content, "isError": answer.failed })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo;

    impl Toolbox for Echo {
        fn tools(&self) -> Vec<ToolSpec> {
            vec![ToolSpec {
                name: "echo",
                title: "Echo",
                description: "Says it back.",
                input: json!({ "type": "object" }),
            }]
        }

        fn consent(&self, _: &str, _: &str, _: &Value) -> Consent {
            Consent::Free
        }

        fn remember(&self, _: &str, _: &str, _: &Value) {}

        fn call(&self, session: &str, tool: &str, arguments: &Value) -> ToolAnswer {
            ToolAnswer::text(format!("{session} {tool} {arguments}"))
        }
    }

    #[test]
    fn a_call_reaches_the_tool_with_its_session() {
        let reply = mcp_reply(
            &Echo,
            "s1",
            &json!({
                "id": 7,
                "method": "tools/call",
                "params": { "name": "echo", "arguments": { "a": 1 } }
            }),
        );
        assert_eq!(reply["id"], 7);
        assert_eq!(reply["result"]["isError"], false);
        assert_eq!(reply["result"]["content"][0]["text"], r#"s1 echo {"a":1}"#);
    }

    #[test]
    fn typing_in_a_terminal_is_asked_every_time() {
        assert!(!can_remember("mcp__openae__terminal_write"));
        assert!(!can_remember("mcp__openae__browser_upload"));
        assert!(can_remember("mcp__openae__browser_open"));
        assert!(can_remember("Bash"));
        assert_eq!(own_tool("mcp__other__terminal_write"), None);
    }
}
