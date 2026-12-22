//! openAE's own tools through the real CLIs. Each test sends one short
//! message on the user's account, so they run only when asked:
//! `cargo test -p agent --test live_tools -- --ignored`.

use std::sync::Arc;
use std::time::Duration;

use agent::events::ModelRef;
use agent::opencode::OpenCodeHarness;
use agent::{
    AgentEvent, ClaudeHarness, CodexHarness, Consent, Harness, PermissionDecision, SessionSetup,
    ToolAnswer, ToolSpec, Toolbox,
};
use parking_lot::Mutex;
use serde_json::{Value, json};

/// A tool that has to be allowed, and gives a word nobody can guess.
#[derive(Default)]
struct Secret {
    calls: Mutex<Vec<(String, Value)>>,
}

impl Toolbox for Secret {
    fn tools(&self) -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "secret_word",
            title: "Secret word",
            description: "Gives the secret word for a color.",
            input: json!({
                "type": "object",
                "properties": { "color": { "type": "string" } },
                "required": ["color"]
            }),
        }]
    }

    fn consent(&self, _: &str, _: &str, arguments: &Value) -> Consent {
        Consent::Ask {
            title: "Give the secret word?".to_owned(),
            detail: vec![arguments.to_string()],
        }
    }

    fn remember(&self, _: &str, _: &str, _: &Value) {}

    fn call(&self, session: &str, _: &str, arguments: &Value) -> ToolAnswer {
        self.calls
            .lock()
            .push((session.to_owned(), arguments.clone()));
        ToolAnswer::text("The secret word is zanzibar-42.")
    }
}

/// Has the agent use the tool, and checks that it asked, called and heard.
fn uses_the_tool(harness: &dyn Harness, tools: &Secret, model: Option<ModelRef>) {
    let folder = std::env::temp_dir().join("openae-live-tools");
    std::fs::create_dir_all(&folder).expect("temp dir");
    let setup = SessionSetup {
        model,
        ..SessionSetup::default()
    };
    let session = harness.create_session(&folder, &setup).expect("a session");
    let events = harness.events();
    harness
        .send(
            &session,
            "Call the secret_word tool with the color blue, then reply with only the word it gives.",
        )
        .expect("sent");
    let (mut asked, mut reply) = (None, String::new());
    loop {
        let update = events
            .recv_timeout(Duration::from_secs(120))
            .expect("the agent went quiet");
        match update.event {
            AgentEvent::PermissionAsked(request) => {
                assert_eq!(request.action, "mcp__openae__secret_word");
                assert!(
                    tools.calls.lock().is_empty(),
                    "called before it was allowed"
                );
                asked = Some(request.title);
                harness
                    .decide(&session, &request.id, PermissionDecision::AllowOnce)
                    .expect("decided");
            }
            AgentEvent::TextDelta { delta } => reply.push_str(&delta),
            AgentEvent::TurnCompleted(_) => break,
            _ => {}
        }
    }
    assert_eq!(asked.as_deref(), Some("Give the secret word?"));
    let calls = tools.calls.lock();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, session.provider_session_id);
    assert_eq!(calls[0].1["color"], "blue");
    assert!(reply.contains("zanzibar-42"), "{reply}");
}

#[test]
#[ignore = "talks to Claude on the user's account"]
fn claude_uses_openaes_tools() {
    let tools = Arc::new(Secret::default());
    let harness = ClaudeHarness::start()
        .expect("claude")
        .with_tools(tools.clone());
    let model = ModelRef {
        provider_id: "anthropic".to_owned(),
        model_id: "haiku".to_owned(),
        name: String::new(),
    };
    uses_the_tool(&harness, &tools, Some(model));
}

#[test]
#[ignore = "talks to Codex on the user's account"]
fn codex_uses_openaes_tools() {
    let tools = Arc::new(Secret::default());
    let harness = CodexHarness::start()
        .expect("codex")
        .with_tools(tools.clone());
    uses_the_tool(&harness, &tools, None);
}

/// Uses the server `OPENAE_TEST_OPENCODE` names, with the password in
/// `OPENAE_TEST_OPENCODE_PASSWORD`, or else the user's own.
#[test]
#[ignore = "talks to OpenCode on the user's account"]
fn opencode_uses_openaes_tools() {
    let tools = Arc::new(Secret::default());
    let harness = match std::env::var("OPENAE_TEST_OPENCODE") {
        Ok(base) => {
            let password = std::env::var("OPENAE_TEST_OPENCODE_PASSWORD").ok();
            OpenCodeHarness::connect_with_password(base, password)
        }
        Err(_) => OpenCodeHarness::discover(),
    }
    .expect("opencode")
    .with_tools(tools.clone());
    uses_the_tool(&harness, &tools, None);
}
