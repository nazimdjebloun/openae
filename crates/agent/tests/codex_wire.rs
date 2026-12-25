//! The Codex app-server mapping, tested against wire shapes transcribed
//! from Codex's generated app-server JSON Schema and the official
//! app-server docs — no live CLI in these tests.

use agent::activity::{ActivityConfidence, ActivityKind, ActivityStatus};
use agent::codex::{
    child_thread_activity, collab_activities, command_activity, default_model, map_notification,
    map_server_request, model_catalog, parse_line, session_summaries, transcript_entries,
};
use agent::events::{
    AgentEvent, PermissionRequest, Question, QuestionField, SessionLiveStatus, TranscriptEntry,
    TurnOutcome,
};

fn value(json: &str) -> serde_json::Value {
    serde_json::from_str(json).expect("test fixture parses")
}

#[test]
fn jsonl_lines_parse_their_json_and_skip_blank_lines() {
    assert_eq!(
        parse_line("{\"id\":1,\"result\":{}}"),
        Some(value("{\"id\":1,\"result\":{}}"))
    );
    assert_eq!(parse_line(""), None);
    assert_eq!(parse_line("   "), None);
    assert_eq!(parse_line("not json"), None);
}

#[test]
fn turn_lifecycle_maps_each_way() {
    let started = map_notification(&value(
        r#"{"method":"turn/started","params":{"threadId":"thr_1","turn":{"id":"turn_1","items":[],"status":"inProgress"}}}"#,
    ))
    .expect("turn start maps");
    assert_eq!(started.session.provider_session_id, "thr_1");
    assert_eq!(started.event, AgentEvent::TurnStarted);

    let completed = map_notification(&value(
        r#"{"method":"turn/completed","params":{"threadId":"thr_1","turn":{"id":"turn_1","items":[],"status":"completed"}}}"#,
    ))
    .expect("turn completion maps");
    assert_eq!(
        completed.event,
        AgentEvent::TurnCompleted(TurnOutcome::Completed)
    );

    let failed = map_notification(&value(
        r#"{"method":"turn/completed","params":{"threadId":"thr_1","turn":{"id":"turn_1","items":[],"status":"failed","error":{"message":"the model failed","codexErrorInfo":"serverOverloaded","additionalDetails":null}}}}"#,
    ))
    .expect("turn failure maps");
    assert_eq!(
        failed.event,
        AgentEvent::TurnCompleted(TurnOutcome::Failed {
            error: agent::events::AgentError::new(
                agent::events::ErrorCategory::ProviderUnavailable,
                "the model failed · the server is overloaded",
            )
        })
    );

    let interrupted = map_notification(&value(
        r#"{"method":"turn/completed","params":{"threadId":"thr_1","turn":{"id":"turn_1","items":[],"status":"interrupted"}}}"#,
    ))
    .expect("turn interruption maps");
    assert_eq!(
        interrupted.event,
        AgentEvent::TurnCompleted(TurnOutcome::Interrupted)
    );
}

#[test]
fn agent_message_item_and_deltas_map_to_text_events() {
    let started = map_notification(&value(
        r#"{"method":"item/started","params":{"threadId":"thr_1","turnId":"turn_1","startedAtMs":1,"item":{"id":"msg_1","type":"agentMessage","text":""}}}"#,
    ))
    .expect("message start maps");
    assert_eq!(started.event, AgentEvent::TextStarted);

    let delta = map_notification(&value(
        r#"{"method":"item/agentMessage/delta","params":{"threadId":"thr_1","turnId":"turn_1","itemId":"msg_1","delta":"Hel"}}"#,
    ))
    .expect("delta maps");
    assert_eq!(
        delta.event,
        AgentEvent::TextDelta {
            delta: "Hel".into()
        }
    );

    let completed = map_notification(&value(
        r#"{"method":"item/completed","params":{"threadId":"thr_1","turnId":"turn_1","completedAtMs":2,"item":{"id":"msg_1","type":"agentMessage","text":"Hello"}}}"#,
    ))
    .expect("message completion maps");
    assert_eq!(completed.event, AgentEvent::TextEnded);
}

