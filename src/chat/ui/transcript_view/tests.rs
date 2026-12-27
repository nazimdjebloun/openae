use super::*;
use std::cell::RefCell;
use std::rc::Rc;

use crate::chat::store::NoticeLine;
use crate::chat::ui::transcript::WorkingKind;
use agent::events::{AgentEvent, NoticeLevel, TranscriptEntry};
use gpui_kit::TestAppContext;

fn session() -> String {
    "test-session".to_owned()
}

/// Puts `row` at the top of the transcript with `offset` pixels above it.
fn scroll_to_row(view: &TranscriptView, row: usize, offset: Pixels) {
    let bounds = view
        .scroll
        .bounds_for_item(row)
        .unwrap_or_else(|| panic!("row {row} was laid out"));
    let top = bounds.top() - view.scroll.bounds().top() + offset;
    view.scroll.set_offset(point(px(0.), -top));
}

fn emit(cx: &mut TestAppContext, store: &Entity<ChatStore>, session: &str, event: AgentEvent) {
    let session = session.to_owned();
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(&session, event, cx);
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn streaming_and_tool_events_update_rows_and_stay_tail_following(cx: &mut TestAppContext) {
    let (store, session, view) = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let session = session();
        let view = cx.new(|cx| TranscriptView::new(store.clone(), session.clone(), cx));
        (store, session, view)
    });
    assert_eq!(cx.update(|cx| view.read(cx).rows.len()), 0);

    emit(cx, &store, &session, AgentEvent::TurnStarted);
    assert!(matches!(
        cx.update(|cx| view.read(cx).rows.last().cloned()),
        Some(ChatRow::Working { .. })
    ));

    emit(
        cx,
        &store,
        &session,
        AgentEvent::ToolStarted {
            id: "tool-1".to_owned(),
            title: Some("read_file".to_owned()),
            summary: "src/main.rs".to_owned(),
        },
    );
    emit(
        cx,
        &store,
        &session,
        AgentEvent::ToolCompleted {
            id: "tool-1".to_owned(),
            ok: true,
            summary: "fn main() {}".to_owned(),
        },
    );
    emit(
        cx,
        &store,
        &session,
        AgentEvent::ToolStarted {
            id: "tool-2".to_owned(),
            title: Some("powershell".to_owned()),
            summary: "cargo test".to_owned(),
        },
    );
    emit(
        cx,
        &store,
        &session,
        AgentEvent::ToolStarted {
            id: "tool-3".to_owned(),
            title: Some("grep".to_owned()),
            summary: "chat".to_owned(),
        },
    );
    emit(
        cx,
        &store,
        &session,
        AgentEvent::ToolStarted {
            id: "tool-4".to_owned(),
            title: Some("edit_file".to_owned()),
            summary: "src/chat/panel.rs".to_owned(),
        },
    );
    emit(
        cx,
        &store,
        &session,
        AgentEvent::ToolStarted {
            id: "tool-5".to_owned(),
            title: Some("edit_file".to_owned()),
            summary: "src/chat/ui/composer.rs".to_owned(),
        },
    );
    emit(
        cx,
        &store,
        &session,
        AgentEvent::TextDelta {
            delta: "I found the issue.\n\n```rust\nfn main() {}\n```".to_owned(),
        },
    );

    let rows = cx.update(|cx| view.read(cx).rows.clone());
    assert_eq!(rows.len(), 3);
    match &rows[0] {
        ChatRow::Activity(group) => {
            assert_eq!(group.tools.len(), 5);
            assert_eq!(group.thoughts, 0);
        }
        other => panic!("expected activity, got {other:?}"),
    }
    assert!(matches!(
        &rows[1],
        ChatRow::Assistant {
            streaming: true,
            ..
        }
    ));
    assert!(matches!(
        &rows[2],
        ChatRow::Working {
            kind: WorkingKind::Writing
        }
    ));
    let (count, following) = cx.update(|cx| {
        let view = view.read(cx);
        (view.rows.len(), view.at_bottom())
    });
    assert_eq!(count, 3);
    assert!(following);
}

