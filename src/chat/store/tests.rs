use super::staging::read_live;
use super::started::Draft;
use super::*;
use agent::events::{AgentKindRef, ModelEfforts, TokenCounts, TranscriptItem};
use gpui_kit::{App, TestAppContext};

const TEST_CONVERSATION: &str = "store-test";

#[gpui_kit::test]
fn interrupted_turn_keeps_partial_reply_and_notes_the_stop(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        store.update(cx, |store, cx| {
            for event in [
                AgentEvent::TurnStarted,
                AgentEvent::TextDelta {
                    delta: "Partial reply".to_owned(),
                },
                AgentEvent::ThinkingDelta {
                    delta: "private reasoning".to_owned(),
                },
                AgentEvent::TurnCompleted(TurnOutcome::Interrupted),
            ] {
                store.apply_event_for_test(TEST_CONVERSATION, event, cx);
            }
        });
        let store = store.read(cx);
        let live = store.live(TEST_CONVERSATION).expect("live session");
        assert_eq!(live.status, SessionLiveStatus::Idle);
        assert!(live.streaming_text.is_empty());
        assert!(live.streaming_thinking.is_empty());
        assert!(live.entries.contains(&TranscriptEntry::AssistantText {
            text: "Partial reply".to_owned(),
        }));
        // Private reasoning is never persisted canonically.
        let canonical = store
            .db
            .direct()
            .messages(TEST_CONVERSATION, None)
            .expect("canonical history");
        assert!(
            canonical
                .iter()
                .all(|message| !message.text.contains("private reasoning"))
        );
        assert!(
            live.notices
                .iter()
                .any(|notice| notice.text == "Generation stopped")
        );
        assert_eq!(
            live.usage,
            Usage {
                cost_usd: None,
                tokens: TokenCounts::default(),
                tokens_of_turn: false,
            }
        );
        let execution = live.execution.as_ref().expect("execution recorded");
        assert_eq!(execution.state, ExecutionState::Interrupted);
        assert!(execution.started_at.is_some());
        assert!(execution.finished_at.is_some());
    });
}

#[gpui_kit::test]
fn failed_turns_and_session_less_errors_become_structured_cards(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let first = store.update(cx, |store, cx| {
            let first = store.seed_conversation_for_test(
                HarnessKind::OpenCode,
                "First",
                vec![NewMessage::user("hi", Some("opencode".to_owned()), 1)],
            );
            store.apply_event_for_test(&first, AgentEvent::TurnStarted, cx);
            store.apply_event_for_test(
                &first,
                AgentEvent::TurnCompleted(TurnOutcome::Failed {
                    error: AgentError::new(
                        ErrorCategory::UsageLimit,
                        "OpenCode Go usage limit reached · HTTP 429",
                    ),
                }),
                cx,
            );
            first
        });
        let second = store.update(cx, |store, _cx| {
            store.seed_conversation_for_test(
                HarnessKind::OpenCode,
                "Second",
                vec![NewMessage::user("hello", Some("opencode".to_owned()), 2)],
            )
        });
        {
            let state = store.read(cx);
            let live = state.live(&first).expect("first live");
            let failure = ErrorLine::new(
                ErrorCategory::UsageLimit,
                None,
                "OpenCode Go usage limit reached · HTTP 429",
            );
            assert_eq!(live.errors, vec![ErrorLine { at: 1, ..failure }]);
            assert!(live.notices.is_empty());
        }
        // A session-less provider error reaches every open conversation
        // of that provider instead of being dropped.
        store.update(cx, |store, cx| {
            store.apply_batch(
                vec![SessionUpdate {
                    session: SessionRef {
                        provider_session_id: String::new(),
                    },
                    event: AgentEvent::Error(AgentError::new(
                        ErrorCategory::Connection,
                        "OpenCode event stream lost: connection refused",
                    )),
                }],
                HarnessKind::OpenCode,
                cx,
            );
        });
        let state = store.read(cx);
        for id in [&first, &second] {
            let live = state.live(id).expect("live");
            let lost = ErrorLine::new(
                ErrorCategory::Connection,
                None,
                "OpenCode event stream lost: connection refused",
            );
            assert_eq!(live.errors.last(), Some(&ErrorLine { at: 1, ..lost }));
        }
    });
}

#[gpui_kit::test]
fn polled_waiting_status_restores_the_held_request(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let request = PermissionRequest {
            id: "p1".to_owned(),
            action: "bash".to_owned(),
            title: "Run tests?".to_owned(),
            resources: vec!["cargo test".to_owned()],
        };
        store.update(cx, |store, cx| {
            store.apply_event_for_test(
                TEST_CONVERSATION,
                AgentEvent::StatusChanged(SessionLiveStatus::WaitingPermission(request.clone())),
                cx,
            );
        });
        let store = store.read(cx);
        let live = store.live(TEST_CONVERSATION).expect("live session");
        assert_eq!(live.pending_permission(), Some(&request));
        assert!(matches!(
            live.status,
            SessionLiveStatus::WaitingPermission(_)
        ));
        assert_eq!(
            live.execution.as_ref().map(|execution| execution.state),
            Some(ExecutionState::WaitingForInput)
        );
    });
}

#[gpui_kit::test]
fn handoff_refuses_while_running_and_then_switches_in_place(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let id = store.update(cx, |store, cx| {
            let id = store.seed_conversation_for_test(
                HarnessKind::Claude,
                "Session test",
                vec![
                    NewMessage::user(
                        "Build the session store. Never delete provider sessions.",
                        Some("claude".to_owned()),
                        10,
                    ),
                    NewMessage::assistant(
                        "Decided to use a separate app-sessions crate with SQLite.",
                        Some("claude".to_owned()),
                        11,
                    ),
                ],
            );
            store.apply_event_for_test(&id, AgentEvent::TurnStarted, cx);
            id
        });
        // Refused while a turn is running; the previous provider stays.
        store.update(cx, |store, cx| store.handoff(&id, HarnessKind::Codex, cx));
        {
            let state = store.read(cx);
            let live = state.live(&id).expect("live");
            assert_eq!(live.harness, HarnessKind::Claude);
            let handoff = live.handoff.as_ref().expect("failed handoff");
            assert_eq!(handoff.state, HandoffState::Failed);
            assert!(
                handoff
                    .error
                    .as_deref()
                    .unwrap_or("")
                    .contains("Wait for the current turn")
            );
        }
        store.update(cx, |store, cx| {
            store.apply_event_for_test(&id, AgentEvent::TurnCompleted(TurnOutcome::Completed), cx);
        });
        // Recorded failed handoff stays in history; a retry produces a
        // new handoff version without overwriting the failed one.
        let history = store.update(cx, |store, _| {
            store.db.direct().handoffs(&id).expect("history")
        });
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].state, HandoffState::Failed);
        let retried = store.update(cx, |store, _| {
            store
                .db
                .direct()
                .create_handoff(NewHandoff {
                    id: None,
                    conversation_id: id.clone(),
                    from_provider: "claude".to_owned(),
                    to_provider: "codex".to_owned(),
                    state: HandoffState::Preparing,
                    context_from_seq: 0,
                    context_to_seq: 3,
                    destination_limit: 12_000,
                    error: None,
                    created_at: 30,
                    completed_at: None,
                })
                .expect("retried handoff")
        });
        assert_ne!(retried.id, history[0].id);
        store.update(cx, |store, cx| {
            store.live_mut_for_test(&id).handoff = Some(retried.clone());
            store.cancel_handoff(&id, cx);
        });
        let history = store.update(cx, |store, _| {
            store.db.direct().handoffs(&id).expect("history")
        });
        assert_eq!(history.len(), 2);
        assert_eq!(history[1].state, HandoffState::Cancelled);
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(live.harness, HarnessKind::Claude);
        assert!(live.handoff.is_none());
    });
}

#[derive(Clone, Default)]
struct TestHandles {
    created: Arc<parking_lot::Mutex<Vec<String>>>,
    attached: Arc<parking_lot::Mutex<Vec<String>>>,
    sent: Arc<parking_lot::Mutex<Vec<(String, String)>>>,
    summaries: Arc<parking_lot::Mutex<Vec<SessionSummary>>>,
    setups: Arc<parking_lot::Mutex<Vec<SessionSetup>>>,
    list_error: Arc<parking_lot::Mutex<Option<String>>>,
    create_error: Arc<parking_lot::Mutex<Option<String>>>,
    set_models: Arc<parking_lot::Mutex<Vec<(String, String)>>>,
    list_calls: Arc<std::sync::atomic::AtomicUsize>,
    transcript_items: Arc<parking_lot::Mutex<Vec<TranscriptItem>>>,
    /// What it answers when asked on the side, or why it doesn't.
    aside: Arc<parking_lot::Mutex<Option<Result<String, String>>>>,
    catalog: Arc<parking_lot::Mutex<Catalog>>,
    titles: Arc<parking_lot::Mutex<Vec<(String, String)>>>,
    decided: Arc<parking_lot::Mutex<Vec<(String, PermissionDecision)>>>,
}

impl TestHandles {
    /// The models sessions were created with.
    fn created_models(&self) -> Vec<String> {
        self.setups
            .lock()
            .iter()
            .filter_map(|setup| setup.model.as_ref())
            .map(|model| model.model_id.clone())
            .collect()
    }
}

struct TestHarness {
    _tx: crossbeam_channel::Sender<SessionUpdate>,
    rx: crossbeam_channel::Receiver<SessionUpdate>,
    handles: TestHandles,
    next_id: Arc<std::sync::atomic::AtomicUsize>,
}

impl TestHarness {
    fn new() -> (Self, TestHandles) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let handles = TestHandles::default();
        (
            Self {
                _tx: tx,
                rx,
                handles: handles.clone(),
                next_id: Arc::new(std::sync::atomic::AtomicUsize::new(1)),
            },
            handles,
        )
    }
}

impl Harness for TestHarness {
    fn capabilities(&self) -> Capabilities {
        test_caps(true)
    }

    fn events(&self) -> crossbeam_channel::Receiver<SessionUpdate> {
        self.rx.clone()
    }

    fn catalog(&self, _directory: Option<&Path>) -> Result<Catalog, HarnessError> {
        Ok(self.handles.catalog.lock().clone())
    }

    fn list_sessions(&self, _directory: &Path) -> Result<Vec<SessionSummary>, HarnessError> {
        self.handles
            .list_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some(error) = self.handles.list_error.lock().clone() {
            return Err(HarnessError::BadResponse(error));
        }
        Ok(self.handles.summaries.lock().clone())
    }

    fn create_session(
        &self,
        _directory: &Path,
        setup: &SessionSetup,
    ) -> Result<SessionRef, HarnessError> {
        self.handles.setups.lock().push(setup.clone());
        if let Some(error) = self.handles.create_error.lock().clone() {
            return Err(HarnessError::BadResponse(error));
        }
        let id = format!(
            "native-{}",
            self.next_id
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        );
        self.handles.created.lock().push(id.clone());
        Ok(SessionRef {
            provider_session_id: id,
        })
    }

    fn attach(
        &self,
        session: &SessionRef,
        _directory: &Path,
        _setup: &SessionSetup,
    ) -> Result<(), HarnessError> {
        self.handles
            .attached
            .lock()
            .push(session.provider_session_id.clone());
        Ok(())
    }

    fn live_status(&self, _session: &SessionRef) -> Result<SessionLiveStatus, HarnessError> {
        Ok(SessionLiveStatus::Idle)
    }

    fn transcript(&self, _session: &SessionRef) -> Result<Vec<TranscriptEntry>, HarnessError> {
        Ok(Vec::new())
    }

    fn transcript_items(&self, _session: &SessionRef) -> Result<Vec<TranscriptItem>, HarnessError> {
        Ok(self.handles.transcript_items.lock().clone())
    }

    fn send(&self, session: &SessionRef, text: &str) -> Result<(), HarnessError> {
        self.handles
            .sent
            .lock()
            .push((session.provider_session_id.clone(), text.to_owned()));
        Ok(())
    }

    fn ask_aside(
        &self,
        _session: &SessionRef,
        _directory: &Path,
        _setup: &SessionSetup,
        _prompt: &str,
        _give_up: &agent::GiveUp,
    ) -> Result<String, HarnessError> {
        let answer = self.handles.aside.lock().clone();
        answer
            .unwrap_or_else(|| Err("nobody asks here".to_owned()))
            .map_err(HarnessError::Failed)
    }

    fn interrupt(&self, _session: &SessionRef) -> Result<(), HarnessError> {
        Ok(())
    }

    fn decide(
        &self,
        _session: &SessionRef,
        request_id: &str,
        decision: PermissionDecision,
    ) -> Result<(), HarnessError> {
        self.handles
            .decided
            .lock()
            .push((request_id.to_owned(), decision));
        Ok(())
    }

    fn answer(
        &self,
        _session: &SessionRef,
        _question_id: &str,
        _answers: BTreeMap<String, FormValue>,
    ) -> Result<(), HarnessError> {
        Ok(())
    }

    fn set_model(&self, session: &SessionRef, model: &ModelRef) -> Result<(), HarnessError> {
        self.handles
            .set_models
            .lock()
            .push((session.provider_session_id.clone(), model.model_id.clone()));
        Ok(())
    }

    fn set_agent(&self, _session: &SessionRef, _agent: &AgentKindRef) -> Result<(), HarnessError> {
        Ok(())
    }

    fn set_title(&self, session: &SessionRef, title: &str) -> Result<(), HarnessError> {
        self.handles
            .titles
            .lock()
            .push((session.provider_session_id.clone(), title.to_owned()));
        Ok(())
    }
}

fn test_caps(session_discovery: bool) -> Capabilities {
    Capabilities {
        model_select: true,
        agent_select: true,
        effort_select: true,
        thinking_stream: true,
        questions: true,
        permission_always: true,
        interrupt: true,
        session_discovery,
        title_rename: true,
    }
}