#[test]
fn reasoning_item_and_deltas_map_to_thinking_events() {
    let started = map_notification(&value(
        r#"{"method":"item/started","params":{"threadId":"thr_1","turnId":"turn_1","startedAtMs":1,"item":{"id":"reason_1","type":"reasoning","summary":[],"content":[]}}}"#,
    ))
    .expect("reasoning start maps");
    assert_eq!(started.event, AgentEvent::ThinkingStarted);

    let summary_delta = map_notification(&value(
        r#"{"method":"item/reasoning/summaryTextDelta","params":{"threadId":"thr_1","turnId":"turn_1","itemId":"reason_1","summaryIndex":0,"delta":"hmm"}}"#,
    ))
    .expect("summary delta maps");
    assert_eq!(
        summary_delta.event,
        AgentEvent::ThinkingDelta {
            delta: "hmm".into()
        }
    );

    let raw_delta = map_notification(&value(
        r#"{"method":"item/reasoning/textDelta","params":{"threadId":"thr_1","turnId":"turn_1","itemId":"reason_1","contentIndex":0,"delta":"more"}}"#,
    ))
    .expect("raw reasoning delta maps");
    assert_eq!(
        raw_delta.event,
        AgentEvent::ThinkingDelta {
            delta: "more".into()
        }
    );

    let completed = map_notification(&value(
        r#"{"method":"item/completed","params":{"threadId":"thr_1","turnId":"turn_1","completedAtMs":2,"item":{"id":"reason_1","type":"reasoning","summary":["hmm more"],"content":[]}}}"#,
    ))
    .expect("reasoning completion maps");
    assert_eq!(completed.event, AgentEvent::ThinkingEnded);
}

#[test]
fn command_execution_item_maps_to_a_tool_lifecycle() {
    let started = map_notification(&value(
        r#"{"method":"item/started","params":{"threadId":"thr_1","turnId":"turn_1","startedAtMs":1,"item":{"id":"cmd_1","type":"commandExecution","command":"cargo test","cwd":"D:\\proj","status":"inProgress","commandActions":[]}}}"#,
    ))
    .expect("command start maps");
    assert_eq!(
        started.event,
        AgentEvent::ToolStarted {
            id: "cmd_1".into(),
            title: Some("commandExecution".into()),
            summary: "cargo test".into(),
        }
    );

    let progress = map_notification(&value(
        r#"{"method":"item/commandExecution/outputDelta","params":{"threadId":"thr_1","turnId":"turn_1","itemId":"cmd_1","delta":"test result: ok\n"}}"#,
    ))
    .expect("command output maps");
    assert_eq!(
        progress.event,
        AgentEvent::ToolProgress {
            id: "cmd_1".into(),
            summary: "test result: ok".into(),
        }
    );

    let completed = map_notification(&value(
        r#"{"method":"item/completed","params":{"threadId":"thr_1","turnId":"turn_1","completedAtMs":2,"item":{"id":"cmd_1","type":"commandExecution","command":"cargo test","cwd":"D:\\proj","status":"completed","exitCode":0,"aggregatedOutput":"running...\ntest result: ok. 5 passed","commandActions":[]}}}"#,
    ))
    .expect("command completion maps");
    assert_eq!(
        completed.event,
        AgentEvent::ToolCompleted {
            id: "cmd_1".into(),
            ok: true,
            summary: "[about: cargo test]\nrunning...\ntest result: ok. 5 passed".into(),
        }
    );

    let failed = map_notification(&value(
        r#"{"method":"item/completed","params":{"threadId":"thr_1","turnId":"turn_1","completedAtMs":2,"item":{"id":"cmd_2","type":"commandExecution","command":"false","cwd":"D:\\proj","status":"failed","exitCode":1,"aggregatedOutput":null,"commandActions":[]}}}"#,
    ))
    .expect("failed command maps");
    assert_eq!(
        failed.event,
        AgentEvent::ToolCompleted {
            id: "cmd_2".into(),
            ok: false,
            summary: "[about: false]\nexit 1".into(),
        }
    );
}