#[gpui_kit::test]
fn a_tall_transcript_keeps_every_row_laid_out_and_follows_its_tail(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
    });
    let (store, session) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let session = session();
        store.update(cx, |store, cx| {
            for index in 0..30 {
                store.push_entry_for_test(
                    &session,
                    TranscriptEntry::User {
                        text: format!(
                            "Message {index}: enough words in this message that the bubble wraps over a line or two."
                        ),
                    },
                    cx,
                );
            }
        });
        (store, session)
    });
    let built = Rc::new(RefCell::new(None));
    let built_in_window = built.clone();
    let store_for_window = store.clone();
    let session_for_window = session.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            TranscriptView::new(store_for_window.clone(), session_for_window.clone(), cx)
        });
        *built_in_window.borrow_mut() = Some(view.clone());
        gpui_kit::component::Root::new(view, window, cx)
    });
    let view = built.borrow_mut().take().expect("window built");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = view.read(cx);
        let count = view.rows.len();
        assert_eq!(view.scroll.children_count(), count);
        assert!((0..count).all(|index| view.scroll.bounds_for_item(index).is_some()));
        assert!(view.scroll.max_offset().y > px(200.));
        assert!(view.at_bottom());
        assert_eq!(view.scroll.offset().y, -view.scroll.max_offset().y);
    });

    // Scrolled away, new rows below leave the reader where they are.
    let kept = cx.update(|_, cx| {
        let view = view.read(cx);
        let offset = -view.scroll.max_offset().y + px(240.);
        view.scroll.set_offset(point(px(0.), offset));
        offset
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.update(|_, cx| {
        store.update(cx, |store, cx| {
            store.push_entry_for_test(
                &session,
                TranscriptEntry::User {
                    text: "A message that arrives below the view.".to_owned(),
                },
                cx,
            );
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.scrolled_up());
        assert_eq!(view.scroll.offset().y, kept);
    });

    // Jumping to latest resumes following the tail as new rows arrive.
    cx.update(|_, cx| {
        view.update(cx, |view, cx| view.scroll_to_latest(cx));
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        store.update(cx, |store, cx| {
            store.push_entry_for_test(
                &session,
                TranscriptEntry::User {
                    text: "One more message at the tail.".to_owned(),
                },
                cx,
            );
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.at_bottom());
        assert_eq!(view.scroll.offset().y, -view.scroll.max_offset().y);
    });
}

#[gpui_kit::test]
fn realistic_long_conversation_renders_with_expanded_details(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
    });
    let (store, session) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let session = session();
        (store, session)
    });
    cx.update(|cx| {
        store.update(cx, |store, cx| {
            store.push_entry_for_test(
                &session,
                TranscriptEntry::User {
                    text: "Polish the chat transcript and composer.".to_owned(),
                },
                cx,
            );
            store.push_entry_for_test(
                &session,
                TranscriptEntry::Reasoning {
                    text: "secret internal reasoning that must never render".to_owned(),
                },
                cx,
            );
            for index in 0..8usize {
                store.push_entry_for_test(
                    &session,
                    TranscriptEntry::Tool {
                        id: format!("tool-{index}"),
                        name: match index % 4 {
                            0 => "read_file".to_owned(),
                            1 => "grep".to_owned(),
                            2 => "powershell".to_owned(),
                            _ => "edit_file".to_owned(),
                        },
                        ok: Some(index != 5),
                        summary: format!(
                            "line {} with a fairly long summary that should truncate in the row\nand stay complete when expanded",
                            index + 1
                        ),
                    },
                    cx,
                );
            }
            store.push_entry_for_test(
                &session,
                TranscriptEntry::AssistantText {
                    text: "## Summary\n\nI updated the layout:\n\n- compact tool rows\n- a real composer\n\n| Area | State | A very wide column that cannot fit the reading width on one line |\n| --- | --- | --- |\n| Transcript | Done | wide cell content wide cell content wide cell content |\n\n```rust\nfn main() { let message = \"a deliberately very long line of code that keeps going and going past any reasonable reading width so horizontal scrolling has something to scroll\"; println!(\"{message}\"); }\nfn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\nfn e() {}\nfn f() {}\nfn g() {}\nfn h() {}\nfn i() {}\nfn j() {}\nfn k() {}\nfn l() {}\nfn m() {}\nfn n() {}\nfn o() {}\nfn p() {}\nfn q() {}\nfn r() {}\nfn s() {}\nfn t() {}\nfn u() {}\nfn v() {}\nfn w() {}\nfn x() {}\nfn y() {}\nfn z() {}\n```\n\nSee [docs](https://example.test).".to_owned(),
                },
                cx,
            );
            let live = store.live_mut_for_test(&session);
            live.notices.push(NoticeLine {
                text: "Conversation compacted".to_owned(),
                level: NoticeLevel::Info,
                at: live.entries.len(),
            });
            cx.notify();
        });
    });
    cx.run_until_parked();
    let built = Rc::new(RefCell::new(None));
    let built_in_window = built.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| TranscriptView::new(store.clone(), session.clone(), cx));
        *built_in_window.borrow_mut() = Some(view.clone());
        gpui_kit::component::Root::new(view, window, cx)
    });
    let handle = built
        .borrow_mut()
        .take()
        .expect("the window build ran its closure");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.update(|window, cx| {
        let (row_index, group_key) = {
            let view = handle.read(cx);
            view.rows
                .iter()
                .enumerate()
                .find_map(|(index, row)| match row {
                    ChatRow::Activity(group) => Some((index, group.key.clone())),
                    _ => None,
                })
                .expect("an activity group row")
        };
        // Expanding a tool, showing all rows and opening the group all
        // change row heights; each must remeasure cleanly.
        handle.update(cx, |view, cx| {
            view.toggle_tool(row_index, "tool-0", cx);
            view.toggle_show_all(row_index, &group_key, cx);
        });
        let _ = window.draw(cx);
        handle.update(cx, |view, cx| {
            view.toggle_group(row_index, &group_key, cx);
        });
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn loading_older_history_keeps_the_reader_on_the_same_row(cx: &mut TestAppContext) {
    use crate::chat::store::HarnessKind;
    use gpui_kit::px;
    use sessions::NewMessage;

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
    });
    let (store, session) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let session = store.update(cx, |store, _| {
            let mut messages = vec![
                NewMessage::user("earlier question", Some("opencode".into()), 1),
                NewMessage::assistant("earlier answer", Some("opencode".into()), 2),
                NewMessage::user("do the long task", Some("opencode".into()), 3),
            ];
            for step in 0..150 {
                messages.push(NewMessage::tool(
                    "bash",
                    Some(true),
                    format!("step {step}"),
                    Some(format!("call-{step}")),
                    Some("opencode".into()),
                    4 + step * 2,
                ));
                messages.push(NewMessage::assistant(
                    format!("Answer {step}: a paragraph long enough to take a line or more.\n\n"),
                    Some("opencode".into()),
                    5 + step * 2,
                ));
            }
            store.seed_conversation_for_test(HarnessKind::OpenCode, "Long turn", messages)
        });
        (store, session)
    });
    let built = Rc::new(RefCell::new(None));
    let built_in_window = built.clone();
    let store_for_window = store.clone();
    let session_for_window = session.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            TranscriptView::new(store_for_window.clone(), session_for_window.clone(), cx)
        });
        *built_in_window.borrow_mut() = Some(view.clone());
        gpui_kit::component::Root::new(view, window, cx)
    });
    let view = built.borrow_mut().take().expect("window built");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let (anchor_key, activity_index) = cx.update(|_, cx| {
        let view = view.read(cx);
        let (index, _) = view
            .rows
            .iter()
            .enumerate()
            .find(|(_, row)| matches!(row, ChatRow::Activity(_)))
            .expect("activity row");
        (view.keys[index].clone(), index)
    });
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            scroll_to_row(view, activity_index, px(6.));
            cx.notify();
        });
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let max_before = cx.update(|_, cx| {
        let view = view.read(cx);
        let count = view.rows.len();
        assert_eq!(view.scroll.children_count(), count);
        assert!((0..count).all(|index| view.scroll.bounds_for_item(index).is_some()));
        view.scroll.max_offset().y
    });
    cx.update(|_, cx| {
        store.update(cx, |store, cx| {
            assert!(store.load_older_messages(&session, cx));
        });
    });
    cx.run_until_parked();
    for _ in 0..3 {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }
    cx.update(|_, cx| {
        let view = view.read(cx);
        let (top, offset) = view.top_row();
        assert_eq!(view.keys.get(top), Some(&anchor_key));
        assert_eq!(offset, px(6.));
        let count = view.rows.len();
        assert_eq!(view.scroll.children_count(), count);
        assert!((0..count).all(|index| view.scroll.bounds_for_item(index).is_some()));
        assert!(view.scroll.max_offset().y > max_before);
    });
}

