use super::*;
use crate::chat::store::{ErrorLine, HarnessKind, LiveSession};
use agent::events::{ErrorCategory, SessionLiveStatus, TokenCounts, TranscriptEntry, Usage};
use gpui_kit::TestAppContext;

fn session(entries: Vec<TranscriptEntry>, status: SessionLiveStatus) -> LiveSession {
    let persisted = vec![None; entries.len()];
    LiveSession {
        linked: Default::default(),
        conversation_id: "transcript-test".to_owned(),
        began: None,
        seams: Vec::new(),
        harness: HarnessKind::OpenCode,
        native_session_id: None,
        folder: Default::default(),
        title: "Test".to_owned(),
        status,
        usage: Usage {
            cost_usd: None,
            tokens: TokenCounts::default(),
            tokens_of_turn: false,
        },
        entries,
        persisted,
        said_at: std::collections::HashMap::new(),
        streaming_text: String::new(),
        streaming_thinking: String::new(),
        steered: Vec::new(),
        held: Vec::new(),
        notices: Vec::new(),
        limits: Vec::new(),
        errors: Vec::new(),
        agent: None,
        permission: None,
        model: None,
        effort: None,
        execution: None,
        seen_execution_id: None,
        handoff: None,
        handovers: Default::default(),
        brought: Default::default(),
        activities: std::sync::Arc::default(),
        delegated: std::sync::Arc::default(),
        delegation_waiting: false,
        delegation_needs_input: None,
        delegation_queued: false,
        has_older: false,
        oldest_seq: None,
    }
}

#[test]
fn groups_consecutive_tools_and_hides_reasoning_text() {
    let live = session(
        vec![
            TranscriptEntry::User {
                text: "Inspect the repo".to_owned(),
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
            TranscriptEntry::Tool {
                id: "2".to_owned(),
                name: "grep".to_owned(),
                ok: Some(true),
                summary: "fn main".to_owned(),
            },
            TranscriptEntry::AssistantText {
                text: "It is a GPUI app.".to_owned(),
            },
            TranscriptEntry::AssistantText {
                text: "Here is where to start.".to_owned(),
            },
        ],
        SessionLiveStatus::Idle,
    );
    let rows = build_rows(&live);
    assert_eq!(rows.len(), 3);
    assert!(matches!(&rows[0], ChatRow::User { .. }));
    match &rows[1] {
        ChatRow::Activity(group) => {
            assert_eq!(group.thoughts, 1);
            assert_eq!(group.tools.len(), 2);
            assert!(group.summary().contains("1 file"));
            assert!(group.summary().contains("searched the codebase"));
        }
        other => panic!("expected activity, got {other:?}"),
    }
    match &rows[2] {
        ChatRow::Assistant {
            text, streaming, ..
        } => {
            assert!(!streaming);
            assert_eq!(text, "It is a GPUI app.\n\nHere is where to start.");
        }
        other => panic!("expected assistant, got {other:?}"),
    }
    // The raw reasoning text never leaves build_rows.
    let debug = format!("{rows:?}");
    assert!(!debug.contains("private chain of thought"));
}

#[test]
fn running_turns_produce_waiting_and_streaming_rows() {
    let mut live = session(vec![], SessionLiveStatus::Running);
    let rows = build_rows(&live);
    assert!(matches!(
        rows.last(),
        Some(ChatRow::Working {
            kind: WorkingKind::Waiting
        })
    ));

    live.streaming_thinking = "hidden reasoning".to_owned();
    let rows = build_rows(&live);
    assert!(matches!(
        rows.last(),
        Some(ChatRow::Working {
            kind: WorkingKind::Analyzing
        })
    ));
    assert!(!format!("{rows:?}").contains("hidden reasoning"));

    live.streaming_thinking.clear();
    live.streaming_text = "Partial answer".to_owned();
    let rows = build_rows(&live);
    assert!(matches!(
        rows.first(),
        Some(ChatRow::Assistant {
            streaming: true,
            ..
        })
    ));
    assert!(matches!(
        rows.last(),
        Some(ChatRow::Working {
            kind: WorkingKind::Writing
        })
    ));
}

#[test]
fn unfinished_tools_show_running_only_while_turn_is_active() {
    let entries = vec![
        TranscriptEntry::Tool {
            id: "a".to_owned(),
            name: "bash".to_owned(),
            ok: None,
            summary: "cargo test".to_owned(),
        },
        TranscriptEntry::Tool {
            id: "b".to_owned(),
            name: "edit_file".to_owned(),
            ok: Some(false),
            summary: "permission denied".to_owned(),
        },
    ];
    let live = session(entries.clone(), SessionLiveStatus::Running);
    let rows = build_rows(&live);
    match &rows[0] {
        ChatRow::Activity(group) => {
            assert_eq!(
                group.tools[0].state,
                crate::chat::ui::activity::ToolState::Running
            );
            assert_eq!(
                group.tools[1].state,
                crate::chat::ui::activity::ToolState::Failed
            );
            assert_eq!(group.failed_count(), 1);
        }
        other => panic!("expected activity, got {other:?}"),
    }

    let live = session(entries, SessionLiveStatus::Idle);
    let rows = build_rows(&live);
    match &rows[0] {
        ChatRow::Activity(group) => {
            assert_eq!(
                group.tools[0].state,
                crate::chat::ui::activity::ToolState::Stopped
            );
        }
        other => panic!("expected activity, got {other:?}"),
    }
}

#[test]
fn retry_notices_and_row_keys_are_stable() {
    let mut live = session(
        vec![TranscriptEntry::User {
            text: "hi".to_owned(),
        }],
        SessionLiveStatus::Retrying {
            attempt: 2,
            message: "Rate limited".to_owned(),
            reason: Some("rate_limit".to_owned()),
            link: Some("https://example.test".to_owned()),
            resets_at: None,
            category: ErrorCategory::RateLimit,
        },
    );
    live.notices.push(NoticeLine {
        text: "Compacted".to_owned(),
        level: NoticeLevel::Info,
        at: 1,
    });
    let rows = build_rows(&live);
    assert_eq!(rows.len(), 3);
    let keys: Vec<String> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| row_key(row, index))
        .collect();
    assert_eq!(keys[0], "user:0");
    // A notice stays where it came; what goes on now is last.
    assert!(keys[1].starts_with("notice:"));
    assert!(keys[2].starts_with("retry"));
    assert!(matches!(rows[2], ChatRow::Retry { attempt: 2, .. }));
}