#[test]
fn file_change_and_mcp_items_map_to_tools() {
    let started = map_notification(&value(
        r#"{"method":"item/started","params":{"threadId":"thr_1","turnId":"turn_1","startedAtMs":1,"item":{"id":"patch_1","type":"fileChange","status":"inProgress","changes":[{"path":"src/a.rs","kind":{"type":"update","move_path":null},"diff":"..."},{"path":"src/b.rs","kind":{"type":"add"},"diff":"..."}]}}}"#,
    ))
    .expect("file change start maps");
    assert_eq!(
        started.event,
        AgentEvent::ToolStarted {
            id: "patch_1".into(),
            title: Some("fileChange".into()),
            summary: "src/a.rs, src/b.rs".into(),
        }
    );

    let completed = map_notification(&value(
        r#"{"method":"item/completed","params":{"threadId":"thr_1","turnId":"turn_1","completedAtMs":2,"item":{"id":"patch_1","type":"fileChange","status":"completed","changes":[{"path":"src/a.rs","kind":{"type":"update","move_path":null},"diff":"..."}]}}}"#,
    ))
    .expect("file change completion maps");
    assert_eq!(
        completed.event,
        AgentEvent::ToolCompleted {
            id: "patch_1".into(),
            ok: true,
            summary: "src/a.rs".into(),
        }
    );

    let mcp = map_notification(&value(
        r#"{"method":"item/started","params":{"threadId":"thr_1","turnId":"turn_1","startedAtMs":1,"item":{"id":"mcp_1","type":"mcpToolCall","server":"github","tool":"listIssues","status":"inProgress","arguments":{"repo":"app"},"result":null,"error":null}}}"#,
    ))
    .expect("mcp call maps");
    assert_eq!(
        mcp.event,
        AgentEvent::ToolStarted {
            id: "mcp_1".into(),
            title: Some("github.listIssues".into()),
            summary: "{\"repo\":\"app\"}".into(),
        }
    );
}

#[test]
fn approval_requests_map_to_permission_requests() {
    let command = map_server_request(&value(
        r#"{"id":12,"method":"item/commandExecution/requestApproval","params":{"threadId":"thr_1","turnId":"turn_1","itemId":"cmd_1","startedAtMs":1,"command":"rm -rf build","cwd":"D:\\proj","reason":null}}"#,
    ))
    .expect("command approval maps");
    assert_eq!(command.session.provider_session_id, "thr_1");
    match command.event {
        AgentEvent::PermissionAsked(PermissionRequest {
            id,
            action,
            title,
            resources,
        }) => {
            assert_eq!(id, "12");
            assert_eq!(action, "commandExecution");
            assert_eq!(title, "rm -rf build");
            assert_eq!(resources, vec!["rm -rf build", "D:\\proj"]);
        }
        other => panic!("expected a permission request, got {other:?}"),
    }

    let file = map_server_request(&value(
        r#"{"id":"req_file","method":"item/fileChange/requestApproval","params":{"threadId":"thr_1","turnId":"turn_1","itemId":"patch_1","startedAtMs":1,"reason":"write outside the workspace","grantRoot":"D:\\shared"}}"#,
    ))
    .expect("file approval maps");
    match file.event {
        AgentEvent::PermissionAsked(request) => {
            assert_eq!(request.id, "req_file");
            assert_eq!(request.action, "fileChange");
            assert_eq!(request.title, "write outside the workspace");
            assert_eq!(request.resources, vec!["D:\\shared"]);
        }
        other => panic!("expected a permission request, got {other:?}"),
    }
}