fn test_arc(harness: TestHarness) -> Arc<dyn Harness> {
    Arc::new(harness)
}

/// Registers a provider connection for discovery tests without spawning
/// the event pump (which would leave a blocked background thread behind
/// a test).
fn self_connected_offline_test(
    store: &mut ChatStore,
    kind: HarnessKind,
    harness: TestHarness,
    capabilities: Capabilities,
) {
    store.providers[kind].harness = Some(test_arc(harness));
    store.providers[kind].capabilities = Some(capabilities);
    store.providers[kind].error = None;
    if !capabilities.session_discovery {
        let checkout = store.main_checkout_for_test();
        let _ = store.db.direct().replace_discovered_sessions(
            checkout,
            kind.id(),
            &[],
            when::unix_now(),
        );
    }
}

fn wait_until(cx: &mut TestAppContext, mut condition: impl FnMut(&App) -> bool) {
    for _ in 0..1000 {
        cx.run_until_parked();
        if cx.update(|cx| condition(cx)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("condition was not reached in time");
}

#[gpui_kit::test]
fn handoff_compacts_switches_in_place_and_next_send_delivers_package(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, id, codex_handles, opencode_handles) = cx.update(|cx| {
            let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
            let (codex, codex_handles) = TestHarness::new();
            let (opencode, opencode_handles) = TestHarness::new();
            let id = store.update(cx, |store, cx| {
                store.providers[HarnessKind::Codex].harness = Some(test_arc(codex));
                store
                    .providers[HarnessKind::Codex].capabilities = Some(test_caps(true));
                store.providers[HarnessKind::OpenCode].harness = Some(test_arc(opencode));
                store
                    .providers[HarnessKind::OpenCode].capabilities = Some(test_caps(true));
                let id = store.seed_conversation_for_test(
                    HarnessKind::Claude,
                    "Session migration",
                    vec![
                        NewMessage::user(
                            "Build the session store with SQLite. Never delete provider native sessions.",
                            Some("claude".to_owned()),
                            10,
                        ),
                        NewMessage::assistant(
                            "We decided to add a separate app-sessions crate. Implemented src/chat/store.rs and verified the migration test.",
                            Some("claude".to_owned()),
                            11,
                        ),
                    ],
                );
                store.handoff(&id, HarnessKind::Codex, cx);
                id
            });
            (store, id, codex_handles, opencode_handles)
        });
    wait_until(cx, |cx| !store.read(cx).handoff_preparing(&id));

    // The switch completed in place: same openAE conversation id, new active
    // provider and new native session, old canonical entries intact.
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live conversation");
        assert_eq!(live.harness, HarnessKind::Codex);
        assert_eq!(live.native_session_id.as_deref(), Some("native-1"));
        assert_eq!(live.entries.len(), 2);
        let handoff = live.handoff.as_ref().expect("completed handoff");
        assert_eq!(handoff.state, HandoffState::Completed);
        assert!(handoff.delivered_at.is_none());
        let record = state
            .db
            .direct()
            .conversation(&id)
            .expect("read")
            .expect("conversation");
        assert_eq!(record.active_provider, "codex");
        assert_eq!(record.active_native_session_id.as_deref(), Some("native-1"));
        let handoffs = state.db.direct().handoffs(&id).expect("handoffs");
        assert_eq!(handoffs.len(), 1);
        assert!(handoffs[0].summary.contains("app-sessions"));
        assert!(handoffs[0].summary.contains("src/chat/store.rs"));
        assert!(handoffs[0].summary.contains("claude → codex"));
    });
    // Selecting a provider must never auto-execute a turn.
    assert!(codex_handles.sent.lock().is_empty());

    // The next user message delivers the summary package while the
    // canonical user message keeps only the person's text.
    let accepted = cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.send(&id, "Implement the sidebar".to_owned(), cx)
        })
    });
    assert!(accepted);
    wait_until(cx, |cx| {
        codex_handles.sent.lock().len() == 1
            && store
                .read(cx)
                .live(&id)
                .is_some_and(|live| live.handoff.is_none())
    });
    let (native, prompt) = codex_handles.sent.lock()[0].clone();
    assert_eq!(native, "native-1");
    assert!(prompt.contains("## Prepared handoff summary"));
    assert!(prompt.contains("app-sessions"));
    assert!(prompt.contains("## New user message\n\nImplement the sidebar"));
    cx.update(|cx| {
        let state = store.read(cx);
        let messages = state.db.direct().messages(&id, None).expect("messages");
        let last = messages.last().expect("user message");
        assert_eq!(last.kind, sessions::MessageKind::User);
        assert_eq!(last.text, "Implement the sidebar");
        assert!(last.handoff_id.is_some());
        assert!(last.execution_id.is_some());
        assert!(
            messages
                .iter()
                .all(|message| !message.text.contains("## Prepared handoff summary"))
        );
        let live = state.live(&id).expect("live");
        assert_eq!(
            live.entries.last(),
            Some(&TranscriptEntry::User {
                text: "Implement the sidebar".to_owned()
            })
        );
        assert!(live.persisted.last().is_some_and(Option::is_some));
        assert!(live.handoff.is_none());
        let handoff = state.db.direct().handoffs(&id).expect("handoffs").remove(0);
        assert!(handoff.delivered_at.is_some());
    });

    // Finish the turn on Codex, then switch again to OpenCode.
    let refresh_before = cx.update(|cx| store.read(cx).refresh_count);
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(&id, AgentEvent::TurnStarted, cx);
            store.apply_event_for_test(
                &id,
                AgentEvent::TextDelta {
                    delta: "Sidebar wired.".to_owned(),
                },
                cx,
            );
            store.apply_event_for_test(&id, AgentEvent::TextEnded, cx);
            store.apply_event_for_test(&id, AgentEvent::TurnCompleted(TurnOutcome::Completed), cx);
        });
    });
    wait_until(cx, |cx| {
        codex_handles
            .list_calls
            .load(std::sync::atomic::Ordering::SeqCst)
            >= 1
            && store.read(cx).refresh_count > refresh_before
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.handoff(&id, HarnessKind::OpenCode, cx)
        });
    });
    wait_until(cx, |cx| !store.read(cx).handoff_preparing(&id));
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(live.harness, HarnessKind::OpenCode);
        assert_eq!(live.native_session_id.as_deref(), Some("native-1"));
        assert!(live.entries.len() >= 4);
        assert_eq!(
            live.handoff.as_ref().map(|handoff| handoff.state),
            Some(HandoffState::Completed)
        );
        let handoffs = state.db.direct().handoffs(&id).expect("handoffs");
        assert_eq!(handoffs.len(), 2);
        assert_eq!(handoffs[0].state, HandoffState::Completed);
        assert!(handoffs[1].summary.contains("claude → codex → opencode"));
        assert!(handoffs[1].summary.contains("Implement the sidebar"));
        assert!(handoffs[1].summary.contains("Sidebar wired."));
        let participations = state.db.direct().participations(&id).expect("parts");
        assert_eq!(
            participations
                .iter()
                .map(|participation| participation.provider_id.as_str())
                .collect::<Vec<_>>(),
            vec!["claude", "codex", "opencode"]
        );
        let record = state
            .db
            .direct()
            .conversation(&id)
            .expect("read")
            .expect("conversation");
        assert_eq!(record.active_provider, "opencode");
        assert_eq!(record.active_native_session_id.as_deref(), Some("native-1"));
        // Still exactly one openAE conversation for the project.
        assert_eq!(
            state
                .db
                .direct()
                .conversations_for_project(state.project.as_str())
                .expect("conversations")
                .len(),
            1
        );
    });
    assert!(opencode_handles.sent.lock().is_empty());

    // Deliver the second summary with the next OpenCode message.
    let accepted = cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.send(&id, "Polish the avatars".to_owned(), cx)
        })
    });
    assert!(accepted);
    wait_until(cx, |cx| {
        opencode_handles.sent.lock().len() == 1
            && store
                .read(cx)
                .live(&id)
                .is_some_and(|live| live.handoff.is_none())
    });
    assert!(
        opencode_handles.sent.lock()[0]
            .1
            .contains("claude → codex → opencode")
    );
    cx.update(|cx| {
        let state = store.read(cx);
        let messages = state.db.direct().messages(&id, None).expect("messages");
        let last = messages.last().expect("last");
        assert_eq!(last.text, "Polish the avatars");
        assert_eq!(messages.len(), 5);
    });

    // Switching back to Codex reuses its earlier native session (attach,
    // no new provider session) and keeps every handoff version.
    let refresh_before = cx.update(|cx| store.read(cx).refresh_count);
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(&id, AgentEvent::TurnStarted, cx);
            store.apply_event_for_test(&id, AgentEvent::TurnCompleted(TurnOutcome::Completed), cx);
        });
    });
    wait_until(cx, |cx| {
        opencode_handles
            .list_calls
            .load(std::sync::atomic::Ordering::SeqCst)
            >= 1
            && store.read(cx).refresh_count > refresh_before
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| store.handoff(&id, HarnessKind::Codex, cx));
    });
    wait_until(cx, |cx| !store.read(cx).handoff_preparing(&id));
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(live.harness, HarnessKind::Codex);
        assert_eq!(live.native_session_id.as_deref(), Some("native-1"));
        assert_eq!(codex_handles.created.lock().len(), 1);
        assert!(
            codex_handles
                .attached
                .lock()
                .iter()
                .any(|native| native == "native-1")
        );
        let handoffs = state.db.direct().handoffs(&id).expect("handoffs");
        assert_eq!(handoffs.len(), 3);
        assert!(
            handoffs[2]
                .summary
                .contains("claude → codex → opencode → codex")
        );
        let record = state
            .db
            .direct()
            .conversation(&id)
            .expect("read")
            .expect("conversation");
        assert_eq!(record.active_provider, "codex");
    });
}

#[gpui_kit::test]
fn a_long_chat_goes_with_a_summary_or_without_when_none_can_be_written(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    for answer in [
        Ok("They want blue avatars.".to_owned()),
        Err("usage limit".to_owned()),
    ] {
        let (store, id, codex_handles) = cx.update(|cx| {
            let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
            let (claude, claude_handles) = TestHarness::new();
            let (codex, codex_handles) = TestHarness::new();
            *claude_handles.aside.lock() = Some(answer.clone());
            let id = store.update(cx, |store, cx| {
                let by = Some("claude".to_owned());
                let mut messages = Vec::new();
                for at in 0..20 {
                    messages.push(NewMessage::user(format!("Ask {at}"), by.clone(), at));
                    messages.push(NewMessage::assistant("word ".repeat(1_000), by.clone(), at));
                }
                let id = store.seed_conversation_for_test(HarnessKind::Claude, "Long", messages);
                store.providers[HarnessKind::Claude].harness = Some(test_arc(claude));
                store.providers[HarnessKind::Codex].harness = Some(test_arc(codex));
                store.set_summaries(true);
                let go_on = Some("Go on".to_owned());
                assert!(store.start_handoff(&id, HarnessKind::Codex, go_on, None, cx));
                id
            });
            (store, id, codex_handles)
        });
        wait_until(cx, |cx| {
            codex_handles.sent.lock().len() == 1
                && store
                    .read(cx)
                    .live(&id)
                    .is_some_and(|live| live.handoff.is_none())
        });
        let (_, prompt) = codex_handles.sent.lock()[0].clone();
        assert!(prompt.contains("conversation_read"), "what is left out");
        assert!(prompt.ends_with("Go on"));
        assert_eq!(prompt.contains("They want blue avatars."), answer.is_ok());
        cx.update(|cx| {
            let state = store.read(cx);
            assert_eq!(state.summary_writer(&id), None);
            let live = state.live(&id).expect("live");
            let told = live
                .notices
                .iter()
                .any(|notice| notice.text.contains("usage limit"));
            assert_eq!(told, answer.is_err(), "{:?}", live.notices);
            let brought = live.brought_by(live.entries.len() - 1);
            assert!(brought.is_some_and(|switch| prompt.contains(&switch.summary)));
        });
    }
}

#[gpui_kit::test]
fn failed_handoff_keeps_previous_provider_and_retry_makes_a_new_version(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, id, codex_handles) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let (codex, codex_handles) = TestHarness::new();
        *codex_handles.create_error.lock() = Some("codex app-server unavailable".to_owned());
        let id = store.update(cx, |store, cx| {
            let id = store.seed_conversation_for_test(
                HarnessKind::Claude,
                "Failure path",
                vec![NewMessage::user(
                    "Keep my history safe.",
                    Some("claude".to_owned()),
                    10,
                )],
            );
            store.providers[HarnessKind::Codex].harness = Some(test_arc(codex));
            store.providers[HarnessKind::Codex].capabilities = Some(test_caps(true));
            store.handoff(&id, HarnessKind::Codex, cx);
            id
        });
        (store, id, codex_handles)
    });
    wait_until(cx, |cx| !store.read(cx).handoff_preparing(&id));
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(live.harness, HarnessKind::Claude, "previous provider stays");
        let failed = live.handoff.as_ref().expect("failed handoff");
        assert_eq!(failed.state, HandoffState::Failed);
        assert!(
            failed
                .error
                .as_deref()
                .unwrap_or("")
                .contains("codex app-server unavailable")
        );
        let record = state
            .db
            .direct()
            .conversation(&id)
            .expect("read")
            .expect("conversation");
        assert_eq!(record.active_provider, "claude");
        assert_eq!(live.entries.len(), 1);
    });
    // Retry after the provider recovers: a new handoff version finishes.
    *codex_handles.create_error.lock() = None;
    cx.update(|cx| {
        store.update(cx, |store, cx| store.retry_handoff(&id, cx));
    });
    wait_until(cx, |cx| !store.read(cx).handoff_preparing(&id));
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(live.harness, HarnessKind::Codex);
        assert_eq!(
            live.handoff.as_ref().map(|handoff| handoff.state),
            Some(HandoffState::Completed)
        );
        let handoffs = state.db.direct().handoffs(&id).expect("handoffs");
        assert_eq!(handoffs.len(), 2);
        assert_eq!(handoffs[0].state, HandoffState::Failed);
        assert_eq!(handoffs[1].state, HandoffState::Completed);
    });
}

