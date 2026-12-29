use std::io::Write;
use std::path::PathBuf;

use crate::events::{AgentEvent, mode_for_new_chats_with_default};

use super::data::{antigravity_modes, parse_models, parse_modes, parse_session_list, split_effort};
use super::events::{handle_server_request, handle_session_update, usage_from_prompt};
use super::*;
use crate::events::ModeAccess;
use serde_json::json;

struct SharedWriter(Arc<Mutex<Vec<u8>>>);

impl Write for SharedWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn test_session(id: &str) -> (Arc<Session>, Receiver<SessionUpdate>, Arc<Mutex<Vec<u8>>>) {
    let (tx, rx) = crossbeam_channel::unbounded();
    let output = Arc::new(Mutex::new(Vec::new()));
    let session = Arc::new(Session {
        id: Mutex::new(id.to_string()),
        writer: Mutex::new(Some(Box::new(SharedWriter(output.clone())))),
        child: Mutex::new(None),
        pending: Mutex::new(HashMap::new()),
        next_id: AtomicI64::new(1),
        state: Mutex::new(SessionState {
            alive: true,
            directory: PathBuf::from("."),
            setup: SessionSetup::default(),
            streaming: None,
            prompt_active: false,
            pending: Vec::new(),
            next_request: 0,
            replay: Vec::new(),
            loading_replay: false,
            last_stderr: VecDeque::new(),
            model: Some("gemini-helium".to_string()),
            mode: Some("default".to_string()),
            effort_levels: Vec::new(),
            effort_model: None,
            catalog_pending: false,
            reported_title: None,
        }),
        catalog: Arc::new(Mutex::new(CatalogState::default())),
        tx,
        stop: std::sync::atomic::AtomicBool::new(false),
    });
    (session, rx, output)
}

fn test_harness(session: &Arc<Session>) -> AntigravityHarness {
    let (tx, rx) = crossbeam_channel::unbounded();
    let mut sessions = HashMap::new();
    sessions.insert(session.id(), session.clone());
    AntigravityHarness {
        tx,
        rx,
        sessions: Mutex::new(sessions),
        directories: Mutex::new(HashMap::new()),
        catalog: Arc::clone(&session.catalog),
        tools: None,
        disable_telemetry: std::sync::atomic::AtomicBool::new(false),
    }
}

fn written_messages(output: &Arc<Mutex<Vec<u8>>>) -> Vec<Value> {
    String::from_utf8_lossy(&output.lock())
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn session_ref(session: &Session) -> SessionRef {
    SessionRef {
        provider_session_id: session.id(),
    }
}

fn events_of(rx: &Receiver<SessionUpdate>, session: &Session) -> Vec<AgentEvent> {
    let id = session.id();
    let mut events = Vec::new();
    while let Ok(update) = rx.try_recv() {
        if update.session.provider_session_id == id {
            events.push(update.event);
        }
    }
    events
}

#[test]
fn parses_antigravity_models_with_efforts() {
    let text = "Fetching available models...\n\
gemini-helium-high\tGemini Helium (High)\n\
gemini-helium-xhigh\tGemini Helium (XHigh)\n\
gemini-helium-medium\tGemini Helium (Medium)\n\
gemini-helium-low\tGemini Helium (Low)\n\
gemini-4-hydrogen-high\tGemini Hydrogen (High)\n";
    let (models, efforts, default) = parse_models(text);
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].model_id, "gemini-helium");
    assert_eq!(models[0].name, "Gemini Helium");
    assert_eq!(models[0].provider_id, "google");
    assert_eq!(models[1].model_id, "gemini-4-hydrogen");
    assert_eq!(efforts[0].levels, vec!["low", "medium", "high", "xhigh"]);
    assert_eq!(efforts[1].levels, vec!["high"]);
    assert_eq!(default.as_deref(), Some("gemini-helium"));
}