#[gpui_kit::test]
fn a_finished_reply_keeps_the_reader_at_the_same_place_in_it(cx: &mut TestAppContext) {
    use gpui_kit::px;

    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
    });
    let (store, session, view) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let session = session();
        let view = cx.new(|cx| TranscriptView::new(store.clone(), session.clone(), cx));
        (store, session, view)
    });
    let built = Rc::new(RefCell::new(None));
    let built_in_window = built.clone();
    let view_for_window = view.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        *built_in_window.borrow_mut() = Some(view_for_window.clone());
        gpui_kit::component::Root::new(view_for_window, window, cx)
    });
    let _view = built.borrow_mut().take().expect("window built");
    emit(cx, &store, &session, AgentEvent::TurnStarted);
    emit(
        cx,
        &store,
        &session,
        AgentEvent::TextDelta {
            delta: "A line of the long answer that is still being written.\n\n".repeat(150),
        },
    );
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let (key, index) = cx.update(|_, cx| {
        let view = view.read(cx);
        let index = view
            .rows
            .iter()
            .position(|row| {
                matches!(
                    row,
                    ChatRow::Assistant {
                        streaming: true,
                        ..
                    }
                )
            })
            .expect("streaming reply row");
        (view.keys[index].clone(), index)
    });
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            scroll_to_row(view, index, px(24.));
            cx.notify();
        });
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.update(|_, cx| {
        let (top, offset) = view.read(cx).top_row();
        assert_eq!(
            (top, offset),
            (index, px(24.)),
            "the scroll took effect before the reply finished"
        );
    });
    cx.update(|_, cx| {
        store.update(cx, |store, cx| {
            store.apply_event_for_test(&session, AgentEvent::TextEnded, cx);
        });
        view.update(cx, |view, cx| {
            view.sync(cx);
            let (top, offset) = view.top_row();
            assert_eq!(view.keys.get(top), Some(&key));
            assert_eq!(offset, px(24.));
        });
    });
}