#[gpui_kit::test]
fn send_is_blocked_while_a_handoff_is_preparing(cx: &mut TestAppContext) {
    let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
    let id = store.update(cx, |store, _| {
        let id = store.seed_conversation_for_test(
            HarnessKind::Claude,
            "Preparing",
            vec![NewMessage::user("Hello", Some("claude".to_owned()), 10)],
        );
        let preparing = store
            .db
            .direct()
            .create_handoff(NewHandoff {
                id: None,
                conversation_id: id.clone(),
                from_provider: "claude".to_owned(),
                to_provider: "codex".to_owned(),
                state: HandoffState::Preparing,
                context_from_seq: 0,
                context_to_seq: 1,
                destination_limit: 12_000,
                error: None,
                created_at: 20,
                completed_at: None,
            })
            .expect("preparing handoff");
        store.live_mut_for_test(&id).handoff = Some(preparing);
        id
    });
    let accepted = cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.send(&id, "Should wait".to_owned(), cx)
        })
    });
    assert!(!accepted);
    cx.update(|cx| {
        let state = store.read(cx);
        let messages = state.db.direct().messages(&id, None).expect("messages");
        assert_eq!(messages.len(), 1, "blocked send stores no message");
        assert_eq!(
            state
                .live(&id)
                .and_then(|live| live.notices.last().cloned()),
            Some(NoticeLine {
                text: "Preparing the conversation for the new provider. Sending is paused."
                    .to_owned(),
                level: NoticeLevel::Info,
                at: 1,
            })
        );
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| store.cancel_handoff(&id, cx));
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(live.harness, HarnessKind::Claude);
        assert!(live.handoff.is_none());
        let handoffs = state.db.direct().handoffs(&id).expect("handoffs");
        assert_eq!(handoffs[0].state, HandoffState::Cancelled);
    });
}

#[gpui_kit::test]
fn running_execution_tracks_elapsed_and_waiting_states(cx: &mut TestAppContext) {
    let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
    let id = store.update(cx, |store, cx| {
        let id = store.seed_conversation_for_test(HarnessKind::OpenCode, "Running", vec![]);
        store.apply_event_for_test(&id, AgentEvent::TurnStarted, cx);
        id
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        let execution = live.execution.as_ref().expect("execution");
        assert_eq!(execution.state, ExecutionState::Running);
        assert!(execution.started_at.is_some());
        assert_eq!(live.status, SessionLiveStatus::Running);
        let started = execution.started_at.unwrap_or(0);
        assert!(started > 0);
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(
                &id,
                AgentEvent::PermissionAsked(PermissionRequest {
                    id: "p1".to_owned(),
                    action: "bash".to_owned(),
                    title: "Run tests?".to_owned(),
                    resources: vec!["cargo test".to_owned()],
                }),
                cx,
            );
        });
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        let execution = live.execution.as_ref().expect("execution");
        assert_eq!(execution.state, ExecutionState::WaitingForInput);
        assert!(execution.started_at.is_some());
        assert!(execution.finished_at.is_none());
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(
                &id,
                AgentEvent::PermissionSettled {
                    id: "p1".to_owned(),
                },
                cx,
            );
        });
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(
            live.execution.as_ref().map(|execution| execution.state),
            Some(ExecutionState::Running)
        );
        assert_eq!(live.status, SessionLiveStatus::Running);
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(&id, AgentEvent::TurnCompleted(TurnOutcome::Completed), cx);
        });
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        let execution = live.execution.as_ref().expect("execution");
        assert_eq!(execution.state, ExecutionState::Completed);
        assert!(execution.finished_at.is_some());
        let elapsed = when::elapsed(when::unix_now() - execution.started_at.unwrap_or(0));
        assert!(elapsed.contains(':'));
    });
}

#[gpui_kit::test]
fn snooze_expires_archive_and_delete_never_touch_provider_sessions(cx: &mut TestAppContext) {
    let store = cx.new(|_| ChatStore::new(PathBuf::from("/project")));
    let (id, native) = store.update(cx, |store, _| {
        let id = store.seed_conversation_for_test(
            HarnessKind::Claude,
            "Lifecycle",
            vec![
                NewMessage::user("Keep this", Some("claude".to_owned()), 10),
                NewMessage::assistant("Stored", Some("claude".to_owned()), 11),
            ],
        );
        (id.clone(), format!("native-{id}"))
    });
    // Discovery has a row for the linked session too; it must never show
    // as a duplicate external session.
    let (db, checkout) = cx.update(|cx| {
        let store = store.read(cx);
        (store.db.direct().clone(), store.main_checkout_for_test())
    });
    db.replace_discovered_sessions(
        checkout,
        "claude",
        &[DiscoveredSessionInput {
            provider_id: "claude".to_owned(),
            native_session_id: native.clone(),
            title: "Lifecycle".to_owned(),
            agent: None,
            model: None,
            cost_usd: None,
            tokens_input: 0,
            tokens_output: 0,
            tokens_cache_read: 0,
            tokens_cache_write: 0,
            tokens_reasoning: 0,
            updated_unix: Some(100.0),
        }],
        100,
    )
    .expect("discovered");
    store.update(cx, |store, _| store.reload_for_test());
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.snooze_conversation(&id, Some(0), cx);
        });
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let row = state
            .conversations()
            .iter()
            .find(|row| row.record.id == id)
            .expect("row");
        assert_eq!(row.record.snoozed_until, Some(0));
        assert!(state.external_sessions().is_empty());
    });
    // A timed snooze already past is cleared by the ticker.
    let past = when::unix_now() - 5;
    store.update(cx, |store, _| {
        store
            .db
            .direct()
            .set_snoozed(&id, Some(past), past)
            .expect("set past snooze");
        store.reload_for_test();
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| store.tick(cx));
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let row = state
            .conversations()
            .iter()
            .find(|row| row.record.id == id)
            .expect("row");
        assert!(row.record.snoozed_until.is_none());
    });
    // Archive clears snooze and preserves history + participation.
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.snooze_conversation(&id, Some(when::unix_now() + 3600), cx);
            store.archive_conversation(&id, true, cx);
        });
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let row = state
            .conversations()
            .iter()
            .find(|row| row.record.id == id)
            .expect("row");
        assert!(row.record.archived_at.is_some());
        assert!(row.record.snoozed_until.is_none());
        assert_eq!(row.participations.len(), 1);
        assert_eq!(
            state
                .db
                .direct()
                .messages(&id, None)
                .expect("messages")
                .len(),
            2
        );
    });
    // Soft delete moves to trash, keeping rows and the provider link.
    cx.update(|cx| {
        store.update(cx, |store, cx| store.soft_delete_conversation(&id, cx));
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let row = state
            .conversations()
            .iter()
            .find(|row| row.record.id == id)
            .expect("row still present");
        assert!(row.record.deleted_at.is_some());
        assert_eq!(row.participations.len(), 1);
        assert!(state.external_sessions().is_empty());
        assert!(
            state
                .db
                .direct()
                .conversation_for_native_session("claude", &native)
                .expect("linked")
                .is_some()
        );
    });
    // Permanent delete removes only openAE's database rows. The provider's
    // native session still exists and its discovered row becomes external
    // again (no provider delete call exists).
    cx.update(|cx| {
        store.update(cx, |store, cx| store.purge_conversation(&id, cx));
    });
    cx.update(|cx| {
        let state = store.read(cx);
        assert!(state.db.direct().conversation(&id).expect("read").is_none());
        assert!(
            state
                .db
                .direct()
                .messages(&id, None)
                .expect("messages")
                .is_empty()
        );
        assert!(state.conversations().iter().all(|row| row.record.id != id));
        assert!(
            state
                .external_sessions()
                .iter()
                .any(|session| session.native_session_id == native)
        );
    });
}

#[gpui_kit::test]
fn provider_sessions_filter_discovery_and_unsupported_providers(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
    let linked_id = store.update(cx, |store, _| {
        let now = when::unix_now();
        let id = "linked-conversation".to_owned();
        store
            .db
            .direct()
            .create_conversation(NewConversation {
                id: id.clone(),
                project_id: store.project.as_str().to_owned(),
                checkout_id: None,
                title: "Linked".to_owned(),
                active_provider: "claude".to_owned(),
                active_native_session_id: Some("claude-linked".to_owned()),
                agent: None,
                permission: None,
                model: None,
                adopted: false,
                created_at: now,
            })
            .expect("conversation");
        store.reload_for_test();
        id
    });
    let (claude, claude_handles) = TestHarness::new();
    claude_handles.summaries.lock().push(SessionSummary {
        session: SessionRef {
            provider_session_id: "claude-linked".to_owned(),
        },
        title: "Linked title from provider".to_owned(),
        named: true,
        agent: Some("plan".to_owned()),
        model: Some(ModelRef {
            provider_id: "anthropic".to_owned(),
            model_id: "sonnet".to_owned(),
            name: "Sonnet".to_owned(),
        }),
        cost_usd: Some(0.5),
        tokens: TokenCounts::default(),
        updated_unix: Some(200.0),
    });
    claude_handles.summaries.lock().push(SessionSummary {
        session: SessionRef {
            provider_session_id: "claude-external".to_owned(),
        },
        title: "External Claude work".to_owned(),
        named: true,
        agent: None,
        model: None,
        cost_usd: None,
        tokens: TokenCounts::default(),
        updated_unix: Some(190.0),
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            self_connected_offline_test(store, HarnessKind::Claude, claude, test_caps(true));
            store.refresh_sessions(HarnessKind::Claude, cx);
        });
    });
    wait_until(cx, |cx| store.read(cx).external_sessions().len() == 1);
    cx.update(|cx| {
        let state = store.read(cx);
        let external = &state.external_sessions()[0];
        assert_eq!(external.native_session_id, "claude-external");
        assert_eq!(external.provider_id, "claude");
        assert_eq!(external.title, "External Claude work");
        // The linked session is not duplicated as an external row and
        // its metadata refreshed the openAE conversation.
        let record = state
            .db
            .direct()
            .conversation(&linked_id)
            .expect("read")
            .expect("conversation");
        assert_eq!(record.title, "Linked title from provider");
        assert_eq!(record.agent.as_deref(), Some("plan"));
        assert_eq!(
            record.model.as_ref().map(|model| model.model_id.as_str()),
            Some("sonnet")
        );
        assert_eq!(state.filter(), SessionFilter::OpenAeSessions);
    });

    // Discovery errors keep the previous rows.
    *claude_handles.list_error.lock() = Some("discovery offline".to_owned());
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.refresh_sessions(HarnessKind::Claude, cx)
        });
    });
    wait_until(cx, |cx| {
        store.read(cx).provider_error(HarnessKind::Claude).is_some()
    });
    cx.update(|cx| {
        let state = store.read(cx);
        assert_eq!(state.external_sessions().len(), 1);
        assert!(
            state
                .provider_error(HarnessKind::Claude)
                .unwrap_or_default()
                .contains("discovery offline")
        );
    });
    // A later successful refresh replaces only that provider's rows.
    *claude_handles.list_error.lock() = None;
    claude_handles.summaries.lock().clear();
    claude_handles.summaries.lock().push(SessionSummary {
        session: SessionRef {
            provider_session_id: "claude-external-2".to_owned(),
        },
        title: "Second external".to_owned(),
        named: true,
        agent: None,
        model: None,
        cost_usd: None,
        tokens: TokenCounts::default(),
        updated_unix: Some(250.0),
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.set_session_filter(SessionFilter::AllProviderSessions, cx);
            store.refresh_sessions(HarnessKind::Claude, cx);
        });
    });
    wait_until(cx, |cx| {
        let state = store.read(cx);
        state.provider_error(HarnessKind::Claude).is_none()
            && state
                .external_sessions()
                .iter()
                .any(|session| session.native_session_id == "claude-external-2")
    });
    cx.update(|cx| {
        let state = store.read(cx);
        assert_eq!(state.filter(), SessionFilter::AllProviderSessions);
        assert_eq!(
            state.external_sessions()[0].native_session_id,
            "claude-external-2"
        );
        assert!(
            state
                .external_sessions()
                .iter()
                .all(|session| session.native_session_id != "claude-linked")
        );
    });

    // Adopting an external session links it (no duplicate appears) and
    // opening the same provider session again reuses the conversation.
    let external = store.update(cx, |store, cx| {
        let external = store.external_sessions()[0].clone();
        store.adopt_external_session(external.clone(), cx);
        external
    });
    cx.update(|cx| {
        let state = store.read(cx);
        assert!(state.external_sessions().is_empty());
        assert_eq!(state.conversations().len(), 2);
        let adopted = state
            .conversations()
            .iter()
            .find(|row| row.record.adopted)
            .expect("adopted conversation");
        assert_eq!(adopted.record.title, "Second external");
        let native = external.native_session_id.clone();
        let adopted_id = adopted.record.id.clone();
        // Reopening the same native session resolves to the same row.
        assert_eq!(
            state
                .db
                .direct()
                .conversation_for_native_session("claude", &native)
                .expect("link"),
            Some(adopted_id)
        );
    });

    // A provider whose capability says no discovery is shown as
    // unsupported rather than pretending to search.
    let (opencode, _) = TestHarness::new();
    cx.update(|cx| {
        store.update(cx, |store, _| {
            self_connected_offline_test(store, HarnessKind::OpenCode, opencode, test_caps(false));
        });
    });
    cx.update(|cx| {
        let state = store.read(cx);
        assert_eq!(
            state.discovery_supported(HarnessKind::OpenCode),
            Some(false)
        );
        assert!(
            state
                .unsupported_discovery()
                .any(|kind| kind == HarnessKind::OpenCode)
        );
    });
}