#[test]
fn user_input_request_maps_to_a_question() {
    let update = map_server_request(&value(
        r#"{"id":15,"method":"item/tool/requestUserInput","params":{"threadId":"thr_1","turnId":"turn_1","itemId":"q_1","isBlocking":true,"autoResolutionMs":null,"questions":[
            {"id":"approach","header":"Approach","question":"Which approach?","options":[{"label":"Fast","description":"ship it"},{"label":"Safe","description":"test it"}]},
            {"id":"note","header":"Note","question":"Anything else?"}
        ]}}"#,
    ))
    .expect("question maps");
    assert_eq!(update.session.provider_session_id, "thr_1");
    match update.event {
        AgentEvent::QuestionAsked(Question { id, title, fields }) => {
            assert_eq!(id, "15");
            assert_eq!(title, "Approach");
            assert_eq!(fields.len(), 2);
            match &fields[0] {
                QuestionField::MultiChoice {
                    key,
                    title,
                    options,
                    required,
                    ..
                } => {
                    assert_eq!(key, "approach");
                    assert_eq!(title, "Which approach?");
                    assert_eq!(options, &vec!["Fast".to_string(), "Safe".to_string()]);
                    assert!(*required);
                }
                other => panic!("expected a choice field, got {other:?}"),
            }
            match &fields[1] {
                QuestionField::Text {
                    key,
                    title,
                    required,
                    ..
                } => {
                    assert_eq!(key, "note");
                    assert_eq!(title, "Anything else?");
                    assert!(*required);
                }
                other => panic!("expected a text field, got {other:?}"),
            }
        }
        other => panic!("expected a question, got {other:?}"),
    }
}

#[test]
fn usage_updates_carry_token_totals() {
    let update = map_notification(&value(
        r#"{"method":"thread/tokenUsage/updated","params":{"threadId":"thr_1","turnId":"turn_1","tokenUsage":{"total":{"inputTokens":120,"outputTokens":30,"cachedInputTokens":80,"cacheWriteInputTokens":5,"reasoningOutputTokens":7,"totalTokens":150},"last":{"inputTokens":10,"outputTokens":3,"cachedInputTokens":5,"cacheWriteInputTokens":0,"reasoningOutputTokens":1,"totalTokens":13},"modelContextWindow":null}}}"#,
    ))
    .expect("usage maps");
    match update.event {
        AgentEvent::UsageUpdated(usage) => {
            assert_eq!(usage.cost_usd, None);
            assert_eq!(usage.tokens.input, 120);
            assert_eq!(usage.tokens.output, 30);
            assert_eq!(usage.tokens.cache_read, 80);
            assert_eq!(usage.tokens.cache_write, 5);
            assert_eq!(usage.tokens.reasoning, 7);
        }
        other => panic!("expected usage, got {other:?}"),
    }
}