#[test]
fn provider_errors_build_expandable_error_rows_with_friendly_copy() {
    let mut live = session(vec![], SessionLiveStatus::Idle);
    live.errors.push(ErrorLine::new(
        ErrorCategory::RateLimit,
        None,
        "Too many requests [AI.Error.RateLimit] · HTTP 429",
    ));
    let rows = build_rows(&live);
    assert_eq!(rows.len(), 1);
    match &rows[0] {
        ChatRow::Error(error) => {
            assert_eq!(error.category, ErrorCategory::RateLimit);
            let (title, explanation) = error_copy(error.category);
            assert_eq!(title, "Rate limit reached");
            assert!(explanation.contains("limiting requests"));
            assert!(error.detail.contains("HTTP 429"));
        }
        other => panic!("expected an error row, got {other:?}"),
    }
}

#[test]
fn stable_row_keys_survive_older_history_being_prepended() {
    let mut live = session(
        vec![
            TranscriptEntry::User {
                text: "newer question".to_owned(),
            },
            TranscriptEntry::AssistantText {
                text: "newer answer".to_owned(),
            },
        ],
        SessionLiveStatus::Idle,
    );
    let keys = |live: &LiveSession| {
        let marks: Vec<_> = build_rows(live).iter().map(RowMark::new).collect();
        stable_row_keys(&marks)
    };
    let before = keys(&live);
    let mut older = vec![
        TranscriptEntry::User {
            text: "older question".to_owned(),
        },
        TranscriptEntry::AssistantText {
            text: "older answer".to_owned(),
        },
    ];
    older.append(&mut live.entries);
    live.entries = older;
    let after = keys(&live);
    assert_eq!(before.len(), 2);
    assert_eq!(after.len(), 4);
    assert_eq!(&after[2..], &before[..]);
}