#[gpui_kit::test]
fn conversations_restore_from_disk_after_restart(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let dir = assert_fs::TempDir::new().expect("temp dir");
    let path = dir.path().join("openae.db");
    let store = cx.new(|_| {
        let db = SessionStore::open(&path).expect("open session database");
        let root = PathBuf::from("/project");
        ChatStore::with_store(add_project(&db, &root), root, Database::new(db))
    });
    let id = store.update(cx, |store, cx| {
        let id = store.seed_conversation_for_test(
            HarnessKind::Claude,
            "Before restart",
            vec![
                NewMessage::user("Remember this", Some("claude".to_owned()), 10),
                NewMessage::assistant("Remembered", Some("claude".to_owned()), 11),
            ],
        );
        store.rename_conversation(&id, "Renamed before restart", cx);
        store.snooze_conversation(&id, Some(0), cx);
        id
    });
    // A second conversation sits in Trash with a real provider
    // association; neither provider session is ever deleted.
    let archived_id = store.update(cx, |store, cx| {
        let id = store.seed_conversation_for_test(
            HarnessKind::Codex,
            "Archived one",
            vec![NewMessage::user(
                "Keep archived",
                Some("codex".to_owned()),
                20,
            )],
        );
        store.archive_conversation(&id, true, cx);
        id
    });
    drop(store);

    // Reopen the same SQLite file in a fresh store.
    let (reopened, _claude_handles) = cx.update(|cx| {
        let db = SessionStore::open(&path).expect("reopen session database");
        let root = PathBuf::from("/project");
        let project = add_project(&db, &root);
        let reopened = cx.new(|_| ChatStore::with_store(project, root, Database::new(db)));
        let (claude, claude_handles) = TestHarness::new();
        reopened.update(cx, |store, _| {
            store.providers[HarnessKind::Claude].harness = Some(test_arc(claude));
            store.providers[HarnessKind::Claude].capabilities = Some(test_caps(true));
        });
        (reopened, claude_handles)
    });
    cx.update(|cx| {
        let state = reopened.read(cx);
        let rows = state.conversations();
        assert_eq!(rows.len(), 2);
        let restored = rows
            .iter()
            .find(|row| row.record.id == id)
            .expect("restored conversation");
        assert_eq!(restored.record.title, "Renamed before restart");
        assert_eq!(restored.record.snoozed_until, Some(0));
        assert_eq!(restored.participations.len(), 1);
        assert_eq!(
            restored.participations[0].native_session_id,
            format!("native-{id}")
        );
        let archived = rows
            .iter()
            .find(|row| row.record.id == archived_id)
            .expect("archived restored");
        assert!(archived.record.archived_at.is_some());
        // Fresh store has no live session yet; opening seeds the live
        // transcript from canonical SQLite history.
        assert!(state.live(&id).is_none());
    });
    cx.update(|cx| {
        reopened.update(cx, |store, cx| store.open_conversation(&id, cx));
    });
    wait_until(cx, |cx| {
        let state = reopened.read(cx);
        state.chats.iter().all(|(_, chat)| !chat.attaching)
            && _claude_handles
                .attached
                .lock()
                .iter()
                .any(|native| native == &format!("native-{id}"))
    });
    cx.update(|cx| {
        let state = reopened.read(cx);
        let live = state.live(&id).expect("live seeded from history");
        assert_eq!(live.title, "Renamed before restart");
        assert_eq!(live.entries.len(), 2);
        assert_eq!(
            live.entries[1],
            TranscriptEntry::AssistantText {
                text: "Remembered".to_owned()
            }
        );
        assert!(live.persisted.iter().all(Option::is_some));
    });
}

#[gpui_kit::test]
fn provider_preferences_disable_providers_and_pick_new_chat_model(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, handles, draft_id) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let (claude, handles) = TestHarness::new();
        let mut draft_id = String::new();
        store.update(cx, |store, cx| {
            self_connected_offline_test(store, HarnessKind::Claude, claude, test_caps(true));
            let mut prefs = ProviderPreferences::default();
            prefs.preference_mut("opencode").enabled = false;
            prefs.preference_mut("codex").enabled = false;
            let opus = ProviderModelPreference {
                provider_id: "anthropic".into(),
                model_id: "claude-opus".into(),
            };
            let sonnet = ProviderModelPreference {
                provider_id: "anthropic".into(),
                model_id: "claude-sonnet".into(),
            };
            prefs.preference_mut("claude").model = Some(opus.clone());
            prefs.preference_mut("claude").pinned_models.insert(opus);
            prefs
                .preference_mut("claude")
                .disabled_models
                .insert(sonnet);
            store.set_provider_prefs(prefs, cx);
            assert_eq!(store.default_provider(), HarnessKind::Claude);

            // The picker catalog hides disabled models and floats pinned
            // models to the top.
            store.providers[HarnessKind::Claude].catalog = Some(Catalog {
                agents: Vec::new(),
                models: vec![
                    ModelRef {
                        provider_id: "anthropic".into(),
                        model_id: "claude-sonnet".into(),
                        name: "Sonnet".into(),
                    },
                    ModelRef {
                        provider_id: "anthropic".into(),
                        model_id: "claude-haiku".into(),
                        name: "Haiku".into(),
                    },
                    ModelRef {
                        provider_id: "anthropic".into(),
                        model_id: "claude-opus".into(),
                        name: "Opus".into(),
                    },
                ],
                ..Catalog::default()
            });
            let offered: Vec<String> = store
                .models_for(HarnessKind::Claude)
                .into_iter()
                .map(|model| model.model_id)
                .collect();
            assert_eq!(offered, vec!["claude-opus", "claude-haiku"]);

            // A disabled provider is not a handoff destination.
            let id = store.seed_conversation_for_test(
                HarnessKind::Claude,
                "Stays on Claude",
                vec![NewMessage::user("Hello", Some("claude".into()), 1)],
            );
            store.handoff(&id, HarnessKind::Codex, cx);
            assert!(store.db.direct().latest_handoff(&id).unwrap().is_none());
            assert_eq!(
                store
                    .db
                    .direct()
                    .conversation(&id)
                    .unwrap()
                    .unwrap()
                    .active_provider,
                "claude"
            );

            // A new chat carries the saved default model as its draft
            // choice, but no provider session exists until first send.
            store.set_default_chat(Some(settings::DefaultChat {
                provider: "claude".into(),
                model: ProviderModelPreference {
                    provider_id: "anthropic".into(),
                    model_id: "claude-opus".into(),
                },
                effort: None,
            }));
            store.new_chat(cx);
            draft_id = store
                .chats
                .lives()
                .find(|live| {
                    live.model
                        .as_ref()
                        .is_some_and(|m| m.model_id == "claude-opus")
                })
                .map(|live| live.conversation_id.clone())
                .expect("draft live session");
            assert!(handles.created.lock().is_empty());
            assert!(handles.set_models.lock().is_empty());
            assert!(
                store
                    .db
                    .direct()
                    .participations(&draft_id)
                    .expect("participations")
                    .is_empty()
            );
        });
        (store, handles, draft_id)
    });
    assert!(cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.send(&draft_id, "Hello".to_owned(), cx)
        })
    }));
    wait_until(cx, |_| handles.sent.lock().len() == 1);
    cx.update(|cx| {
        assert_eq!(handles.created_models(), ["claude-opus"]);
        let (native, prompt) = handles.sent.lock()[0].clone();
        assert!(native.starts_with("native-"));
        assert_eq!(prompt, "Hello");
        let state = store.read(cx);
        let live = state.live(&draft_id).expect("live");
        assert_eq!(
            live.model.as_ref().map(|m| m.model_id.as_str()),
            Some("claude-opus")
        );
        assert!(state.db.direct().handoffs(&draft_id).unwrap().is_empty());
        let participations = state
            .db
            .direct()
            .participations(&draft_id)
            .expect("participations");
        assert_eq!(participations.len(), 1);
        assert_eq!(participations[0].provider_id, "claude");
    });
}

#[gpui_kit::test]
fn an_ended_claude_subscription_is_not_offered_in_new_chats_or_models(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        store.update(cx, |store, cx| {
            store.set_default_chat(Some(settings::DefaultChat {
                provider: "claude".into(),
                model: ProviderModelPreference {
                    provider_id: "anthropic".into(),
                    model_id: "claude-opus".into(),
                },
                effort: Some("high".into()),
            }));
            let opus = ModelRef {
                provider_id: "anthropic".into(),
                model_id: "claude-opus".into(),
                name: "Opus".into(),
            };
            store.providers[HarnessKind::Claude].catalog = Some(Catalog {
                models: vec![opus.clone()],
                ..Catalog::default()
            });
            // With a plan active the default applies.
            assert_eq!(store.default_provider(), HarnessKind::Claude);
            assert!(store.offers(HarnessKind::Claude, &opus));

            // Once it ends, Claude is not available for new chats or models.
            store.providers[HarnessKind::Claude].plan_ended = true;
            assert!(store.provider_plan_ended(HarnessKind::Claude));
            assert!(!store.provider_available(HarnessKind::Claude));
            assert!(store.default_chat().is_none());
            assert!(store.models_for(HarnessKind::Claude).is_empty());
            assert!(!store.offers(HarnessKind::Claude, &opus));

            // A new chat opens on another provider with no model picked.
            store.new_chat(cx);
            let live = store.chats.lives().next().expect("draft live session");
            assert_ne!(live.harness, HarnessKind::Claude);
            assert!(live.model.is_none());
            assert!(store.needs_model(&live.conversation_id));
        });
    });
}

#[gpui_kit::test]
fn staged_provider_switch_waits_for_send_and_can_be_undone(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, id, codex_handles) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let (claude, _claude_handles) = TestHarness::new();
        let (codex, codex_handles) = TestHarness::new();
        let id = store.update(cx, |store, _| {
            self_connected_offline_test(store, HarnessKind::Claude, claude, test_caps(true));
            self_connected_offline_test(store, HarnessKind::Codex, codex, test_caps(true));
            store.seed_conversation_for_test(
                HarnessKind::Claude,
                "Staged switch",
                vec![NewMessage::user(
                    "Earlier message",
                    Some("claude".into()),
                    10,
                )],
            )
        });
        (store, id, codex_handles)
    });

    // Selecting another provider only stages it: no handoff, no session,
    // no send.
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.stage_provider(&id, HarnessKind::Codex, cx)
        });
    });
    cx.update(|cx| {
        let state = store.read(cx);
        assert_eq!(state.harness_of_conversation(&id), HarnessKind::Claude);
        assert_eq!(state.staged_provider(&id), Some(HarnessKind::Codex));
        assert!(!state.handoff_preparing(&id));
        assert!(state.db.direct().handoffs(&id).unwrap().is_empty());
    });
    assert!(codex_handles.created.lock().is_empty());
    assert!(codex_handles.sent.lock().is_empty());

    // Undo clears the staged choice without touching the active session.
    cx.update(|cx| {
        store.update(cx, |store, cx| store.clear_pending_switch(&id, cx));
    });
    cx.update(|cx| {
        let state = store.read(cx);
        assert!(state.pending_switch(&id).is_none());
        assert_eq!(state.harness_of_conversation(&id), HarnessKind::Claude);
        assert!(state.db.direct().handoffs(&id).unwrap().is_empty());
    });

    // Stage a provider and a model for it, then send: the switch runs on
    // send and the message goes out on the new provider with its summary.
    let model = ModelRef {
        provider_id: "openai".into(),
        model_id: "gpt-staged".into(),
        name: "OpenCode GPT Staged".into(),
    };
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.stage_provider(&id, HarnessKind::Codex, cx);
            store.stage_model(&id, model.clone(), cx);
        });
    });
    assert!(cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.send(&id, "Switch and run".to_owned(), cx)
        })
    }));
    wait_until(cx, |cx| {
        !store.read(cx).handoff_preparing(&id)
            && codex_handles.sent.lock().len() == 1
            && store
                .read(cx)
                .live(&id)
                .is_some_and(|live| live.handoff.is_none())
    });
    let (native, prompt) = codex_handles.sent.lock()[0].clone();
    assert_eq!(native, "native-1");
    assert!(prompt.contains("## Prepared handoff summary"));
    assert!(prompt.contains("## New user message\n\nSwitch and run"));
    // The session starts on the model instead of being changed afterwards.
    assert_eq!(codex_handles.created_models(), ["gpt-staged"]);
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(live.harness, HarnessKind::Codex);
        assert_eq!(
            live.model.as_ref().map(|model| model.model_id.as_str()),
            Some("gpt-staged")
        );
        assert!(state.pending_switch(&id).is_none());
    });
}