#[test]
fn splits_flat_model_ids_at_effort_suffix() {
    assert_eq!(
        split_effort("gemini-helium-xhigh"),
        ("gemini-helium", Some("xhigh"))
    );
    assert_eq!(split_effort("gemini-helium"), ("gemini-helium", None));
}

#[test]
fn antigravity_modes_have_known_access_and_full() {
    let modes = antigravity_modes();
    let ids: Vec<&str> = modes.iter().map(|mode| mode.id.as_str()).collect();
    assert_eq!(ids, vec!["default", "accept-edits", "auto", "plan", "full"]);
    assert_eq!(modes[0].access, Some(ModeAccess::Ask));
    assert_eq!(modes[3].access, Some(ModeAccess::ReadOnly));
    assert_eq!(modes[4].access, Some(ModeAccess::Full));
    assert_eq!(modes[4].name, "Full access");
}

#[test]
fn reads_official_modes_and_requests_default_not_full() {
    let modes = json!({
        "currentModeId": "auto",
        "availableModes": [
            { "id": "default", "name": "Default", "description": "Ask" },
            { "id": "accept-edits", "name": "Accept edits", "description": "Edits" },
            { "id": "auto", "name": "Auto", "description": "Safe" },
            { "id": "plan", "name": "Plan", "description": "Plan" }
        ]
    });
    let (parsed, current) = parse_modes(&modes).expect("modes");
    assert_eq!(current, "auto");
    assert_eq!(parsed.len(), 5);
    assert_eq!(parsed[3].id, "plan");
    assert_eq!(parsed[4].id, "full");
    let picked = mode_for_new_chats_with_default(&parsed, Some(&current), None).unwrap();
    assert_eq!(picked.id, "auto");
    let fallback_modes = antigravity_modes();
    let fallback = mode_for_new_chats_with_default(&fallback_modes, Some("default"), None).unwrap();
    assert_eq!(fallback.id, "default");
    assert_ne!(fallback.access, Some(ModeAccess::Full));
    let missing =
        mode_for_new_chats_with_default(&fallback_modes, Some("not-a-mode"), None).unwrap();
    assert_ne!(missing.access, Some(ModeAccess::Full));
}

#[test]
fn loading_session_mode_and_mode_updates_do_not_change_provider_default() {
    let (session, _rx, _output) = test_session("s1");
    {
        let mut catalog = session.catalog.lock();
        catalog.catalog = Some(Catalog {
            agents: antigravity_modes(),
            default_agent: Some("default".to_string()),
            ..Catalog::default()
        });
        catalog.modes = Some(antigravity_modes());
        catalog.default_agent = Some("default".to_string());
    }
    let response = json!({
        "modes": {
            "currentModeId": "accept-edits",
            "availableModes": [
                { "id": "default", "name": "Default" },
                { "id": "accept-edits", "name": "Accept edits" },
                { "id": "plan", "name": "Plan" }
            ]
        }
    });
    {
        let mut state = session.state.lock();
        session.apply_modes(&mut state, &response, false);
        assert_eq!(state.mode.as_deref(), Some("accept-edits"));
    }
    assert_eq!(
        session.catalog.lock().default_agent.as_deref(),
        Some("default")
    );
    handle_session_update(
        &json!({
            "sessionId": "s1",
            "update": { "sessionUpdate": "current_mode_update", "currentModeId": "plan" }
        }),
        &session,
    );
    assert_eq!(session.state.lock().mode.as_deref(), Some("plan"));
    assert_eq!(
        session.catalog.lock().default_agent.as_deref(),
        Some("default")
    );
}