#[test]
fn a_reply_keeps_its_key_while_streaming_and_after_it_is_whole() {
    let mut live = session(
        vec![TranscriptEntry::User {
            text: "question".to_owned(),
        }],
        SessionLiveStatus::Idle,
    );
    live.streaming_text = "half an answer".to_owned();
    let keys = |live: &LiveSession| {
        let marks: Vec<_> = build_rows(live).iter().map(RowMark::new).collect();
        stable_row_keys(&marks)
    };
    let streaming = keys(&live);
    assert_eq!(streaming.len(), 2);
    assert!(streaming[1].starts_with("assistant@"));

    live.streaming_text.clear();
    live.entries.push(TranscriptEntry::AssistantText {
        text: "half an answer".to_owned(),
    });
    live.persisted.push(None);
    let complete = keys(&live);
    assert_eq!(complete, streaming);

    let mut older = vec![
        TranscriptEntry::User {
            text: "older question".to_owned(),
        },
        TranscriptEntry::AssistantText {
            text: "older answer".to_owned(),
        },
    ];
    older.append(&mut live.entries);
    live.entries = older;
    live.persisted = vec![None; live.entries.len()];
    let after = keys(&live);
    assert_eq!(after.len(), 4);
    assert_eq!(&after[2..], &complete[..]);
}

#[test]
fn a_page_seam_keeps_a_tool_group_and_its_key_apart_from_older_steps() {
    let tool = |id: &str, step: &str| TranscriptEntry::Tool {
        id: id.to_owned(),
        name: "bash".to_owned(),
        ok: Some(true),
        summary: step.to_owned(),
    };
    let mut live = session(
        vec![tool("call-9", "newer 1"), tool("call-10", "newer 2")],
        SessionLiveStatus::Idle,
    );
    let keys = |live: &LiveSession| {
        let marks: Vec<_> = build_rows(live).iter().map(RowMark::new).collect();
        stable_row_keys(&marks)
    };
    let before = keys(&live);
    assert_eq!(before.len(), 1);

    let mut entries = vec![tool("call-0", "older 1"), tool("call-1", "older 2")];
    entries.append(&mut live.entries);
    live.entries = entries;
    live.persisted = vec![None; live.entries.len()];
    live.seams.push(2);
    let rows = build_rows(&live);
    assert_eq!(rows.len(), 2, "the seam starts a group of its own");
    let after = keys(&live);
    assert_eq!(after.len(), 2);
    assert_eq!(after[1], before[0]);
}

#[test]
fn empty_session_builds_no_rows() {
    let live = session(vec![], SessionLiveStatus::Idle);
    assert!(build_rows(&live).is_empty());
}

#[test]
fn markdown_blocks_use_the_translucent_block_surface() {
    let style = markdown_style(CODE_LINE);
    assert!(style.code_block.background.is_some());
    assert!(style.table.background.is_some());
    assert!(style.table_head.background.is_some());
    // Body and header surfaces are distinct tokens, both see-through while
    // the window is.
    let block = color::block_surface();
    let header = color::block_surface_header();
    assert_ne!(block, header);
    assert_eq!(block.a < 1., header.a < 1.);
}

#[test]
fn markdown_code_and_tables_are_rounded_and_scroll_both_ways() {
    let style = markdown_style(CODE_LINE);
    // Code blocks: rounded frame, both scroll axes.
    assert!(style.code_block.corner_radii.top_left.is_some());
    assert!(matches!(
        style.code_block.overflow.y,
        Some(Overflow::Scroll)
    ));
    assert!(matches!(
        style.code_block.overflow.x,
        Some(Overflow::Scroll)
    ));
    // Tables: rounded frame (the renderer rounds its row corners to
    // match) and horizontal scrolling.
    assert!(style.table.corner_radii.top_left.is_some());
    assert!(matches!(style.table.overflow.x, Some(Overflow::Scroll)));
    // Cells hold their content width on one line; the frame scrolls.
    assert!(matches!(
        style.table_cell.text.white_space,
        Some(gpui_kit::WhiteSpace::Nowrap)
    ));
    assert!(matches!(
        style.table_head.text.white_space,
        Some(gpui_kit::WhiteSpace::Nowrap)
    ));
}