#[gpui_kit::test]
fn staged_model_waits_for_send_and_reverts_to_current_model(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, id, model_a, model_b, handles) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let (claude, handles) = TestHarness::new();
        let model_a = ModelRef {
            provider_id: "anthropic".into(),
            model_id: "claude-a".into(),
            name: "OpenCode Model A".into(),
        };
        let model_b = ModelRef {
            provider_id: "anthropic".into(),
            model_id: "claude-b".into(),
            name: "OpenCode Model B".into(),
        };
        let id = store.update(cx, |store, _| {
            self_connected_offline_test(store, HarnessKind::Claude, claude, test_caps(true));
            let id = store.seed_conversation_for_test(
                HarnessKind::Claude,
                "Model switch",
                vec![NewMessage::user("Hi", Some("claude".into()), 10)],
            );
            store.live_mut_for_test(&id).model = Some(model_a.clone());
            id
        });
        (store, id, model_a, model_b, handles)
    });

    // Selecting a model stages it and leaves the live session untouched.
    cx.update(|cx| {
        store.update(cx, |store, cx| store.stage_model(&id, model_b.clone(), cx));
    });
    cx.update(|cx| {
        let state = store.read(cx);
        assert_eq!(
            state.staged_model(&id).map(|model| model.model_id.as_str()),
            Some("claude-b")
        );
        assert_eq!(
            state
                .live(&id)
                .and_then(|live| live.model.as_ref())
                .map(|m| m.model_id.as_str()),
            Some("claude-a")
        );
    });
    assert!(handles.set_models.lock().is_empty());

    // Picking the current model again reverts the staged switch.
    cx.update(|cx| {
        store.update(cx, |store, cx| store.stage_model(&id, model_a.clone(), cx));
    });
    cx.update(|cx| {
        assert!(store.read(cx).pending_switch(&id).is_none());
        assert_eq!(
            store
                .read(cx)
                .live(&id)
                .and_then(|live| live.model.as_ref())
                .map(|m| m.model_id.as_str()),
            Some("claude-a")
        );
    });

    // Sending applies the staged model, then sends the message.
    cx.update(|cx| {
        store.update(cx, |store, cx| store.stage_model(&id, model_b.clone(), cx));
    });
    assert!(cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.send(&id, "Use model B".to_owned(), cx)
        })
    }));
    wait_until(cx, |cx| {
        handles.set_models.lock().len() == 1
            && handles.sent.lock().len() == 1
            && store
                .read(cx)
                .live(&id)
                .and_then(|live| live.model.as_ref())
                .is_some_and(|model| model.model_id == "claude-b")
    });
    let (session, model) = handles.set_models.lock()[0].clone();
    assert!(session.starts_with("native-"));
    assert_eq!(model, "claude-b");
    let (_, sent) = handles.sent.lock()[0].clone();
    assert_eq!(sent, "Use model B");
    cx.update(|cx| assert!(store.read(cx).pending_switch(&id).is_none()));
}

#[gpui_kit::test]
fn new_chat_stays_a_draft_until_first_send_and_switching_back_is_free(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, claude_handles, codex_handles, id) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let (claude, claude_handles) = TestHarness::new();
        let (codex, codex_handles) = TestHarness::new();
        let id = store.update(cx, |store, cx| {
            self_connected_offline_test(store, HarnessKind::Claude, claude, test_caps(true));
            self_connected_offline_test(store, HarnessKind::Codex, codex, test_caps(true));
            store.harness_kind = HarnessKind::Claude;
            store.new_chat(cx);
            store
                .chats
                .lives()
                .next()
                .expect("draft live session")
                .conversation_id
                .clone()
        });
        (store, claude_handles, codex_handles, id)
    });

    // Opening the chat created nothing on any provider.
    assert!(claude_handles.created.lock().is_empty());
    assert!(codex_handles.created.lock().is_empty());
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("draft");
        assert!(live.native_session_id.is_none());
        assert_eq!(live.harness, HarnessKind::Claude);
        assert!(
            state
                .db
                .direct()
                .participations(&id)
                .expect("participations")
                .is_empty()
        );
        assert!(state.db.direct().handoffs(&id).unwrap().is_empty());
    });

    // Playing with the picker on a draft only moves the draft choice:
    // no staged switch, no session, nothing persisted on a provider.
    let codex_model = ModelRef {
        provider_id: "openai".into(),
        model_id: "gpt-draft".into(),
        name: "Draft GPT".into(),
    };
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.stage_provider(&id, HarnessKind::Codex, cx);
            store.stage_model(&id, codex_model.clone(), cx);
            assert_eq!(store.live(&id).expect("draft").harness, HarnessKind::Codex);
            assert!(store.pending_switch(&id).is_none());
            // Switching back is equally free.
            store.stage_provider(&id, HarnessKind::Claude, cx);
            assert_eq!(store.live(&id).expect("draft").harness, HarnessKind::Claude);
            store.stage_provider(&id, HarnessKind::Codex, cx);
            store.stage_model(&id, codex_model, cx);
        });
    });
    assert!(claude_handles.created.lock().is_empty());
    assert!(codex_handles.created.lock().is_empty());
    assert!(claude_handles.set_models.lock().is_empty());
    assert!(codex_handles.set_models.lock().is_empty());

    // The first send materializes exactly one session, on the chosen
    // provider with the chosen model, and sends the plain message.
    assert!(cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.send(&id, "First message".to_owned(), cx)
        })
    }));
    wait_until(cx, |cx| {
        codex_handles.sent.lock().len() == 1
            && store
                .read(cx)
                .live(&id)
                .is_some_and(|live| live.native_session_id.is_some())
    });
    assert!(claude_handles.created.lock().is_empty());
    assert_eq!(codex_handles.created.lock().len(), 1);
    assert_eq!(codex_handles.created_models(), ["gpt-draft"]);
    let (native, prompt) = codex_handles.sent.lock()[0].clone();
    assert_eq!(native, "native-1");
    assert_eq!(prompt, "First message");
    cx.update(|cx| {
        let state = store.read(cx);
        assert_eq!(state.harness_of_conversation(&id), HarnessKind::Codex);
        assert!(state.db.direct().handoffs(&id).unwrap().is_empty());
        let record = state
            .db
            .direct()
            .conversation(&id)
            .expect("record")
            .expect("exists");
        assert_eq!(record.active_provider, "codex");
        let participations = state
            .db
            .direct()
            .participations(&id)
            .expect("participations");
        assert_eq!(participations.len(), 1);
        assert_eq!(participations[0].provider_id, "codex");
    });
}

#[gpui_kit::test]
fn legacy_empty_conversation_retargets_without_a_handoff(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, codex_handles, id) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let (claude, _claude_handles) = TestHarness::new();
        let (codex, codex_handles) = TestHarness::new();
        let id = store.update(cx, |store, cx| {
            self_connected_offline_test(store, HarnessKind::Claude, claude, test_caps(true));
            self_connected_offline_test(store, HarnessKind::Codex, codex, test_caps(true));
            // An empty conversation with an eagerly created native
            // session, as chats opened before lazy creation look.
            let id = store.seed_conversation_for_test(HarnessKind::Claude, "Legacy", vec![]);
            // Even the immediate handoff API must not compact nothing.
            store.handoff(&id, HarnessKind::Codex, cx);
            assert!(store.db.direct().latest_handoff(&id).unwrap().is_none());
            id
        });
        (store, codex_handles, id)
    });

    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.stage_provider(&id, HarnessKind::Codex, cx)
        });
    });
    assert!(cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.send(&id, "Start on Codex".to_owned(), cx)
        })
    }));
    wait_until(cx, |cx| {
        codex_handles.sent.lock().len() == 1
            && store
                .read(cx)
                .live(&id)
                .is_some_and(|live| live.harness == HarnessKind::Codex)
    });
    let (_, prompt) = codex_handles.sent.lock()[0].clone();
    assert_eq!(prompt, "Start on Codex");
    cx.update(|cx| {
        let state = store.read(cx);
        assert!(state.db.direct().handoffs(&id).unwrap().is_empty());
        let participations = state
            .db
            .direct()
            .participations(&id)
            .expect("participations");
        assert_eq!(participations.len(), 1);
        assert_eq!(participations[0].provider_id, "codex");
    });
}

#[gpui_kit::test]
fn repicking_the_current_model_under_another_name_needs_no_switch(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, id, handles) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let (claude, handles) = TestHarness::new();
        let current = ModelRef {
            provider_id: "anthropic".into(),
            model_id: "claude-a".into(),
            name: "Model A".into(),
        };
        let renamed = ModelRef {
            provider_id: "anthropic".into(),
            model_id: "claude-a".into(),
            name: "Model A, renamed in the catalog".into(),
        };
        let other = ModelRef {
            provider_id: "anthropic".into(),
            model_id: "claude-b".into(),
            name: "Model B".into(),
        };
        let id = store.update(cx, |store, cx| {
            self_connected_offline_test(store, HarnessKind::Claude, claude, test_caps(true));
            let id = store.seed_conversation_for_test(
                HarnessKind::Claude,
                "Model switch",
                vec![NewMessage::user("Hi", Some("claude".into()), 10)],
            );
            store.live_mut_for_test(&id).model = Some(current);
            store.stage_model(&id, other, cx);
            store.stage_model(&id, renamed, cx);
            id
        });
        (store, id, handles)
    });
    cx.update(|cx| {
        assert!(store.read(cx).pending_switch(&id).is_none());
    });
    assert!(cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.send(&id, "Still model A".to_owned(), cx)
        })
    }));
    wait_until(cx, |_| handles.sent.lock().len() == 1);
    assert!(handles.set_models.lock().is_empty());
    assert_eq!(handles.sent.lock()[0].1, "Still model A");
}

#[gpui_kit::test]
fn failed_first_send_keeps_the_draft_and_sends_nothing(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, handles, id) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let (claude, handles) = TestHarness::new();
        let id = store.update(cx, |store, cx| {
            self_connected_offline_test(store, HarnessKind::Claude, claude, test_caps(true));
            store.harness_kind = HarnessKind::Claude;
            store.new_chat(cx);
            store
                .chats
                .lives()
                .next()
                .expect("draft live session")
                .conversation_id
                .clone()
        });
        (store, handles, id)
    });
    *handles.create_error.lock() = Some("provider is down".to_owned());

    assert!(
        cx.update(|cx| { store.update(cx, |store, cx| store.send(&id, "Hello?".to_owned(), cx)) })
    );
    wait_until(cx, |cx| {
        store.read(cx).live(&id).is_some_and(|live| {
            live.errors.iter().any(|error| {
                error
                    .context
                    .as_deref()
                    .is_some_and(|context| context.contains("Couldn't start"))
            })
        })
    });
    assert!(handles.created.lock().is_empty());
    assert!(handles.sent.lock().is_empty());
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("draft");
        assert!(live.native_session_id.is_none());
        assert!(live.entries.is_empty());
        assert!(state.db.direct().handoffs(&id).unwrap().is_empty());
        assert!(
            state
                .db
                .direct()
                .participations(&id)
                .expect("participations")
                .is_empty()
        );
    });

    // Once the provider works again the same draft sends normally.
    *handles.create_error.lock() = None;
    assert!(
        cx.update(|cx| { store.update(cx, |store, cx| store.send(&id, "Hello?".to_owned(), cx)) })
    );
    wait_until(cx, |_| handles.sent.lock().len() == 1);
    assert_eq!(handles.sent.lock()[0].1, "Hello?");
}

#[gpui_kit::test]
fn opening_a_long_chat_loads_the_latest_page_and_older_pages_on_demand(cx: &mut TestAppContext) {
    let store = cx.new(|_| ChatStore::new(PathBuf::from("/project")));
    let id = store.update(cx, |store, _| {
        let messages: Vec<NewMessage> = (0..130)
            .map(|index| {
                NewMessage::user(
                    format!("message {index}"),
                    Some("opencode".into()),
                    10 + index,
                )
            })
            .collect();
        store.seed_conversation_for_test(HarnessKind::OpenCode, "Long", messages)
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(live.entries.len(), HISTORY_PAGE);
        assert!(live.has_older);
        assert_eq!(
            live.entries.first(),
            Some(&TranscriptEntry::User {
                text: format!("message {}", 130 - HISTORY_PAGE),
            })
        );
    });
    // One page up loads the previous 60, keeping order and the tail.
    cx.update(|cx| {
        let loaded = store.update(cx, |store, cx| store.load_older_messages(&id, cx));
        assert!(loaded);
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(live.entries.len(), HISTORY_PAGE * 2);
        assert_eq!(
            live.entries.first(),
            Some(&TranscriptEntry::User {
                text: format!("message {}", 130 - HISTORY_PAGE * 2),
            })
        );
        assert!(live.has_older);
    });
    // The last page exhausts history.
    cx.update(|cx| {
        let loaded = store.update(cx, |store, cx| store.load_older_messages(&id, cx));
        assert!(loaded);
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(live.entries.len(), 130);
        assert_eq!(
            live.entries.first(),
            Some(&TranscriptEntry::User {
                text: "message 0".to_owned(),
            })
        );
        assert!(!live.has_older);
    });
    cx.update(|cx| {
        assert!(!store.update(cx, |store, cx| store.load_older_messages(&id, cx)));
    });
}

#[gpui_kit::test]
fn a_long_turn_keeps_the_user_message_that_started_it(cx: &mut TestAppContext) {
    let store = cx.new(|_| ChatStore::new(PathBuf::from("/project")));
    let tool_steps = HISTORY_PAGE + 10;
    let id = store.update(cx, |store, _| {
        let mut messages = vec![
            NewMessage::user("earlier question", Some("opencode".into()), 1),
            NewMessage::assistant("earlier answer", Some("opencode".into()), 2),
            NewMessage::user("do the long task", Some("opencode".into()), 3),
        ];
        for step in 0..tool_steps {
            messages.push(NewMessage::tool(
                "bash",
                Some(true),
                format!("step {step}"),
                Some(format!("call-{step}")),
                Some("opencode".into()),
                4 + step as i64,
            ));
        }
        store.seed_conversation_for_test(HarnessKind::OpenCode, "Long turn", messages)
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(
            live.entries.first(),
            Some(&TranscriptEntry::User {
                text: "do the long task".to_owned(),
            })
        );
        assert_eq!(live.entries.len(), tool_steps + 1);
        assert!(live.has_older);
    });
    // Loading the previous page stops at its own turn's first message.
    cx.update(|cx| {
        assert!(store.update(cx, |store, cx| store.load_older_messages(&id, cx)));
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(
            live.entries.first(),
            Some(&TranscriptEntry::User {
                text: "earlier question".to_owned(),
            })
        );
        assert_eq!(live.entries.len(), tool_steps + 3);
        assert_eq!(live.seams, [2]);
        assert!(!live.has_older);
    });
}