#[test]
fn full_auto_answers_tool_permissions_and_switching_off_restores_prompting() {
    let (session, rx, output) = test_session("s1");
    let harness = std::sync::Arc::new(test_harness(&session));
    let full = super::data::full_mode();
    harness.set_agent(&session_ref(&session), &full).unwrap();
    assert_eq!(session.state.lock().mode.as_deref(), Some("full"));
    assert!(written_messages(&output).is_empty());
    let params = json!({
        "sessionId": "s1",
        "toolCall": { "title": "Run command", "kind": "execute" },
        "options": [
            { "optionId": "allow1", "kind": "allow_once" },
            { "optionId": "deny1", "kind": "reject_once" }
        ]
    });
    handle_server_request(&json!(7), "session/request_permission", &params, &session);
    let written = written_messages(&output);
    assert_eq!(written.len(), 1);
    assert_eq!(written[0]["id"], 7);
    assert_eq!(written[0]["result"]["outcome"]["outcome"], "selected");
    assert_eq!(written[0]["result"]["outcome"]["optionId"], "allow1");
    assert!(session.state.lock().pending.is_empty());
    assert!(events_of(&rx, &session).is_empty());

    // Elicitations are never auto-answered, even in Full access.
    handle_server_request(
        &json!(8),
        "elicitation/create",
        &json!({
            "mode": "url",
            "url": "https://example.com",
            "sessionId": "s1"
        }),
        &session,
    );
    let written = written_messages(&output);
    assert_eq!(written.len(), 2);
    assert_eq!(written[1]["result"]["action"], "decline");

    // Switching back to Auto sends session/set_mode and prompts again.
    let auto = AgentKindRef {
        id: "auto".to_string(),
        name: "Auto".to_string(),
        description: String::new(),
        access: Some(ModeAccess::Auto),
    };
    let actor = harness.clone();
    let session_for_switch = session.clone();
    let auto_for_switch = auto.clone();
    let switch = std::thread::spawn(move || {
        actor.set_agent(&session_ref(&session_for_switch), &auto_for_switch)
    });
    loop {
        let sender = {
            let mut pending = session.pending.lock();
            let id = *pending.keys().next().unwrap_or(&0);
            if id != 0 { pending.remove(&id) } else { None }
        };
        if let Some(sender) = sender {
            let _ = sender.send(Ok(json!({})));
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    switch.join().unwrap().unwrap();
    assert_eq!(session.state.lock().mode.as_deref(), Some("auto"));
    let written = written_messages(&output);
    let last = written.last().unwrap();
    assert_eq!(last["method"], "session/set_mode");
    assert_eq!(last["params"]["modeId"], "auto");

    let before = written.len();
    handle_server_request(&json!(9), "session/request_permission", &params, &session);
    assert_eq!(written_messages(&output).len(), before);
    assert_eq!(session.state.lock().pending.len(), 1);
    assert!(
        events_of(&rx, &session)
            .iter()
            .any(|event| matches!(event, AgentEvent::PermissionAsked(_)))
    );
}

#[test]
fn reads_title_and_time_from_session_list() {
    let response = json!({
        "sessions": [
            {
                "sessionId": "s1",
                "title": "Named",
                "updatedAt": "2026-12-29T12:00:00Z"
            },
            { "sessionId": "s2" }
        ]
    });
    let list = parse_session_list(&response);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].title, "Named");
    assert!(list[0].named);
    assert_eq!(list[1].title, "Antigravity session");
    assert!(!list[1].named);
}

#[test]
fn reads_turn_usage_from_prompt_meta() {
    let response = json!({
        "_meta": {
            "antigravity": {
                "turnUsage": {
                    "inputTokens": 100,
                    "outputTokens": 20,
                    "thinkingTokens": 5,
                    "cacheReadTokens": 30
                }
            }
        }
    });
    let usage = usage_from_prompt(&response).expect("usage");
    assert_eq!(usage.tokens.input, 100);
    assert_eq!(usage.tokens.output, 20);
    assert_eq!(usage.tokens.reasoning, 5);
    assert_eq!(usage.tokens.cache_read, 30);
    assert!(usage.tokens_of_turn);
    assert!(usage_from_prompt(&json!({})).is_none());
}
