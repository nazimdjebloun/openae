use std::cell::RefCell;
use std::rc::Rc;

use super::header::conversation_markdown;
use super::*;
use agent::events::{AgentEvent, TranscriptEntry};
use gpui_kit::TestAppContext;

#[gpui_kit::test]
fn panel_renders_empty_running_and_held_states(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
    });
    let (store, session) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let session = "panel-test".to_owned();
        (store, session)
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.push_entry_for_test(
                &session,
                TranscriptEntry::User {
                    text: "Explain the chat architecture.".to_owned(),
                },
                cx,
            );
        });
    });
    let (panel_store, panel_session) = (store.clone(), session.clone());
    let built = Rc::new(RefCell::new(None));
    let built_in_window = built.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let panel =
            cx.new(|cx| ChatPanel::new(panel_store, panel_session, "Chat".into(), window, cx));
        *built_in_window.borrow_mut() = Some(panel.clone());
        gpui_kit::component::Root::new(panel, window, cx)
    });
    let panel = built
        .borrow_mut()
        .take()
        .expect("the window build ran its closure");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        assert!(panel.read(cx).shown);
    });

    // Running state with streaming text and multiple tool calls.
    let session_clone = session.clone();
    cx.update(|_, cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(&session_clone, AgentEvent::TurnStarted, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        assert_eq!(
            store.read(cx).live(&session).expect("live").status,
            SessionLiveStatus::Running
        );
    });

    // Permission hold renders the answer panel above the composer.
    let session_clone = session.clone();
    cx.update(|_, cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(
                &session_clone,
                AgentEvent::PermissionAsked(PermissionRequest {
                    id: "perm-1".to_owned(),
                    action: "bash".to_owned(),
                    title: "Run cargo test?".to_owned(),
                    resources: vec!["cargo test".to_owned()],
                }),
                cx,
            );
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let live = store.read(cx).live(&session).expect("live");
        assert!(live.pending_permission().is_some());
        let _ = window.draw(cx);
    });
}

#[test]
fn copied_conversation_omits_private_reasoning() {
    use crate::chat::store::HarnessKind;
    use agent::events::{TokenCounts, TranscriptEntry, Usage};

    let live = LiveSession {
        conversation_id: "test".to_owned(),
        began: None,
        seams: Vec::new(),
        harness: HarnessKind::OpenCode,
        native_session_id: None,
        folder: Default::default(),
        title: "Test".to_owned(),
        status: SessionLiveStatus::Idle,
        usage: Usage {
            cost_usd: None,
            tokens: TokenCounts::default(),
            tokens_of_turn: false,
        },
        entries: vec![
            TranscriptEntry::User {
                text: "Explain the repo".to_owned(),
            },
            TranscriptEntry::Reasoning {
                text: "private chain of thought".to_owned(),
            },
            TranscriptEntry::Tool {
                id: "1".to_owned(),
                name: "read_file".to_owned(),
                ok: Some(true),
                summary: "README.md".to_owned(),
            },
            TranscriptEntry::AssistantText {
                text: "It is a GPUI app.".to_owned(),
            },
        ],
        linked: Default::default(),
        persisted: vec![None; 4],
        said_at: std::collections::HashMap::new(),
        streaming_text: String::new(),
        streaming_thinking: "still private".to_owned(),
        steered: Vec::new(),
        held: Vec::new(),
        notices: Vec::new(),
        limits: Vec::new(),
        errors: Vec::new(),
        delegated: Default::default(),
        delegation_waiting: false,
        delegation_needs_input: None,
        delegation_queued: false,
        agent: None,
        permission: None,
        model: None,
        effort: None,
        execution: None,
        seen_execution_id: None,
        handoff: None,
        handovers: Default::default(),
        brought: Default::default(),
        activities: Arc::default(),
        has_older: false,
        oldest_seq: None,
    };
    let copied = conversation_markdown(&live);
    assert!(copied.contains("## User"));
    assert!(copied.contains("## Assistant"));
    assert!(copied.contains("- `read_file` (done): README.md"));
    assert!(!copied.contains("private chain of thought"));
    assert!(!copied.contains("still private"));
}