#[test]
fn status_changes_and_retry_errors_map_to_live_states() {
    let running = map_notification(&value(
        r#"{"method":"thread/status/changed","params":{"threadId":"thr_1","status":{"type":"active","activeFlags":[]}}}"#,
    ))
    .expect("active status maps");
    assert_eq!(
        running.event,
        AgentEvent::StatusChanged(SessionLiveStatus::Running)
    );

    let idle = map_notification(&value(
        r#"{"method":"thread/status/changed","params":{"threadId":"thr_1","status":{"type":"idle"}}}"#,
    ))
    .expect("idle status maps");
    assert_eq!(
        idle.event,
        AgentEvent::StatusChanged(SessionLiveStatus::Idle)
    );

    let retrying = map_notification(&value(
        r#"{"method":"error","params":{"threadId":"thr_1","turnId":"turn_1","willRetry":true,"error":{"message":"Rate limited","codexErrorInfo":"rateLimitExceeded","additionalDetails":null}}}"#,
    ))
    .expect("retrying error maps");
    match retrying.event {
        AgentEvent::StatusChanged(SessionLiveStatus::Retrying {
            attempt,
            message,
            reason,
            link,
            resets_at,
            category,
        }) => {
            assert_eq!(attempt, 1);
            assert_eq!(
                message,
                "Rate limited · the provider rate-limited the request"
            );
            assert_eq!(reason.as_deref(), Some("rateLimitExceeded"));
            assert_eq!(link, None);
            assert_eq!(resets_at, None);
            assert_eq!(category, agent::events::ErrorCategory::RateLimit);
        }
        other => panic!("expected a retry status, got {other:?}"),
    }

    let object_reason = map_notification(&value(
        r#"{"method":"error","params":{"threadId":"thr_1","turnId":"turn_1","willRetry":true,"error":{"message":"Connection failed","codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":503}}}}}"#,
    ))
    .expect("object reason maps");
    match object_reason.event {
        AgentEvent::StatusChanged(SessionLiveStatus::Retrying { reason, .. }) => {
            assert_eq!(reason.as_deref(), Some("httpConnectionFailed"));
        }
        other => panic!("expected a retry status, got {other:?}"),
    }

    let terminal = map_notification(&value(
        r#"{"method":"error","params":{"threadId":"thr_1","turnId":"turn_1","willRetry":false,"error":{"message":"bad request","codexErrorInfo":"badRequest","additionalDetails":null}}}"#,
    ))
    .expect("a terminal error still surfaces");
    assert_eq!(
        terminal.event,
        AgentEvent::Error(agent::events::AgentError::new(
            agent::events::ErrorCategory::InvalidRequest,
            "bad request · the provider rejected the request",
        ))
    );
}

#[test]
fn unknown_notifications_and_requests_degrade_to_nothing() {
    assert_eq!(
        map_notification(&value(
            r#"{"method":"item/autoApprovalReview/started","params":{"threadId":"thr_1","turnId":"turn_1"}}"#,
        )),
        None
    );
    assert_eq!(
        map_server_request(&value(
            r#"{"id":1,"method":"mcpServer/elicitation/request","params":{"threadId":"thr_1","serverName":"x","mode":"url","message":"open","url":"https://example.com","elicitationId":"e1"}}"#,
        )),
        None
    );
}

#[test]
fn the_thread_list_maps_to_session_rows() {
    let summaries = session_summaries(&value(
        r#"{"data":[
            {"id":"thr_1","sessionId":"thr_1","preview":"first prompt","ephemeral":false,"modelProvider":"openai","model":"gpt-6.1-sol","createdAt":1,"updatedAt":99,"name":"Fix the harness","status":{"type":"notLoaded"},"turns":[]},
            {"id":"thr_2","sessionId":"thr_2","preview":"plan the migration\nsecond line","ephemeral":false,"modelProvider":"openai","model":null,"createdAt":2,"updatedAt":50,"name":null,"status":{"type":"idle"},"turns":[]},
            {"id":"thr_3","sessionId":"thr_3","preview":"","ephemeral":false,"modelProvider":"openai","model":null,"createdAt":3,"updatedAt":40,"name":null,"status":{"type":"notLoaded"},"turns":[]}
        ]}"#,
    ));
    assert_eq!(summaries.len(), 3);
    assert_eq!(summaries[0].title, "Fix the harness");
    assert_eq!(summaries[0].agent, None);
    assert_eq!(summaries[0].cost_usd, None);
    assert_eq!(summaries[0].updated_unix, Some(99.0));
    let model = summaries[0].model.as_ref().expect("model row");
    assert_eq!(model.provider_id, "openai");
    assert_eq!(model.model_id, "gpt-6.1-sol");
    assert_eq!(summaries[1].title, "plan the migration");
    assert_eq!(summaries[1].updated_unix, Some(50.0));
    assert_eq!(summaries[2].title, "Untitled");
}

