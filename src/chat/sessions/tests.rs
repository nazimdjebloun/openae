use super::*;

use std::cell::RefCell;
use std::rc::Rc;

use agent::events::AgentEvent;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use sessions::{DiscoveredSessionInput, NewMessage};

fn participation(provider_id: &str, first_used_at: i64) -> ProviderParticipation {
    ProviderParticipation {
        conversation_id: "conv".to_owned(),
        provider_id: provider_id.to_owned(),
        native_session_id: format!("native-{provider_id}"),
        agent: None,
        model: None,
        effort: None,
        first_used_at,
        last_used_at: first_used_at,
        left_behind: false,
    }
}

#[test]
fn model_labels_drop_the_opencode_prefix() {
    let model = ModelSpec {
        provider_id: "opencode".to_owned(),
        model_id: "big-pickle".to_owned(),
        name: "OpenCode Big Pickle".to_owned(),
    };
    assert_eq!(model_label(&model), "Big Pickle");
    let fallback = ModelSpec {
        provider_id: "opencode".to_owned(),
        model_id: "deepseek-v4".to_owned(),
        name: String::new(),
    };
    assert_eq!(model_label(&fallback), "deepseek-v4");
}

#[test]
fn provider_avatars_are_deduped_and_the_latest_provider_is_highlighted_on_top() {
    let participations = vec![
        participation("claude", 1),
        participation("codex", 2),
        participation("opencode", 3),
        // A duplicate provider never creates a second avatar.
        participation("codex", 4),
        // Unknown provider ids are not drawn with invented branding.
        participation("unknown-agent", 5),
    ];
    let avatars = avatar_providers(&participations, HarnessKind::OpenCode);
    assert_eq!(
        avatars,
        vec![
            (Harness::Claude, false),
            (Harness::Codex, false),
            (Harness::OpenCode, true),
        ]
    );
    // The active provider is on top even when it has no participation
    // row yet (only one real provider mark remains highlighted).
    let single = avatar_providers(&[participation("claude", 1)], HarnessKind::Codex);
    assert_eq!(
        single,
        vec![(Harness::Claude, false), (Harness::Codex, true)]
    );
    // Three distinct providers render oldest first and newest last.
    let three = avatar_providers(
        &[
            participation("opencode", 1),
            participation("claude", 2),
            participation("codex", 3),
        ],
        HarnessKind::Codex,
    );
    assert_eq!(
        three,
        vec![
            (Harness::OpenCode, false),
            (Harness::Claude, false),
            (Harness::Codex, true),
        ]
    );
}

#[gpui_kit::test]
fn sidebar_renders_all_groups_long_titles_three_providers_and_external_sessions(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::theme::install(cx);
    });
    let store = cx.new(|_| ChatStore::new(std::path::PathBuf::from("/project")));
    let now = when::unix_now();
    store.update(cx, |store, cx| {
            let model = sessions::ModelSpec {
                provider_id: "anthropic".to_owned(),
                model_id: "sonnet".to_owned(),
                name: "Claude Sonnet".to_owned(),
            };
            // Working row with three providers and a very long title.
            let working = store.seed_conversation_for_test(
                HarnessKind::Claude,
                "A very long conversation title that must truncate cleanly inside a narrow sidebar without clipping the avatars",
                vec![NewMessage::user("Run the build", Some("claude".to_owned()), now)],
            );
            let db = store.database().direct().clone();
            let _ = db.ensure_participation(
                &working,
                "codex",
                "native-codex",
                None,
                None,
                now,
            );
            let _ = db.ensure_participation(
                &working,
                "opencode",
                "native-opencode",
                None,
                None,
                now,
            );
            let _ = db.set_conversation_model(&working, Some(&model), now);
            store.reload_for_test();
            store.apply_event_for_test(&working, AgentEvent::TurnStarted, cx);
            // Recent row.
            let recent = store.seed_conversation_for_test(HarnessKind::OpenCode, "Recent work", vec![]);
            let _ = recent;
            // Settled row (old canonical activity).
            let _ = store.seed_conversation_for_test(
                HarnessKind::Codex,
                "Settled work",
                vec![NewMessage::user("Old task", Some("codex".to_owned()), 100)],
            );
            // Snoozed, archived and trashed rows.
            let snoozed = store.seed_conversation_for_test(HarnessKind::Claude, "Snoozed work", vec![]);
            store.snooze_conversation(&snoozed, Some(now + 3600), cx);
            let archived = store.seed_conversation_for_test(HarnessKind::Codex, "Archived work", vec![]);
            store.archive_conversation(&archived, true, cx);
            let trashed = store.seed_conversation_for_test(HarnessKind::OpenCode, "Trashed work", vec![]);
            store.soft_delete_conversation(&trashed, cx);
            // One discovered external provider session.
            let checkout = store.main_checkout_for_test();
            store
                .database().direct().clone()
                .replace_discovered_sessions(
                    checkout,
                    "claude",
                    &[DiscoveredSessionInput {
                        provider_id: "claude".to_owned(),
                        native_session_id: "claude-outside".to_owned(),
                        title: "A long external provider session title that also has to truncate".to_owned(),
                        agent: Some("plan".to_owned()),
                        model: Some(sessions::ModelSpec {
                            provider_id: "anthropic".to_owned(),
                            model_id: "sonnet".to_owned(),
                            name: "Claude Sonnet".to_owned(),
                        }),
                        cost_usd: None,
                        tokens_input: 0,
                        tokens_output: 0,
                        tokens_cache_read: 0,
                        tokens_cache_write: 0,
                        tokens_reasoning: 0,
                        updated_unix: Some(now as f64),
                    }],
                    now,
                )
                .expect("external session");
            store.reload_for_test();
            store.set_session_filter(SessionFilter::AllProviderSessions, cx);
        });
    let built = Rc::new(RefCell::new(None));
    let built_in_window = built.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| SessionList::new(store.clone(), window, cx));
        *built_in_window.borrow_mut() = Some(view.clone());
        gpui_kit::component::Root::new(view, window, cx)
    });
    let handle = built.borrow_mut().take().expect("window built");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.update(|_, cx| {
        let list = handle.read(cx);
        assert_eq!(
            list.store.read(cx).filter(),
            SessionFilter::AllProviderSessions
        );
        assert_eq!(list.query, "");
    });
    // One click on the simple filter button flips the whole list between
    // All Provider Sessions and openAE Sessions.
    cx.update(|window, cx| {
        window.click("session-filter-toggle", cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let list = handle.read(cx);
        assert_eq!(list.store.read(cx).filter(), SessionFilter::OpenAeSessions);
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}