#[test]
fn usage_formatting_is_compact_and_exact_on_hover() {
    use agent::events::{TokenCounts, Usage};

    let usage = Usage {
        cost_usd: Some(0.0123),
        tokens: TokenCounts {
            input: 12345,
            output: 678,
            cache_read: 500,
            cache_write: 0,
            reasoning: 12,
        },
        tokens_of_turn: false,
    };
    assert_eq!(
        format_usage(&usage).as_deref(),
        Some("$0.012 · 13.0k tokens")
    );
    let tip = usage_tooltip(&usage);
    assert!(tip.contains("Cost $0.0123"));
    assert!(tip.contains("Input 12,345"));
    assert!(tip.contains("Output 678"));
    assert!(tip.contains("Cache read 500"));
    assert!(tip.contains("Reasoning 12"));
}

#[gpui_kit::test]
fn staged_switch_banner_undo_reverts_the_pending_model(cx: &mut TestAppContext) {
    use agent::events::ModelRef;
    use gpui_kit::test::TestWindowExt as _;

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
    });
    let (store, session) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let session = "panel-staged".to_owned();
        let current = ModelRef {
            provider_id: "anthropic".into(),
            model_id: "claude-a".into(),
            name: "OpenCode Model A".into(),
        };
        let next = ModelRef {
            provider_id: "anthropic".into(),
            model_id: "claude-b".into(),
            name: "OpenCode Model B".into(),
        };
        store.update(cx, |store, cx| {
            store.live_mut_for_test(&session).model = Some(current);
            // A canonical message makes this a started conversation, so
            // staging (not draft selection) is what the banner exercises.
            store.push_entry_for_test(
                &session,
                TranscriptEntry::User {
                    text: "Earlier message".to_owned(),
                },
                cx,
            );
            store.stage_model(&session, next, cx);
        });
        (store, session)
    });
    let (panel_store, panel_session) = (store.clone(), session.clone());
    let built = Rc::new(RefCell::new(None));
    let built_in_window = built.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let panel =
            cx.new(|cx| ChatPanel::new(panel_store, panel_session, "Chat".into(), window, cx));
        *built_in_window.borrow_mut() = Some(panel.clone());
        gpui_kit::component::Root::new(panel, window, cx)
    });
    let _panel = built.borrow_mut().take().expect("window built");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.update(|_, cx| {
        assert_eq!(
            store
                .read(cx)
                .staged_model(&session)
                .map(|model| model.model_id.as_str()),
            Some("claude-b")
        );
    });
    cx.update(|window, cx| {
        window.click("staged-switch-undo", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let state = store.read(cx);
        assert!(state.pending_switch(&session).is_none());
        assert_eq!(
            state
                .live(&session)
                .and_then(|live| live.model.as_ref())
                .map(|model| model.model_id.as_str()),
            Some("claude-a")
        );
    });
}

/// Draws until the activity panel is all the way in.
fn slide_in(cx: &mut gpui_kit::VisualTestContext) {
    const FRAME: std::time::Duration = std::time::Duration::from_millis(16);
    for _ in 0..60 {
        cx.executor().advance_clock(FRAME);
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        });
    }
}