#[test]
fn word_wrap_switches_code_and_table_layouts() {
    let wrapped_code = code_text_style(true);
    assert!(matches!(
        wrapped_code.code_block.text.white_space,
        Some(gpui_kit::WhiteSpace::Normal)
    ));
    let scrolling_code = code_text_style(false);
    assert!(matches!(
        scrolling_code.code_block.text.white_space,
        Some(gpui_kit::WhiteSpace::Nowrap)
    ));

    let wrapped_table = table_text_style(true);
    assert!(wrapped_table.table.overflow.x.is_none());
    assert!(matches!(
        wrapped_table.table_cell.text.white_space,
        Some(gpui_kit::WhiteSpace::Normal)
    ));
    assert!(matches!(
        wrapped_table.table_head.text.white_space,
        Some(gpui_kit::WhiteSpace::Normal)
    ));

    let scrolling_table = table_text_style(false);
    assert!(matches!(
        scrolling_table.table.overflow.x,
        Some(Overflow::Scroll)
    ));
    assert!(matches!(
        scrolling_table.table_cell.text.white_space,
        Some(gpui_kit::WhiteSpace::Nowrap)
    ));
}

#[gpui_kit::test]
fn a_code_block_wraps_when_its_word_wrap_button_is_clicked(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Context, Render, Window, div, px};

    struct Probe(&'static str);

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(300.))
                .child(agent_message_with_id("code-card", self.0))
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
    });
    let code = "~~~\na very long code line that has to wrap when word wrap is on for this narrow card\n~~~";
    let (_, cx) = cx.add_window_view(|_, _| Probe(code));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    let id: gpui_kit::ElementId = "code-card".into();
    let key = format!("{id:?}");
    let frame_id = format!("chat-code-{key}-0-frame");
    let wrap_id = format!("chat-code-{key}-0-actions-wrap");
    let viewport_id = format!("chat-code-{key}-0-viewport");
    let content_id = format!("chat-code-{key}-0-content");
    let before = cx.update(|window, _| window.find(frame_id.clone()).bounds().size.height);
    let initial_tip =
        cx.update(|window, _| window.find(wrap_id.clone()).label().map(|s| s.to_string()));
    assert_eq!(initial_tip.as_deref(), Some("Turn off word wrap"));
    // Word wrap is on by default. Turning it off puts the long line on one
    // line that scrolls sideways.
    cx.update(|window, cx| window.click(wrap_id.clone(), cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let after = cx.update(|window, _| window.find(frame_id).bounds().size.height);
    assert!(
        after < before,
        "turning word wrap off should make the card shorter: before {before:?}, after {after:?}"
    );
    let tip = cx.update(|window, _| window.find(wrap_id).label().map(|s| s.to_string()));
    assert_eq!(tip.as_deref(), Some("Word wrap"));
    let x_before = cx.update(|window, _| window.find(content_id.clone()).bounds().origin.x);
    cx.update(|window, cx| {
        window.scroll(
            viewport_id,
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(-80.), px(0.))),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let x_after = cx.update(|window, _| window.find(content_id).bounds().origin.x);
    assert!(
        x_after < x_before,
        "a horizontal wheel scroll should move the nowrap code left: before {x_before:?}, after {x_after:?}"
    );
}

#[gpui_kit::test]
fn a_table_wraps_its_cells_when_its_word_wrap_button_is_clicked(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Context, Render, Window, div, px};

    struct Probe(&'static str);

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(300.))
                .child(agent_message_with_id("table-card", self.0))
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
    });
    let table = "| Name | Description |\n| --- | --- |\n| foo | a long description that has to wrap over several lines when word wrap is on for this narrow card |";
    let (_, cx) = cx.add_window_view(|_, _| Probe(table));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    let id: gpui_kit::ElementId = "table-card".into();
    let key = format!("{id:?}");
    let frame_id = format!("chat-table-{key}-0-frame");
    let wrap_id = format!("chat-table-{key}-0-actions-wrap");
    let before = cx.update(|window, _| window.find(frame_id.clone()).bounds().size.height);
    let initial_tip =
        cx.update(|window, _| window.find(wrap_id.clone()).label().map(|s| s.to_string()));
    assert_eq!(initial_tip.as_deref(), Some("Turn off word wrap"));
    // Word wrap is on by default. Turning it off puts each row back on one line.
    cx.update(|window, cx| window.click(wrap_id.clone(), cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let after = cx.update(|window, _| window.find(frame_id).bounds().size.height);
    assert!(
        after < before,
        "turning table word wrap off should make the table shorter: before {before:?}, after {after:?}"
    );
    let tip = cx.update(|window, _| window.find(wrap_id).label().map(|s| s.to_string()));
    assert_eq!(tip.as_deref(), Some("Word wrap"));
}