#[test]
fn persisted_items_map_to_transcript_entries() {
    let entries = transcript_entries(&value(
        r#"{"data":[
            {"turnId":"turn_1","item":{"id":"i1","type":"userMessage","content":[{"type":"text","text":"fix the build","text_elements":[]}]}},
            {"turnId":"turn_1","item":{"id":"i2","type":"reasoning","summary":["let me look"],"content":[]}},
            {"turnId":"turn_1","item":{"id":"i3","type":"agentMessage","text":"on it"}},
            {"turnId":"turn_1","item":{"id":"i4","type":"commandExecution","command":"cargo build","cwd":"D:\\proj","status":"completed","exitCode":0,"aggregatedOutput":"ok","commandActions":[]}},
            {"turnId":"turn_1","item":{"id":"i5","type":"fileChange","status":"completed","changes":[{"path":"src/a.rs","kind":{"type":"update","move_path":null},"diff":""}]}},
            {"turnId":"turn_1","item":{"id":"i6","type":"mcpToolCall","server":"github","tool":"listIssues","status":"failed","arguments":{},"result":null,"error":{"message":"forbidden"}}}
        ]}"#,
    ));
    assert_eq!(
        entries,
        vec![
            TranscriptEntry::User {
                text: "fix the build".into()
            },
            TranscriptEntry::Reasoning {
                text: "let me look".into()
            },
            TranscriptEntry::AssistantText {
                text: "on it".into()
            },
            TranscriptEntry::Tool {
                id: "i4".into(),
                name: "commandExecution".into(),
                ok: Some(true),
                summary: "[about: cargo build]\nok".into(),
            },
            TranscriptEntry::Tool {
                id: "i5".into(),
                name: "fileChange".into(),
                ok: Some(true),
                summary: "src/a.rs".into(),
            },
            TranscriptEntry::Tool {
                id: "i6".into(),
                name: "github.listIssues".into(),
                ok: Some(false),
                summary: "forbidden".into(),
            },
        ]
    );
}

#[test]
fn turns_and_thread_read_history_map_like_the_item_list() {
    let from_turns = transcript_entries(&value(
        r#"{"data":[{"id":"turn_1","status":"completed","items":[
            {"id":"u1","type":"userMessage","content":[{"type":"text","text":"hello"}]},
            {"id":"a1","type":"agentMessage","text":"hi there"}
        ]}]}"#,
    ));
    assert_eq!(
        from_turns,
        vec![
            TranscriptEntry::User {
                text: "hello".into()
            },
            TranscriptEntry::AssistantText {
                text: "hi there".into()
            },
        ]
    );

    let from_read = transcript_entries(&value(
        r#"{"thread":{"id":"thr_1","turns":[{"id":"turn_1","items":[
            {"id":"u1","type":"userMessage","content":[{"type":"text","text":"hello"}]}
        ]}]}}"#,
    ));
    assert_eq!(
        from_read,
        vec![TranscriptEntry::User {
            text: "hello".into()
        }]
    );
}

#[test]
fn model_list_maps_to_the_model_picker() {
    let models = model_catalog(&value(
        r#"{"data":[
            {"id":"gpt-6-luna","model":"gpt-6-luna","displayName":"GPT-6-Luna","hidden":false,"description":"fast","defaultReasoningEffort":"medium","supportedReasoningEfforts":[],"isDefault":true},
            {"id":"hidden-model","model":"hidden-model","displayName":"Hidden","hidden":true,"description":"","defaultReasoningEffort":"medium","supportedReasoningEfforts":[],"isDefault":false}
        ],"nextCursor":null}"#,
    ));
    assert_eq!(
        models,
        vec![agent::events::ModelRef {
            provider_id: "openai".into(),
            model_id: "gpt-6-luna".into(),
            name: "GPT-6-Luna".into(),
        }]
    );
}