#[gpui_kit::test]
fn opening_reconciles_provider_history_in_order_and_persists_provider_keys(
    cx: &mut TestAppContext,
) {
    cx.dispatcher.allow_parking();
    let (store, id, handles) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from("/project")));
        let id = store.update(cx, |store, _| {
            // Simulates an older import: the provider's newest-first page
            // stored the assistant reply before the user's question and
            // missed a later external exchange.
            store.seed_conversation_for_test(
                HarnessKind::OpenCode,
                "Imported",
                vec![
                    NewMessage::assistant("the answer", Some("opencode".into()), 11),
                    NewMessage::user("the question", Some("opencode".into()), 10),
                ],
            )
        });
        let (harness, handles) = TestHarness::new();
        *handles.transcript_items.lock() = vec![
            TranscriptItem {
                key: Some("msg_1:user".into()),
                entry: TranscriptEntry::User {
                    text: "the question".into(),
                },
                complete: true,
                said_at_ms: None,
                work: None,
            },
            TranscriptItem {
                key: Some("msg_1:part:0".into()),
                entry: TranscriptEntry::AssistantText {
                    text: "the answer".into(),
                },
                complete: true,
                said_at_ms: None,
                work: None,
            },
            TranscriptItem {
                key: Some("msg_2:user".into()),
                entry: TranscriptEntry::User {
                    text: "from another client".into(),
                },
                complete: true,
                said_at_ms: None,
                work: None,
            },
            TranscriptItem {
                key: Some("msg_2:part:0".into()),
                entry: TranscriptEntry::AssistantText {
                    text: "external reply".into(),
                },
                complete: true,
                said_at_ms: None,
                work: None,
            },
        ];
        store.update(cx, |store, _| {
            self_connected_offline_test(store, HarnessKind::OpenCode, harness, test_caps(true));
        });
        (store, id, handles)
    });

    let imported: Vec<i64> = cx.update(|cx| {
        let live = store.read(cx).live(&id).expect("live");
        live.persisted.iter().flatten().copied().collect()
    });

    // Opening attaches and reconciles the provider transcript.
    cx.update(|cx| {
        store.update(cx, |store, cx| store.open_conversation(&id, cx));
    });
    wait_until(cx, |cx| {
        let state = store.read(cx);
        state.chats.iter().all(|(_, chat)| !chat.attaching)
            && state.live(&id).is_some_and(|live| live.entries.len() == 4)
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert_eq!(
            live.entries,
            vec![
                TranscriptEntry::User {
                    text: "the question".into(),
                },
                TranscriptEntry::AssistantText {
                    text: "the answer".into(),
                },
                TranscriptEntry::User {
                    text: "from another client".into(),
                },
                TranscriptEntry::AssistantText {
                    text: "external reply".into(),
                },
            ]
        );
        assert!(live.persisted.iter().all(Option::is_some));
        let messages = state
            .db
            .direct()
            .messages(&id, None)
            .expect("canonical history");
        assert_eq!(messages.len(), 4);
        let keys: Vec<Option<&str>> = messages
            .iter()
            .map(|message| message.provider_key.as_deref())
            .collect();
        assert_eq!(
            keys,
            vec![
                Some("msg_1:user"),
                Some("msg_1:part:0"),
                Some("msg_2:user"),
                Some("msg_2:part:0"),
            ]
        );
        // The two pre-existing rows keep their ids while moving into
        // provider order.
        assert_eq!([messages[1].id, messages[0].id], imported[..]);
        // External rows are persisted canonically too.
        assert_eq!(
            live.persisted,
            messages
                .iter()
                .map(|message| Some(message.id))
                .collect::<Vec<_>>()
        );
    });

    // A repeated reconciliation is a no-op and does not duplicate rows.
    let items = handles.transcript_items.lock().clone();
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_provider_transcript(
                &id,
                HarnessKind::OpenCode,
                &format!("native-{id}"),
                Ok(items.clone()),
                cx,
            );
        });
        let messages = store
            .read(cx)
            .db
            .direct()
            .messages(&id, None)
            .expect("canonical history");
        assert_eq!(messages.len(), 4);
        assert_eq!(
            messages
                .iter()
                .map(|message| message.id)
                .collect::<Vec<_>>(),
            vec![imported[1], imported[0], messages[2].id, messages[3].id]
        );
    });
}

#[gpui_kit::test]
fn provider_events_reconcile_external_turns_from_another_client(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, id, handles) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from("/project")));
        let id = store.update(cx, |store, _| {
            store.seed_conversation_for_test(
                HarnessKind::OpenCode,
                "Shared",
                vec![
                    NewMessage::user("first", Some("opencode".into()), 10),
                    NewMessage::assistant("answer", Some("opencode".into()), 11),
                ],
            )
        });
        let (harness, handles) = TestHarness::new();
        *handles.transcript_items.lock() = vec![
            TranscriptItem {
                key: Some("msg_1:user".into()),
                entry: TranscriptEntry::User {
                    text: "first".into(),
                },
                complete: true,
                said_at_ms: None,
                work: None,
            },
            TranscriptItem {
                key: Some("msg_1:part:0".into()),
                entry: TranscriptEntry::AssistantText {
                    text: "answer".into(),
                },
                complete: true,
                said_at_ms: None,
                work: None,
            },
        ];
        store.update(cx, |store, _| {
            self_connected_offline_test(store, HarnessKind::OpenCode, harness, test_caps(true));
        });
        (store, id, handles)
    });

    // Another client sent a prompt on the same OpenCode session. openAE
    // gets an execution event (no user-message event exists), reconciles
    // the transcript and adds the external exchange in order.
    *handles.transcript_items.lock() = vec![
        TranscriptItem {
            key: Some("msg_1:user".into()),
            entry: TranscriptEntry::User {
                text: "first".into(),
            },
            complete: true,
            said_at_ms: None,
            work: None,
        },
        TranscriptItem {
            key: Some("msg_1:part:0".into()),
            entry: TranscriptEntry::AssistantText {
                text: "answer".into(),
            },
            complete: true,
            said_at_ms: None,
            work: None,
        },
        TranscriptItem {
            key: Some("msg_2:user".into()),
            entry: TranscriptEntry::User {
                text: "from desktop".into(),
            },
            complete: true,
            said_at_ms: None,
            work: None,
        },
        TranscriptItem {
            key: Some("msg_2:part:0".into()),
            entry: TranscriptEntry::AssistantText {
                text: "desktop reply".into(),
            },
            complete: true,
            said_at_ms: None,
            work: None,
        },
    ];
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(&id, AgentEvent::TurnStarted, cx);
        });
    });
    wait_until(cx, |cx| {
        let state = store.read(cx);
        state.chats.iter().all(|(_, chat)| !chat.syncing.running())
            && state.live(&id).is_some_and(|live| {
                live.entries.len() == 4
                    && live.entries.last()
                        == Some(&TranscriptEntry::AssistantText {
                            text: "desktop reply".into(),
                        })
            })
    });
    cx.update(|cx| {
        let messages = store
            .read(cx)
            .db
            .direct()
            .messages(&id, None)
            .expect("canonical history");
        assert_eq!(
            messages
                .iter()
                .map(|message| message.provider_key.as_deref())
                .collect::<Vec<_>>(),
            vec![
                Some("msg_1:user"),
                Some("msg_1:part:0"),
                Some("msg_2:user"),
                Some("msg_2:part:0"),
            ]
        );
    });
}

fn test_activity(
    id: &str,
    kind: agent::activity::ActivityKind,
    provider: &str,
    status: agent::activity::ActivityStatus,
) -> agent::activity::ActivityInfo {
    let mut activity = agent::activity::ActivityInfo::new(id, provider, kind, "Work");
    activity.status = status;
    activity.started_at_ms = Some(1_700_000_000_000);
    activity
}

#[gpui_kit::test]
fn activities_merge_output_and_tools_and_outlive_the_turn(cx: &mut TestAppContext) {
    use agent::activity::{ActivityKind, ActivityStatus, ActivityToolCall};
    cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        store.update(cx, |store, cx| {
            let id = "activity-test".to_owned();
            store.apply_event_for_test(
                &id,
                AgentEvent::ActivityUpdated(test_activity(
                    "opencode:sub:ses_child",
                    ActivityKind::Subagent,
                    "opencode",
                    ActivityStatus::Running,
                )),
                cx,
            );
            store.apply_event_for_test(
                &id,
                AgentEvent::ActivityOutput {
                    id: "opencode:sub:ses_child".to_owned(),
                    text: "looking at the parser".to_owned(),
                },
                cx,
            );
            store.apply_event_for_test(
                &id,
                AgentEvent::ActivityTool {
                    activity_id: "opencode:sub:ses_child".to_owned(),
                    tool: ActivityToolCall {
                        id: "tool-1".to_owned(),
                        name: "grep".to_owned(),
                        summary: "fn parse".to_owned(),
                        status: ActivityStatus::Running,
                    },
                },
                cx,
            );
            // The main turn ending must not finish background work.
            store.apply_event_for_test(&id, AgentEvent::TurnCompleted(TurnOutcome::Completed), cx);
            let live = store.live(&id).expect("live");
            let activity = live
                .activities
                .iter()
                .find(|activity| activity.id == "opencode:sub:ses_child")
                .expect("activity kept");
            assert_eq!(activity.status, ActivityStatus::Running);
            assert_eq!(activity.output, "looking at the parser");
            assert_eq!(activity.tools.len(), 1);
            assert_eq!(activity.tools[0].name, "grep");

            // Completion arrives and persists with the output tail.
            let mut done = test_activity(
                "opencode:sub:ses_child",
                ActivityKind::Subagent,
                "opencode",
                ActivityStatus::Completed,
            );
            done.completed_at_ms = Some(1_700_000_065_000);
            store.apply_event_for_test(&id, AgentEvent::ActivityUpdated(done), cx);
            let persisted = store
                .db
                .direct()
                .activities(&id)
                .expect("persisted activities");
            assert_eq!(persisted.len(), 1);
            assert_eq!(persisted[0].status, "completed");
            assert!(persisted[0].output.contains("looking at the parser"));
        });
    });
}

#[gpui_kit::test]
fn reconcile_stops_unreported_work_and_connection_loss_stops_the_rest(cx: &mut TestAppContext) {
    use agent::activity::{ActivityKind, ActivityStatus};
    cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        store.update(cx, |store, cx| {
            let id = "activity-reconcile".to_owned();
            store.live_mut_for_test(&id).harness = HarnessKind::Claude;
            let mut first = test_activity(
                "claude:t1",
                ActivityKind::BackgroundTask,
                "claude",
                ActivityStatus::Running,
            );
            first.scope = Some("background".to_owned());
            let mut second = test_activity(
                "claude:t2",
                ActivityKind::Subagent,
                "claude",
                ActivityStatus::Running,
            );
            second.scope = Some("background".to_owned());
            store.apply_event_for_test(&id, AgentEvent::ActivityUpdated(first.clone()), cx);
            store.apply_event_for_test(&id, AgentEvent::ActivityUpdated(second), cx);
            // The authoritative list now reports only t1.
            store.apply_event_for_test(
                &id,
                AgentEvent::ActivitiesReconciled {
                    provider: "claude".to_owned(),
                    scope: "background".to_owned(),
                    activities: vec![first],
                },
                cx,
            );
            let live = store.live(&id).expect("live");
            let t2 = live
                .activities
                .iter()
                .find(|activity| activity.id == "claude:t2")
                .expect("t2 kept as stopped");
            assert_eq!(t2.status, ActivityStatus::Stopped);
            assert!(
                t2.error
                    .as_deref()
                    .unwrap_or_default()
                    .contains("No longer reported")
            );

            // Losing the connection stops everything still running.
            store.apply_event_for_test(
                &id,
                AgentEvent::SessionLost(AgentError::new(
                    ErrorCategory::Connection,
                    "claude stopped".to_owned(),
                )),
                cx,
            );
            let live = store.live(&id).expect("live");
            assert!(
                live.activities
                    .iter()
                    .all(|activity| activity.status.is_terminal())
            );
        });
    });
}

#[gpui_kit::test]
fn reloaded_running_activities_never_read_as_running(cx: &mut TestAppContext) {
    use agent::activity::{ActivityKind, ActivityStatus};
    cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        store.update(cx, |store, cx| {
            let id = "activity-reload".to_owned();
            store.apply_event_for_test(
                &id,
                AgentEvent::ActivityUpdated(test_activity(
                    "codex:cmd:1",
                    ActivityKind::Process,
                    "codex",
                    ActivityStatus::Running,
                )),
                cx,
            );
            // A fresh live session rebuilt from the database sees the
            // snapshot as interrupted, never running.
            let record = store
                .db
                .direct()
                .conversation(&id)
                .expect("read conversation")
                .expect("conversation exists");
            let rebuilt = read_live(store.db.direct(), &record);
            let activity = rebuilt
                .activities
                .iter()
                .find(|activity| activity.id == "codex:cmd:1")
                .expect("activity reloaded");
            assert_eq!(activity.status, ActivityStatus::Interrupted);
            assert!(activity.completed_at_ms.is_some());
        });
    });
}