#[gpui_kit::test]
fn activity_strip_opens_the_panel_and_detail_stays_put(cx: &mut TestAppContext) {
    use agent::activity::{ActivityInfo, ActivityKind, ActivityStatus};
    use gpui_kit::test::TestWindowExt as _;

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
    });
    let (store, session) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let session = "panel-activity".to_owned();
        store.update(cx, |store, cx| {
            store.push_entry_for_test(
                &session,
                TranscriptEntry::User {
                    text: "hi".to_owned(),
                },
                cx,
            );
        });
        (store, session)
    });
    let (panel_store, panel_session) = (store.clone(), session.clone());
    let built = Rc::new(RefCell::new(None));
    let built_in_window = built.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let panel =
            cx.new(|cx| ChatPanel::new(panel_store, panel_session, "Chat".into(), window, cx));
        *built_in_window.borrow_mut() = Some(panel.clone());
        gpui_kit::component::Root::new(panel, window, cx)
    });
    let panel = built.borrow_mut().take().expect("window built");
    cx.run_until_parked();
    // Activities arrive after the panel exists, like provider events.
    let session_clone = session.clone();
    cx.update(|_, cx| {
        store.update(cx, |store, cx| {
            let mut subagent = ActivityInfo::new(
                "opencode:sub:ses_child",
                "opencode",
                ActivityKind::Subagent,
                "Research the parser",
            );
            subagent.status = ActivityStatus::Running;
            subagent.started_at_ms = Some(crate::when::unix_now() * 1000 - 65_000);
            store.apply_event_for_test(&session_clone, AgentEvent::ActivityUpdated(subagent), cx);
            let mut server = ActivityInfo::new(
                "opencode:job:1",
                "opencode",
                ActivityKind::DevServer,
                "npm run dev",
            );
            server.status = ActivityStatus::Running;
            server.url = Some("http://localhost:5173/".to_string());
            server.can_stop = true;
            server.stop_handle = Some("job:1".to_string());
            store.apply_event_for_test(&session_clone, AgentEvent::ActivityUpdated(server), cx);
        });
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let state = store.read(cx);
        let live = state.live(&session).expect("live session");
        assert_eq!(
            live.activities.len(),
            2,
            "activities: {:?}",
            live.activities
                .iter()
                .map(|a| a.id.clone())
                .collect::<Vec<_>>()
        );
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    // The card above the composer opens in place, and so does a line in it.
    slide_in(cx);
    cx.update(|window, cx| {
        window.click("activity-tray-toggle", cx);
    });
    slide_in(cx);
    cx.update(|window, cx| {
        window.click("activity-tray-line-opencode:job:1", cx);
    });
    slide_in(cx);
    cx.update(|_, cx| {
        let panel = panel.read(cx);
        assert!(panel.activity.tray.open);
        assert_eq!(
            panel.activity.tray.peeked.as_deref(),
            Some("opencode:job:1")
        );
        assert!(!panel.activity.side.open);
    });
    cx.update(|window, cx| {
        window.click("activity-tray-toggle", cx);
    });
    slide_in(cx);
    // The counter opens the panel at the overview.
    cx.update(|window, cx| {
        window.click("activity-strip-counter", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let panel = panel.read(cx);
        assert!(panel.activity.side.open);
        assert_eq!(panel.activity.selected, None);
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    // A strip row opens that activity's detail.
    cx.update(|window, cx| {
        window.click("activity-strip-row-opencode:sub:ses_child", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let panel = panel.read(cx);
        assert!(panel.activity.side.open);
        assert_eq!(
            panel.activity.selected.as_deref(),
            Some("opencode:sub:ses_child")
        );
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    // The selected activity completing keeps the detail open.
    let session_clone = session.clone();
    cx.update(|_, cx| {
        store.update(cx, |store, cx| {
            let mut done = ActivityInfo::new(
                "opencode:sub:ses_child",
                "opencode",
                ActivityKind::Subagent,
                "Research the parser",
            );
            done.status = ActivityStatus::Completed;
            store.apply_event_for_test(&session_clone, AgentEvent::ActivityUpdated(done), cx);
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.update(|_, cx| {
        let panel = panel.read(cx);
        assert!(panel.activity.side.open);
        assert_eq!(
            panel.activity.selected.as_deref(),
            Some("opencode:sub:ses_child")
        );
    });
    // Clicked again, its row closes the panel, and once more opens it.
    for open in [false, true] {
        slide_in(cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            window.click("activity-strip-row-opencode:sub:ses_child", cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(panel.read(cx).activity.side.open, open));
    }
    // Back returns to the overview without closing the panel.
    slide_in(cx);
    cx.update(|window, cx| {
        window.click("activity-detail-back", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let panel = panel.read(cx);
        assert!(panel.activity.side.open);
        assert_eq!(panel.activity.selected, None);
    });
}

#[gpui_kit::test]
fn activity_panel_missing_selection_shows_a_dead_end_and_escape_closes(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
    });
    let (store, session) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let session = "panel-activity-missing".to_owned();
        store.update(cx, |store, cx| {
            store.push_entry_for_test(
                &session,
                TranscriptEntry::User {
                    text: "hi".to_owned(),
                },
                cx,
            );
        });
        (store, session)
    });
    let (panel_store, panel_session) = (store.clone(), session.clone());
    let built = Rc::new(RefCell::new(None));
    let built_in_window = built.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let panel =
            cx.new(|cx| ChatPanel::new(panel_store, panel_session, "Chat".into(), window, cx));
        *built_in_window.borrow_mut() = Some(panel.clone());
        gpui_kit::component::Root::new(panel, window, cx)
    });
    let panel = built.borrow_mut().take().expect("window built");
    cx.run_until_parked();

    // Selecting an activity that is not (or no longer) in the list
    // keeps the selection so the panel can say so explicitly.
    cx.update(|_, cx| {
        panel.update(cx, |this, cx| {
            this.open_activity_panel(Some("opencode:sub:gone".to_owned()), cx);
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.update(|_, cx| {
        let panel = panel.read(cx);
        assert!(panel.activity.side.open);
        assert_eq!(
            panel.activity.selected.as_deref(),
            Some("opencode:sub:gone")
        );
    });
    // Back from the dead end returns to the overview, still open.
    slide_in(cx);
    cx.update(|window, cx| {
        window.click("activity-detail-back", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let panel = panel.read(cx);
        assert!(panel.activity.side.open);
        assert_eq!(panel.activity.selected, None);
    });

    // Escape closes the panel (focus sits in the composer, the keydown
    // bubbles to the panel root handler).
    cx.update(|window, cx| {
        let handle = panel.read(cx).focus.clone();
        window.focus(&handle, cx);
        window.press("escape", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let panel = panel.read(cx);
        assert!(!panel.activity.side.open);
        assert_eq!(panel.activity.selected, None);
    });
}

#[gpui_kit::test]
fn a_pasted_link_becomes_the_tab_and_only_counts_once_sent(cx: &mut TestAppContext) {
    use crate::agent_tools::Owner;
    use crate::terminals::list;
    use gpui_kit::ClipboardItem;

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
    });
    let root = std::path::PathBuf::from(".");
    let store = cx.new(|_| ChatStore::new(root.clone()));
    store.update(cx, |store, cx| {
        let hello = TranscriptEntry::User {
            text: "Hello".to_owned(),
        };
        store.push_entry_for_test("chat", hello, cx);
    });
    let built = Rc::new(RefCell::new(None));
    let built_in_window = built.clone();
    let panel_store = store.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let panel =
            cx.new(|cx| ChatPanel::new(panel_store, "chat".into(), "Chat".into(), window, cx));
        *built_in_window.borrow_mut() = Some(panel.clone());
        gpui_kit::component::Root::new(panel, window, cx)
    });
    let panel = built.borrow_mut().take().expect("the panel was built");
    let terminal = cx.update(|_, cx| {
        let launch = terminal::Launch::in_folder(root.clone());
        list::open(root.clone(), launch, Owner::User, cx)
    });
    let link = terminal.read_with(cx, |terminal, _| TabLink::Terminal(terminal.id().clone()));
    let paste = |text: String, cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            let focus = panel.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
        cx.dispatch_action(Paste);
        cx.run_until_parked();
    };
    paste(link.to_string(), cx);
    paste(link.to_string(), cx);
    panel.read_with(cx, |panel, cx| {
        assert_eq!(panel.attachments.len(), 1);
        assert_eq!(panel.input.read(cx).value(), "");
    });
    terminal.read_with(cx, |terminal, _| assert!(terminal.given().is_empty()));

    // Among other words it is only words.
    paste(format!("see {link}"), cx);
    panel.read_with(cx, |panel, cx| {
        assert_eq!(panel.attachments.len(), 1);
        assert_eq!(panel.input.read(cx).value(), format!("see {link}"));
    });

    cx.update(|_, cx| panel.update(cx, |panel, cx| panel.give_tabs(cx)));
    terminal.read_with(cx, |terminal, _| assert!(terminal.given().has("chat")));

    // Another chat is pasted as itself, and is only shared once sent. This
    // one's own link is not.
    let other = store.update(cx, |store, _| {
        store.seed_conversation_for_test(HarnessKind::Codex, "Other", Vec::new())
    });
    paste(format!("openae://chat/{other}"), cx);
    paste("openae://chat/chat".to_owned(), cx);
    let shared = |cx: &mut gpui_kit::VisualTestContext| {
        store.read_with(cx, |store, _| {
            store.live("chat").expect("live").linked.contains(&other)
        })
    };
    panel.read_with(cx, |panel, _| {
        let names: Vec<_> = panel.attachments.iter().map(Attached::name).collect();
        assert_eq!(names.len(), 2);
        assert_eq!(names[1], "Other");
    });
    assert!(!shared(cx));
    cx.update(|_, cx| panel.update(cx, |panel, cx| panel.give_tabs(cx)));
    assert!(shared(cx));
    cx.update(|_, cx| panel.update(cx, |panel, _| panel.attachments.truncate(1)));

    // A tab closed meanwhile leaves the message instead of going out.
    cx.update(|window, cx| {
        list::end(&terminal, cx);
        panel.update(cx, |panel, cx| {
            assert!(!panel.tabs_still_open(window, cx));
            assert!(panel.attachments.is_empty());
        });
    });
}