#[test]
fn model_list_default_is_the_unhidden_is_default_model() {
    let response = value(
        r#"{"data":[
            {"id":"gpt-5.6-luna","model":"gpt-5.6-luna","displayName":"GPT-5.6-Luna","hidden":false,"isDefault":false},
            {"id":"gpt-6-luna","model":"gpt-6-luna","displayName":"GPT-6-Luna","hidden":false,"isDefault":true},
            {"id":"hidden-default","model":"hidden-default","displayName":"Hidden","hidden":true,"isDefault":true}
        ]}"#,
    );
    assert_eq!(default_model(&response).as_deref(), Some("gpt-6-luna"));
    assert_eq!(default_model(&value(r#"{"data":[]}"#)), None);
}

#[test]
fn collab_spawn_maps_each_receiver_to_a_subagent_activity() {
    let item = value(
        r#"{"id":"collab_1","type":"collabAgentToolCall","tool":"spawnAgent","status":"inProgress","senderThreadId":"thr_parent","receiverThreadIds":["thr_child"],"prompt":"Research the parser","model":"gpt-5.6-luna","agentsStates":{"thr_child":{"status":"running"}}}"#,
    );
    let activities = collab_activities(&item);
    assert_eq!(activities.len(), 1);
    let activity = &activities[0];
    assert_eq!(activity.id, "codex:thr_child");
    assert_eq!(activity.kind, ActivityKind::Subagent);
    assert_eq!(activity.status, ActivityStatus::Running);
    assert_eq!(activity.model.as_deref(), Some("gpt-5.6-luna"));
    assert!(activity.model_reported);
    assert_eq!(activity.parent_id.as_deref(), Some("thr_parent"));
    assert_eq!(activity.prompt.as_deref(), Some("Research the parser"));
}

#[test]
fn collab_agent_states_carry_the_per_agent_outcome() {
    let item = value(
        r#"{"id":"collab_2","type":"collabAgentToolCall","tool":"wait","status":"completed","senderThreadId":"thr_parent","receiverThreadIds":["thr_child"],"agentsStates":{"thr_child":{"status":"errored","message":"model overloaded"}}}"#,
    );
    let activities = collab_activities(&item);
    assert_eq!(activities[0].status, ActivityStatus::Failed);
    assert_eq!(activities[0].error.as_deref(), Some("model overloaded"));
}

#[test]
fn child_thread_maps_to_a_subagent_activity_with_its_model() {
    let thread = value(
        r#"{"id":"thr_child","parentThreadId":"thr_parent","agentNickname":"Luna","agentRole":"explorer","preview":"look at the wire","model":"gpt-5.6-luna","source":{"subAgent":{"thread_spawn":{}}}}"#,
    );
    let activity = child_thread_activity(&thread).expect("child thread maps");
    assert_eq!(activity.id, "codex:thr_child");
    assert_eq!(activity.title, "Luna");
    assert_eq!(activity.agent_type.as_deref(), Some("explorer"));
    assert_eq!(activity.model.as_deref(), Some("gpt-5.6-luna"));
    assert!(child_thread_activity(&value(r#"{"id":"thr_parent"}"#)).is_none());
}

#[test]
fn a_dev_server_command_becomes_an_inferred_dev_server_activity() {
    let item = value(
        r#"{"id":"cmd_dev","type":"commandExecution","command":"npm run dev","cwd":"D:\\proj","status":"inProgress","aggregatedOutput":"Local: http://localhost:5173/"}"#,
    );
    let activity = command_activity(&item).expect("command maps");
    assert_eq!(activity.id, "codex:cmd:cmd_dev");
    assert_eq!(activity.kind, ActivityKind::DevServer);
    assert_eq!(activity.confidence, ActivityConfidence::Inferred);
    assert_eq!(activity.port, Some(5173));
    assert_eq!(activity.url.as_deref(), Some("http://localhost:5173/"));
    assert!(!activity.can_stop);
}

#[test]
fn a_plain_command_stays_a_process_with_its_exit_code() {
    let item = value(
        r#"{"id":"cmd_test","type":"commandExecution","command":"cargo test","cwd":"D:\\proj","status":"failed","exitCode":101,"aggregatedOutput":"2 tests failed"}"#,
    );
    let activity = command_activity(&item).expect("command maps");
    assert_eq!(activity.kind, ActivityKind::Process);
    assert_eq!(activity.exit_code, Some(101));
    assert_eq!(activity.status, ActivityStatus::Failed);
}