#[gpui_kit::test]
fn an_interrupted_activity_revives_when_the_provider_reports_it_again(cx: &mut TestAppContext) {
    use agent::activity::{ActivityKind, ActivityStatus};
    cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        store.update(cx, |store, cx| {
            let id = "activity-revive".to_owned();
            store.live_mut_for_test(&id).harness = HarnessKind::Codex;
            let mut running = test_activity(
                "codex:thr_child",
                ActivityKind::Subagent,
                "codex",
                ActivityStatus::Running,
            );
            running.model = Some("gpt-5.6-luna".to_owned());
            running.model_reported = true;
            store.apply_event_for_test(&id, AgentEvent::ActivityUpdated(running.clone()), cx);
            // Connection loss stops it (the restart-reload shape too).
            store.apply_event_for_test(
                &id,
                AgentEvent::SessionLost(AgentError::new(
                    ErrorCategory::Connection,
                    "app-server stopped".to_owned(),
                )),
                cx,
            );
            let live = store.live(&id).expect("live");
            let stopped = live
                .activities
                .iter()
                .find(|activity| activity.id == "codex:thr_child")
                .expect("stopped activity");
            assert_eq!(stopped.status, ActivityStatus::Stopped);
            assert!(stopped.completed_at_ms.is_some());
            assert!(stopped.error.is_some());

            // The provider re-reports it on reattach: it revives with no
            // stale completion time or termination error.
            store.apply_event_for_test(&id, AgentEvent::ActivityUpdated(running), cx);
            let live = store.live(&id).expect("live");
            let revived = live
                .activities
                .iter()
                .find(|activity| activity.id == "codex:thr_child")
                .expect("revived activity");
            assert_eq!(revived.status, ActivityStatus::Running);
            assert_eq!(revived.completed_at_ms, None);
            assert_eq!(revived.error, None);
            assert_eq!(revived.model.as_deref(), Some("gpt-5.6-luna"));
        });
    });
}

fn permission(id: &str) -> PermissionRequest {
    PermissionRequest {
        id: id.to_owned(),
        action: "bash".to_owned(),
        title: format!("Run {id}?"),
        resources: vec![id.to_owned()],
    }
}

#[gpui_kit::test]
fn a_second_request_waits_its_turn_instead_of_replacing_the_first(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        store.update(cx, |store, cx| {
            for id in ["one", "two"] {
                store.apply_event_for_test(
                    TEST_CONVERSATION,
                    AgentEvent::PermissionAsked(permission(id)),
                    cx,
                );
            }
            let live = store.live(TEST_CONVERSATION).expect("live");
            assert_eq!(live.held.len(), 2);
            assert_eq!(live.pending_permission(), Some(&permission("one")));

            let live = store.live_mut_for_test(TEST_CONVERSATION);
            live.settle("one");
            assert_eq!(live.pending_permission(), Some(&permission("two")));
            assert!(matches!(
                live.status,
                SessionLiveStatus::WaitingPermission(_)
            ));
            live.settle("two");
            assert_eq!(live.status, SessionLiveStatus::Running);
        });
    });
}

fn mode(id: &str, access: ModeAccess) -> AgentKindRef {
    AgentKindRef {
        id: id.to_owned(),
        name: id.to_owned(),
        description: String::new(),
        access: Some(access),
    }
}

#[gpui_kit::test]
fn the_permission_mode_follows_a_provider_switch_and_never_loosens(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        store.update(cx, |store, cx| {
            let id = store.seed_conversation_for_test(
                HarnessKind::Claude,
                "Modes",
                vec![NewMessage::user("Hi", Some("claude".to_owned()), 1)],
            );
            for (kind, agents) in [
                (
                    HarnessKind::Claude,
                    vec![
                        mode("default", ModeAccess::Ask),
                        mode("plan", ModeAccess::ReadOnly),
                    ],
                ),
                (
                    HarnessKind::Codex,
                    vec![
                        mode("workspace", ModeAccess::Edits),
                        mode("ask", ModeAccess::Ask),
                        mode("full-access", ModeAccess::Full),
                    ],
                ),
            ] {
                store.providers[kind].catalog = Some(Catalog {
                    agents,
                    ..Catalog::default()
                });
            }
            store.set_mode(&id, mode("default", ModeAccess::Ask), cx);

            // The chooser shows the destination's own modes as soon as the
            // switch is staged, on the closest one that allows no more.
            store.stage_provider(&id, HarnessKind::Codex, cx);
            let choice = store.mode_choice(&id).expect("codex modes");
            assert_eq!(choice.provider, HarnessKind::Codex);
            assert_eq!(choice.current.id, "ask");

            // Picking there is staged with the switch and leaves the mode of
            // the current provider alone.
            store.set_mode(&id, mode("workspace", ModeAccess::Edits), cx);
            assert_eq!(store.mode_choice(&id).unwrap().current.id, "workspace");
            assert_eq!(store.live(&id).unwrap().agent.as_deref(), Some("default"));

            store.clear_pending_switch(&id, cx);
            let choice = store.mode_choice(&id).expect("claude modes");
            assert_eq!(choice.provider, HarnessKind::Claude);
            assert_eq!(choice.current.id, "default");
        });
    });
}

#[gpui_kit::test]
fn a_full_mode_auto_accepts_permissions_and_prompt_keeps_them(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, id, handles) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let (harness, handles) = TestHarness::new();
        let id = store.update(cx, |store, _| {
            self_connected_offline_test(store, HarnessKind::OpenCode, harness, test_caps(false));
            store.providers[HarnessKind::OpenCode].catalog = Some(Catalog {
                agents: vec![mode("build", ModeAccess::Full)],
                permissions: vec![
                    mode("prompt", ModeAccess::Ask),
                    mode("autoaccept", ModeAccess::Full),
                ],
                ..Catalog::default()
            });
            let id = store.seed_conversation_for_test(
                HarnessKind::OpenCode,
                "Auto accept",
                vec![NewMessage::user("Hi", Some("opencode".to_owned()), 1)],
            );
            let live = store.live_mut_for_test(&id);
            live.agent = Some("build".to_owned());
            live.permission = Some("autoaccept".to_owned());
            id
        });
        (store, id, handles)
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(&id, AgentEvent::PermissionAsked(permission("auto")), cx);
        });
    });
    wait_until(cx, |_| {
        handles
            .decided
            .lock()
            .contains(&("auto".to_owned(), PermissionDecision::AllowOnce))
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let live = state.live(&id).expect("live");
        assert!(live.pending_permission().is_none());
    });
    // With the provider-facing permission at prompt, the request stays for the user.
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.live_mut_for_test(&id).permission = Some("prompt".to_owned());
            store.apply_event_for_test(&id, AgentEvent::PermissionAsked(permission("ask")), cx);
        });
    });
    cx.update(|cx| {
        let live = store.read(cx).live(&id).expect("live");
        assert_eq!(live.pending_permission(), Some(&permission("ask")));
        assert!(!handles.decided.lock().iter().any(|(id, _)| id == "ask"));
    });
}

#[gpui_kit::test]
fn a_separate_permission_axis_is_offered_and_staged_independently(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        store.update(cx, |store, cx| {
            let id = store.seed_conversation_for_test(
                HarnessKind::Claude,
                "Two axes",
                vec![NewMessage::user("Hi", Some("claude".to_owned()), 1)],
            );
            store.providers[HarnessKind::Claude].catalog = Some(Catalog {
                agents: vec![
                    mode("default", ModeAccess::Ask),
                    mode("plan", ModeAccess::ReadOnly),
                ],
                ..Catalog::default()
            });
            store.providers[HarnessKind::Grok].catalog = Some(Catalog {
                agents: vec![
                    AgentKindRef {
                        id: "default".to_owned(),
                        name: "Agent".to_owned(),
                        description: String::new(),
                        access: None,
                    },
                    mode("plan", ModeAccess::ReadOnly),
                ],
                permissions: vec![
                    mode("ask", ModeAccess::Ask),
                    mode("auto", ModeAccess::Auto),
                    mode("always-approve", ModeAccess::Full),
                ],
                ..Catalog::default()
            });
            assert!(store.permission_choice(&id).is_none());
            store.stage_provider(&id, HarnessKind::Grok, cx);

            // The Claude chat asked before acting, so Grok opens on its Ask
            // permission, without touching Claude's own mode.
            let choice = store.permission_choice(&id).expect("Grok permissions");
            assert_eq!(choice.provider, HarnessKind::Grok);
            assert_eq!(choice.current.id, "ask");

            store.set_permission(&id, mode("auto", ModeAccess::Auto), cx);
            assert_eq!(store.permission_choice(&id).unwrap().current.id, "auto");
            assert_eq!(store.mode_choice(&id).unwrap().provider, HarnessKind::Grok);
            assert_eq!(store.live(&id).unwrap().agent, None);
            assert_eq!(store.live(&id).unwrap().permission, None);

            // A read-only session mode still limits the reach even with a
            // full permission mode.
            store.clear_pending_switch(&id, cx);
            let draft = store.make_draft(
                Draft {
                    kind: HarnessKind::Grok,
                    title: "Draft".to_owned(),
                    model: None,
                    effort: None,
                    mode: Some("plan".to_owned()),
                    permission: Some("always-approve".to_owned()),
                    place: None,
                    delegated: false,
                },
                cx,
            );
            assert_eq!(store.picked_access(&draft), Some(ModeAccess::ReadOnly));
            assert!(store.providers[HarnessKind::Grok].catalog.is_some());
        });
    });
}

/// The queue as it is in the app: nothing the window does waits for it, and
/// what comes out is still in order.
#[gpui_kit::test]
fn a_turn_goes_through_the_database_queue_in_order(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let db = Database::queued(SessionStore::open_in_memory().expect("open"));
    let (hold, held) = crossbeam_channel::bounded::<()>(0);
    let (store, handles, id) = cx.update(|cx| {
        let root = PathBuf::from("/project");
        let project = add_project(db.direct(), &root);
        let store = cx.new(|_| ChatStore::with_store(project, root, db.clone()));
        store.update(cx, |store, cx| {
            let (harness, handles) = TestHarness::new();
            self_connected_offline_test(store, HarnessKind::Claude, harness, test_caps(true));
            let id = store.seed_conversation_for_test(
                HarnessKind::Claude,
                "New chat",
                vec![NewMessage::user("Hello", Some("claude".to_owned()), 10)],
            );
            // The disk is busy with something else.
            db.write("wait", move |_| {
                let _ = held.recv();
                Ok(())
            });
            assert!(store.send(&id, "Fix the build".to_owned(), cx));
            let live = store.live(&id).expect("live");
            assert_eq!(live.title, "Fix the build");
            assert_eq!(live.entries.len(), 2);
            assert!(store.turn_active(&id));
            (cx.entity(), handles, id)
        })
    });
    assert!(handles.sent.lock().is_empty(), "it is not stored yet");
    drop(hold);
    wait_until(cx, |_| handles.sent.lock().len() == 1);
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            for event in [
                AgentEvent::TurnStarted,
                AgentEvent::TextStarted,
                AgentEvent::TextDelta {
                    delta: "Done.".to_owned(),
                },
                AgentEvent::TextEnded,
                AgentEvent::TurnCompleted(TurnOutcome::Completed),
            ] {
                store.apply_event_to(None, &id, event, cx);
            }
        });
    });
    db.finish();
    let said: Vec<String> = db
        .direct()
        .messages(&id, None)
        .expect("messages")
        .into_iter()
        .map(|message| message.text)
        .collect();
    assert_eq!(said, ["Hello", "Fix the build", "Done."]);
    // The list follows by itself.
    wait_until(cx, |cx| {
        let row = store.read(cx).row(&id);
        row.is_some_and(|row| {
            row.record.title == "Fix the build"
                && row
                    .execution
                    .as_ref()
                    .is_some_and(|turn| turn.state == ExecutionState::Completed)
        })
    });
    cx.update(|cx| {
        let store = store.read(cx);
        let record = db.direct().conversation(&id).expect("read").expect("there");
        let (live, stored) = (
            store.live(&id).expect("live"),
            read_live(db.direct(), &record),
        );
        assert_eq!(live.entries, stored.entries);
        assert_eq!(live.persisted, stored.persisted);
        assert_eq!(live.execution, stored.execution);
    });
}

#[gpui_kit::test]
fn a_provider_title_event_refreshes_and_marks_the_session(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, id, handles) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let (harness, handles) = TestHarness::new();
        let id = store.update(cx, |store, _| {
            store.set_marking(true);
            self_connected_offline_test(store, HarnessKind::Grok, harness, test_caps(true));
            store.seed_conversation_for_test(
                HarnessKind::Grok,
                "hello",
                vec![NewMessage::user("hello", Some("grok".to_owned()), 10)],
            )
        });
        let native = format!("native-{id}");
        handles.summaries.lock().push(SessionSummary {
            session: SessionRef {
                provider_session_id: native.clone(),
            },
            title: "Explain a blue sky".to_owned(),
            named: true,
            agent: None,
            model: None,
            cost_usd: None,
            tokens: TokenCounts::default(),
            updated_unix: Some(20.0),
        });
        (store, id, handles)
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_batch(
                vec![SessionUpdate {
                    session: SessionRef {
                        provider_session_id: format!("native-{id}"),
                    },
                    event: AgentEvent::TitleChanged {
                        title: "Explain a blue sky".to_owned(),
                    },
                }],
                HarnessKind::Grok,
                cx,
            );
        });
    });
    let expected = agent::titles::marked("Explain a blue sky");
    wait_until(cx, |cx| {
        let state = store.read(cx);
        state
            .live(&id)
            .is_some_and(|live| live.title == "Explain a blue sky")
            && state
                .db
                .direct()
                .chat_titles(&id)
                .ok()
                .flatten()
                .and_then(|titles| titles.given)
                .as_deref()
                == Some(expected.as_str())
    });
    let _ = handles;
}

#[gpui_kit::test]
fn a_catalog_event_reloads_what_the_provider_now_offers(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, id, handles) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let (harness, handles) = TestHarness::new();
        let id = store.update(cx, |store, _| {
            self_connected_offline_test(store, HarnessKind::Grok, harness, test_caps(true));
            store.seed_conversation_for_test(
                HarnessKind::Grok,
                "Chat",
                vec![NewMessage::user("hello", Some("grok".to_owned()), 10)],
            )
        });
        (store, id, handles)
    });
    *handles.catalog.lock() = Catalog {
        efforts: vec![ModelEfforts {
            provider_id: "xai".to_owned(),
            model_id: "grok-4.7".to_owned(),
            levels: vec!["low".to_owned(), "high".to_owned()],
            default: Some("high".to_owned()),
        }],
        ..Catalog::default()
    };
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_batch(
                vec![SessionUpdate {
                    session: SessionRef {
                        provider_session_id: format!("native-{id}"),
                    },
                    event: AgentEvent::CatalogChanged,
                }],
                HarnessKind::Grok,
                cx,
            );
        });
    });
    wait_until(cx, |cx| {
        let state = store.read(cx);
        state.providers[HarnessKind::Grok]
            .catalog
            .as_ref()
            .and_then(|catalog| catalog.efforts.first())
            .is_some_and(|efforts| efforts.levels == ["low", "high"])
    });
}