#[gpui_kit::test]
fn toggling_activity_and_tool_details_remembers_state(cx: &mut TestAppContext) {
    let (store, session) = cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let session = session();
        (store, session)
    });
    emit(
        cx,
        &store,
        &session,
        AgentEvent::ToolStarted {
            id: "t1".to_owned(),
            title: Some("read_file".to_owned()),
            summary: "README.md".to_owned(),
        },
    );
    emit(
        cx,
        &store,
        &session,
        AgentEvent::ToolCompleted {
            id: "t1".to_owned(),
            ok: true,
            summary: "README contents".to_owned(),
        },
    );
    let view = cx.update(|cx| cx.new(|cx| TranscriptView::new(store.clone(), session.clone(), cx)));
    cx.update(|cx| {
        view.update(cx, |view, cx| {
            let group_key = match &view.rows[0] {
                ChatRow::Activity(group) => group.key.clone(),
                other => panic!("expected activity, got {other:?}"),
            };
            view.toggle_tool(0, &group_key, cx);
            assert!(view.opened.tools.contains(&group_key));
            view.toggle_group(0, &group_key, cx);
            assert!(view.opened.turned_groups.contains(&group_key));
            view.toggle_show_all(0, &group_key, cx);
            assert!(view.opened.show_all_groups.contains(&group_key));
            // Toggling again restores how it started.
            view.toggle_group(0, &group_key, cx);
            assert!(!view.opened.turned_groups.contains(&group_key));
        });
    });
}

#[gpui_kit::test]
fn error_cards_expand_provider_details(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
    });
    let (store, session) = cx.update(|cx| {
        let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from(".")));
        let session = session();
        (store, session)
    });
    emit(
        cx,
        &store,
        &session,
        AgentEvent::Error(agent::events::AgentError::new(
            agent::events::ErrorCategory::RateLimit,
            "Too many requests [AI.Error.RateLimit] · HTTP 429",
        )),
    );
    let expanded_key = cx.update(|cx| {
        let view = cx.new(|cx| TranscriptView::new(store.clone(), session.clone(), cx));
        view.update(cx, |view, cx| {
            let key = match &view.rows[0] {
                ChatRow::Error(error) => transcript::error_key(error),
                other => panic!("expected an error card, got {other:?}"),
            };
            view.toggle_error(0, &key, cx);
            assert!(view.opened.errors.contains(&key));
            key
        })
    });
    let built = Rc::new(RefCell::new(None));
    let built_in_window = built.clone();
    let key_for_toggle = expanded_key.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| TranscriptView::new(store.clone(), session.clone(), cx));
        view.update(cx, |view, cx| {
            view.toggle_error(0, &key_for_toggle, cx);
        });
        *built_in_window.borrow_mut() = Some(view.clone());
        gpui_kit::component::Root::new(view, window, cx)
    });
    let handle = built
        .borrow_mut()
        .take()
        .expect("the window build ran its closure");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let view = handle.read(cx);
        assert!(view.opened.errors.contains(&expanded_key));
    });
}