fn delegation_catalog() -> Catalog {
    let sonnet = ModelRef {
        provider_id: "anthropic".to_owned(),
        model_id: "sonnet-5.6".to_owned(),
        name: "Sonnet 5.6".to_owned(),
    };
    Catalog {
        agents: vec![AgentKindRef {
            id: "default".to_owned(),
            name: "Default".to_owned(),
            description: String::new(),
            access: Some(ModeAccess::Ask),
        }],
        default_agent: None,
        permissions: Vec::new(),
        models: vec![sonnet.clone()],
        efforts: vec![ModelEfforts {
            provider_id: "anthropic".to_owned(),
            model_id: "sonnet-5.6".to_owned(),
            levels: vec!["low".to_owned(), "medium".to_owned(), "high".to_owned()],
            default: Some("medium".to_owned()),
        }],
        windows: Vec::new(),
        default_model: Some(sonnet),
    }
}

fn connect_delegation_test(
    store: &mut ChatStore,
    kind: HarnessKind,
    capabilities: Capabilities,
) -> (TestHandles, Catalog) {
    let catalog = delegation_catalog();
    let (harness, handles) = TestHarness::new();
    *handles.catalog.lock() = catalog.clone();
    store
        .provider_prefs
        .preference_mut(kind.id())
        .allow_delegation = true;
    store.providers[kind].harness = Some(test_arc(harness));
    store.providers[kind].capabilities = Some(capabilities);
    store.providers[kind].catalog = Some(catalog.clone());
    (handles, catalog)
}

#[gpui_kit::test]
fn delegated_child_is_hidden_uses_default_effort_and_stays_on_its_handle(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, parent) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let parent = store.update(cx, |store, _| {
            store.seed_conversation_for_test(HarnessKind::OpenCode, "Parent", vec![])
        });
        (store, parent)
    });
    let (claude_handles, _) = cx.update(|cx| {
        store.update(cx, |store, _| {
            connect_delegation_test(store, HarnessKind::Claude, test_caps(false))
        })
    });
    let spawned = cx.update(|cx| {
        store.update(cx, |store, cx| {
            store
                .delegate(
                    &parent,
                    DelegationRequest {
                        agent: HarnessKind::Claude,
                        model: Some("Sonnet 5.6".to_owned()),
                        effort: None,
                        access: None,
                        worktree: false,
                        title: "Review auth".to_owned(),
                        task: "Review the auth flow".to_owned(),
                    },
                    cx,
                )
                .expect("spawn")
        })
    });
    assert_eq!(spawned.handle, "d1");
    assert_eq!(spawned.effort.as_deref(), Some("medium"));
    assert_eq!(spawned.access, "ask");
    assert!(!spawned.queued);
    let child = cx.update(|cx| {
        store
            .read(cx)
            .delegation_by_handle(&parent, "d1")
            .expect("delegation")
            .child_chat_id
    });

    // A delegated child cannot start a visible chat or another sub-agent.
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            assert!(
                store
                    .start_for_agent(
                        &child,
                        HarnessKind::Claude,
                        "Nested".to_owned(),
                        "Should not start",
                        false,
                        cx,
                    )
                    .is_err()
            );
            assert!(
                store
                    .delegate(
                        &child,
                        DelegationRequest {
                            agent: HarnessKind::OpenCode,
                            model: None,
                            effort: None,
                            access: None,
                            worktree: false,
                            title: "Nested".to_owned(),
                            task: "Should not start".to_owned(),
                        },
                        cx,
                    )
                    .is_err()
            );
        });
    });

    wait_until(cx, |cx| {
        !claude_handles.sent.lock().is_empty()
            && store.read(cx).live(&child).is_some()
            && store.read(cx).row(&child).is_some()
    });
    // Hidden from the user's list, still a normal conversation with the task.
    cx.update(|cx| {
        assert!(store.read(cx).row(&parent).is_some());
        assert!(store.read(cx).row(&child).unwrap().record.delegated);
    });
    let sent = claude_handles.sent.lock()[0].1.clone();
    assert!(sent.contains("Review the auth flow"), "{sent}");
    let setup = claude_handles.setups.lock()[0].clone();
    assert_eq!(setup.effort.as_deref(), Some("medium"));
    assert_eq!(
        setup.model.as_ref().map(|m| m.model_id.as_str()),
        Some("sonnet-5.6")
    );

    // The child answers; it becomes completed and the parent keeps the run.
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(&child, AgentEvent::TurnStarted, cx);
            store.apply_event_for_test(
                &child,
                AgentEvent::TextDelta {
                    delta: "Auth retry looks right.".to_owned(),
                },
                cx,
            );
            store.apply_event_for_test(&child, AgentEvent::TextEnded, cx);
            store.apply_event_for_test(
                &child,
                AgentEvent::TurnCompleted(TurnOutcome::Completed),
                cx,
            );
        });
    });
    wait_until(cx, |cx| {
        store
            .read(cx)
            .delegation_by_handle(&parent, "d1")
            .is_some_and(|record| record.state == sessions::DelegationState::Completed)
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let summary = state.delegation_summary(&parent);
        assert_eq!(summary.active, 0);
        assert_eq!(summary.runs.len(), 1);
        assert_eq!(summary.runs[0].record.handle, "d1");
        let answer = state.delegation_answer(&child);
        assert!(answer.contains("Auth retry looks right."), "{answer}");
    });

    // A follow-up reopens the same run instead of spawning another child.
    let rx = cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.message_delegation(&parent, "d1", "Please also check refresh.", cx)
        })
    });
    let mut result = None;
    wait_until(cx, |_| {
        if let Ok(value) = rx.try_recv() {
            result = Some(value);
            true
        } else {
            false
        }
    });
    let record = result.expect("answer").expect("sent");
    assert_eq!(record.handle, "d1");
    assert_eq!(record.state, sessions::DelegationState::Running);
    cx.update(|cx| {
        assert_eq!(store.read(cx).delegation_runs(&parent).len(), 1);
    });
    wait_until(cx, |_| claude_handles.sent.lock().len() >= 2);
    let follow_up = claude_handles.sent.lock()[1].1.clone();
    assert!(
        follow_up.contains("Please also check refresh."),
        "{follow_up}"
    );
}

#[gpui_kit::test]
fn a_delegated_child_waits_for_the_user_but_never_for_more_access(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, parent, child) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let parent = store.update(cx, |store, _| {
            connect_delegation_test(store, HarnessKind::Claude, test_caps(false));
            store.seed_conversation_for_test(HarnessKind::OpenCode, "Parent", vec![])
        });
        let child = store.update(cx, |store, cx| {
            store
                .delegate(
                    &parent,
                    DelegationRequest {
                        agent: HarnessKind::Claude,
                        model: None,
                        effort: None,
                        access: Some(ModeAccess::ReadOnly),
                        worktree: false,
                        title: "Read only".to_owned(),
                        task: "Read the flow".to_owned(),
                    },
                    cx,
                )
                .expect("spawn");
            store
                .delegation_by_handle(&parent, "d1")
                .expect("delegation")
                .child_chat_id
        });
        (store, parent, child)
    });
    wait_until(cx, |cx| store.read(cx).live(&child).is_some());
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(&child, AgentEvent::TurnStarted, cx);
            store.apply_event_for_test(
                &child,
                AgentEvent::PermissionAsked(PermissionRequest {
                    id: "p1".to_owned(),
                    action: "Bash".to_owned(),
                    title: "Run tests".to_owned(),
                    resources: vec!["cargo test".to_owned()],
                }),
                cx,
            );
        });
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let summary = state.delegation_summary(&parent);
        assert!(summary.needs_user.is_some());
        let run = summary
            .runs
            .iter()
            .find(|run| run.record.handle == "d1")
            .unwrap();
        assert_eq!(run.phase, DelegationPhase::WaitingUser);
        assert!(
            state
                .live(&parent)
                .is_some_and(|live| live.delegation_needs_input == Some(true))
        );
        assert!(state.waiting_on_user() >= 1);
    });

    // Asking for more access than the parent has is refused before any child exists.
    let refused = store.update(cx, |store, cx| {
        store.delegate(
            &parent,
            DelegationRequest {
                agent: HarnessKind::Claude,
                model: None,
                effort: None,
                access: Some(ModeAccess::Full),
                worktree: false,
                title: "Too much".to_owned(),
                task: "Do everything".to_owned(),
            },
            cx,
        )
    });
    assert!(refused.is_err());
    cx.update(|cx| {
        assert_eq!(store.read(cx).delegation_runs(&parent).len(), 1);
    });
}

#[gpui_kit::test]
fn stopping_a_parent_stops_its_delegated_children(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, parent, child) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let parent = store.update(cx, |store, _| {
            connect_delegation_test(store, HarnessKind::Claude, test_caps(false));
            store.seed_conversation_for_test(HarnessKind::OpenCode, "Parent", vec![])
        });
        let child = store.update(cx, |store, cx| {
            store
                .delegate(
                    &parent,
                    DelegationRequest {
                        agent: HarnessKind::Claude,
                        model: None,
                        effort: None,
                        access: None,
                        worktree: false,
                        title: "Work".to_owned(),
                        task: "Do the work".to_owned(),
                    },
                    cx,
                )
                .expect("spawn");
            store
                .delegation_by_handle(&parent, "d1")
                .expect("delegation")
                .child_chat_id
        });
        (store, parent, child)
    });
    wait_until(cx, |cx| store.read(cx).live(&child).is_some());
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(&child, AgentEvent::TurnStarted, cx);
            store.cancel_delegations_of(&parent, cx);
        });
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let mut runs = state.delegation_runs(&parent);
        let run = runs.remove(0);
        assert_eq!(run.phase, DelegationPhase::Cancelled);
        assert_eq!(state.delegation_summary(&parent).active, 0);
    });
}

#[gpui_kit::test]
fn a_delegated_question_is_reported_as_needing_the_user(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, parent, child) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let parent = store.update(cx, |store, _| {
            connect_delegation_test(store, HarnessKind::Claude, test_caps(false));
            store.seed_conversation_for_test(HarnessKind::OpenCode, "Parent", vec![])
        });
        let child = store.update(cx, |store, cx| {
            store
                .delegate(
                    &parent,
                    DelegationRequest {
                        agent: HarnessKind::Claude,
                        model: None,
                        effort: None,
                        access: None,
                        worktree: false,
                        title: "Ask first".to_owned(),
                        task: "Ask which branch".to_owned(),
                    },
                    cx,
                )
                .expect("spawn");
            store
                .delegation_by_handle(&parent, "d1")
                .expect("delegation")
                .child_chat_id
        });
        (store, parent, child)
    });
    wait_until(cx, |cx| store.read(cx).live(&child).is_some());
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(&child, AgentEvent::TurnStarted, cx);
            store.apply_event_for_test(
                &child,
                AgentEvent::QuestionAsked(agent::events::Question {
                    id: "q1".to_owned(),
                    title: "Which branch?".to_owned(),
                    fields: vec![agent::events::QuestionField::Text {
                        key: "branch".to_owned(),
                        title: "Branch".to_owned(),
                        description: None,
                        required: true,
                        number: false,
                    }],
                }),
                cx,
            );
        });
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let summary = state.delegation_summary(&parent);
        let run = summary.needs_user.expect("needs user");
        assert_eq!(run.phase, DelegationPhase::WaitingUser);
        assert!(matches!(
            run.held,
            Some(agent::events::HeldRequest::Question(_))
        ));
        assert!(
            state
                .live(&parent)
                .is_some_and(|live| live.delegation_needs_input == Some(false))
        );
    });
}

#[gpui_kit::test]
fn delegated_runs_queue_and_start_when_a_slot_frees(cx: &mut TestAppContext) {
    cx.dispatcher.allow_parking();
    let (store, parent) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(PathBuf::from(".")));
        let parent = store.update(cx, |store, _| {
            connect_delegation_test(store, HarnessKind::Claude, test_caps(false));
            store.seed_conversation_for_test(HarnessKind::OpenCode, "Parent", vec![])
        });
        (store, parent)
    });
    let queued = cx.update(|cx| {
        store.update(cx, |store, cx| {
            let mut last = None;
            for ix in 1..=4 {
                last = Some(
                    store
                        .delegate(
                            &parent,
                            DelegationRequest {
                                agent: HarnessKind::Claude,
                                model: None,
                                effort: None,
                                access: None,
                                worktree: false,
                                title: format!("Run {ix}"),
                                task: format!("Task {ix}"),
                            },
                            cx,
                        )
                        .expect("delegate"),
                );
            }
            last.expect("fourth run")
        })
    });
    assert_eq!(queued.handle, "d4");
    assert!(queued.queued);
    cx.update(|cx| {
        let state = store.read(cx);
        let summary = state.delegation_summary(&parent);
        assert_eq!(summary.active, 4);
        assert_eq!(summary.queued, 1);
        let d4 = state.delegation_by_handle(&parent, "d4").unwrap();
        assert_eq!(state.delegation_phase(&d4), DelegationPhase::Queued);
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store
                .cancel_delegation(&parent, "d1", cx)
                .expect("cancel d1");
        });
    });
    cx.update(|cx| {
        let state = store.read(cx);
        let summary = state.delegation_summary(&parent);
        assert_eq!(summary.queued, 0);
        let d4 = state.delegation_by_handle(&parent, "d4").unwrap();
        assert_eq!(d4.state, sessions::DelegationState::Running);
    });
}
