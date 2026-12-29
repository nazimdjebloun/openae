use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use super::*;
use crate::provider_store::ProviderStore;

fn open_settings(cx: &mut TestAppContext) -> (Entity<SettingsWindow>, &mut VisualTestContext) {
    open_settings_seeded(cx, |_| {})
}

fn open_settings_seeded(
    cx: &mut TestAppContext,
    seed: impl FnOnce(&mut ProviderStore),
) -> (Entity<SettingsWindow>, &mut VisualTestContext) {
    let (settings, account, providers) = cx.update(|cx| {
        gpui_kit::init(cx);
        let settings = cx.new(|_| SettingsStore::in_memory());
        let account = GitHubAccount::global(cx);
        let providers = ProviderStore::global(cx);
        providers.update(cx, |store, _| seed(store));
        (settings, account, providers)
    });
    let built = Rc::new(RefCell::new(None));
    let built_in_window = built.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| {
            SettingsWindow::new(window, settings, account, providers, Category::General, cx)
        });
        *built_in_window.borrow_mut() = Some(view.clone());
        gpui_kit::component::Root::new(view, window, cx)
    });
    let view = built.borrow_mut().take().expect("built");
    (view, cx)
}

const RESET_IDS: &[&str] = &[
    "reset-theme",
    "reset-accent",
    "reset-custom-colors",
    "reset-opacity",
    "reset-backdrop",
    "reset-sidebar-side",
    "reset-density",
    "reset-card-gap",
    "reset-tab-close",
    "reset-status-bar",
    "reset-ui-font",
    "reset-ui-font-size",
    "reset-code-font",
    "reset-code-font-size",
    "reset-line-height",
    "reset-ligatures",
    "reset-reopen-last",
    "reset-restore-tabs",
    "reset-invert-usage",
    "reset-check-updates",
    "reset-usage-data",
];

fn shown_resets(cx: &mut VisualTestContext) -> Vec<&'static str> {
    cx.update(|window, cx| {
        window.render_frame(cx);
        RESET_IDS
            .iter()
            .copied()
            .filter(|id| window.try_find(*id).is_some())
            .collect()
    })
}

#[gpui_kit::test]
fn reset_icons_show_only_for_changed_settings(cx: &mut TestAppContext) {
    let (view, cx) = open_settings(cx);
    cx.run_until_parked();
    assert_eq!(shown_resets(cx), Vec::<&str>::new());

    view.update(cx, |view, cx| {
        view.settings.update(cx, |store, cx| {
            store.update_settings(cx, |s| {
                s.theme = settings::ThemePref::Light;
                s.status_bar = false;
            });
        });
    });
    cx.run_until_parked();
    assert_eq!(shown_resets(cx), vec!["reset-theme", "reset-status-bar"]);

    cx.update(|window, cx| window.click("reset-theme", cx));
    cx.run_until_parked();
    assert_eq!(shown_resets(cx), vec!["reset-status-bar"]);

    cx.update(|window, cx| window.click("reset-general", cx));
    cx.run_until_parked();
    assert_eq!(shown_resets(cx), Vec::<&str>::new());
}

fn model(provider_id: &str, model_id: &str, name: &str) -> agent::events::ModelRef {
    agent::events::ModelRef {
        provider_id: provider_id.into(),
        model_id: model_id.into(),
        name: name.into(),
    }
}

#[gpui_kit::test]
fn privacy_setting_blurs_provider_emails_until_one_is_clicked(cx: &mut TestAppContext) {
    let (view, cx) = open_settings_seeded(cx, |store| {
        store.seed_for_test(
            crate::chat::store::HarnessKind::Claude,
            agent::ProviderAccount {
                email: Some("claude@example.com".into()),
                plan: Some("Claude Pro".into()),
                plan_ended: false,
                logged_in: true,
            },
            vec![model("anthropic", "claude-opus", "Claude Opus")],
        );
        store.seed_for_test(
            crate::chat::store::HarnessKind::OpenCode,
            agent::ProviderAccount {
                email: Some("opencode@example.com".into()),
                plan: None,
                plan_ended: false,
                logged_in: true,
            },
            vec![model("opencode-go", "gpt-6-luna", "GPT-6 Luna")],
        );
        store.seed_for_test(
            crate::chat::store::HarnessKind::Codex,
            agent::ProviderAccount {
                email: Some("codex@example.com".into()),
                plan: Some("ChatGPT Plus".into()),
                plan_ended: false,
                logged_in: true,
            },
            vec![model("openai", "gpt-5-codex", "GPT-5 Codex")],
        );
        store.seed_for_test(
            crate::chat::store::HarnessKind::Grok,
            agent::ProviderAccount {
                email: Some("grok@example.com".into()),
                plan: Some("Grok Free".into()),
                plan_ended: false,
                logged_in: true,
            },
            vec![model("xai", "grok-4.7", "Grok 4.7")],
        );
        store.seed_for_test(
            crate::chat::store::HarnessKind::Antigravity,
            agent::ProviderAccount {
                email: Some("antigravity@example.com".into()),
                plan: None,
                plan_ended: false,
                logged_in: true,
            },
            vec![model("google", "gemini-helium", "Gemini Helium")],
        );
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.category = Category::Providers;
        view.provider_store
            .update(cx, |store, cx| store.ensure_loaded(cx));
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(2000.)));
    cx.run_until_parked();

    // Hidden by default: the blurred stand-in is there, the address is not.
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("provider-email-mask-claude").is_some());
        assert!(window.try_find("provider-email-claude").is_none());
    });

    // Clicking the blur shows the address for that provider.
    cx.update(|window, cx| window.click("provider-email-mask-claude", cx));
    cx.run_until_parked();
    view.read_with(cx, |view, _| assert!(view.revealed_emails[0]));
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("provider-email-claude").is_some());
        assert!(window.try_find("provider-email-mask-claude").is_none());
    });

    // Clicking it again hides it.
    cx.update(|window, cx| window.click("provider-email-claude", cx));
    cx.run_until_parked();
    view.read_with(cx, |view, _| assert!(!view.revealed_emails[0]));

    // Turning the privacy setting off shows the address without a click.
    view.update(cx, |view, cx| {
        view.settings.update(cx, |store, cx| {
            store.update_settings(cx, |settings| settings.hide_emails = false);
        });
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("provider-email-claude").is_some());
        assert!(window.try_find("provider-email-mask-claude").is_none());
    });
}

#[gpui_kit::test]
fn provider_page_lists_every_provider_and_edits_its_settings(cx: &mut TestAppContext) {
    let (view, cx) = open_settings_seeded(cx, |store| {
        store.seed_for_test(
            crate::chat::store::HarnessKind::Claude,
            agent::ProviderAccount {
                email: Some("claude@example.com".into()),
                plan: Some("Claude Pro".into()),
                plan_ended: false,
                logged_in: true,
            },
            vec![
                model("anthropic", "claude-opus", "Claude Opus"),
                model("anthropic", "claude-sonnet", "Claude Sonnet"),
            ],
        );
        store.seed_for_test(
            crate::chat::store::HarnessKind::OpenCode,
            agent::ProviderAccount {
                email: Some("opencode@example.com".into()),
                plan: None,
                plan_ended: false,
                logged_in: true,
            },
            vec![model("opencode-go", "gpt-6-luna", "GPT-6 Luna")],
        );
        store.seed_for_test(
            crate::chat::store::HarnessKind::Codex,
            agent::ProviderAccount {
                email: Some("codex@example.com".into()),
                plan: Some("ChatGPT Plus".into()),
                plan_ended: false,
                logged_in: true,
            },
            vec![model("openai", "gpt-5-codex", "GPT-5 Codex")],
        );
        store.seed_for_test(
            crate::chat::store::HarnessKind::Grok,
            agent::ProviderAccount {
                email: Some("grok@example.com".into()),
                plan: Some("Grok Free".into()),
                plan_ended: false,
                logged_in: true,
            },
            vec![model("xai", "grok-4.7", "Grok 4.7")],
        );
        store.seed_for_test(
            crate::chat::store::HarnessKind::Antigravity,
            agent::ProviderAccount {
                email: Some("antigravity@example.com".into()),
                plan: None,
                plan_ended: false,
                logged_in: true,
            },
            vec![model("google", "gemini-helium", "Gemini Helium")],
        );
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.category = Category::Providers;
        view.provider_store
            .update(cx, |store, cx| store.ensure_loaded(cx));
        cx.notify();
    });
    cx.run_until_parked();

    // Tall enough to have every card on show: only those can be clicked.
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1000.), gpui_kit::px(2000.)));
    cx.run_until_parked();

    // Every card exposes both switches and the View all button.
    cx.update(|window, cx| {
        window.render_frame(cx);
        for id in [
            "provider-enabled-claude",
            "provider-enabled-opencode",
            "provider-enabled-codex",
            "provider-usage-claude",
            "provider-usage-opencode",
            "provider-usage-codex",
            "provider-models-toggle-claude",
            "provider-models-toggle-opencode",
            "provider-models-toggle-codex",
        ] {
            assert!(window.try_find(id).is_some(), "missing {id}");
        }
    });

    // The enable switch persists and does not affect the other providers.
    cx.update(|window, cx| window.click("provider-enabled-codex", cx));
    cx.run_until_parked();
    let providers = view.read_with(cx, |view, cx| {
        view.settings.read(cx).settings().providers.clone()
    });
    assert!(!providers.enabled("codex"));
    assert!(providers.enabled("claude"));
    assert!(providers.enabled("opencode"));

    // Usage access is off until explicitly allowed.
    assert!(!providers.usage_allowed("claude"));
    cx.update(|window, cx| window.click("provider-usage-claude", cx));
    cx.run_until_parked();
    let providers = view.read_with(cx, |view, cx| {
        view.settings.read(cx).settings().providers.clone()
    });
    assert!(providers.usage_allowed("claude"));
    assert!(!providers.usage_allowed("opencode"));

    // Opening View all reveals the model list with pin, default and
    // disable actions for every model.
    cx.update(|window, cx| window.click("provider-models-toggle-claude", cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        for id in [
            "provider-model-pin-claude-anthropic-claude-opus",
            "provider-model-default-claude-anthropic-claude-opus",
            "provider-model-disable-claude-anthropic-claude-opus",
            "provider-model-pin-claude-anthropic-claude-sonnet",
            "provider-model-disable-claude-anthropic-claude-sonnet",
        ] {
            assert!(window.try_find(id).is_some(), "missing {id}");
        }
    });

    cx.update(|window, cx| {
        window.click("provider-model-pin-claude-anthropic-claude-opus", cx);
        window.click("provider-model-default-claude-anthropic-claude-opus", cx);
        window.click("provider-model-disable-claude-anthropic-claude-sonnet", cx);
    });
    cx.run_until_parked();
    let claude = view.read_with(cx, |view, cx| {
        view.settings.read(cx).settings().providers.get("claude")
    });
    let opus = settings::ProviderModelPreference {
        provider_id: "anthropic".into(),
        model_id: "claude-opus".into(),
    };
    let sonnet = settings::ProviderModelPreference {
        provider_id: "anthropic".into(),
        model_id: "claude-sonnet".into(),
    };
    assert_eq!(claude.model, Some(opus.clone()));
    assert!(claude.pinned_models.contains(&opus));
    assert!(claude.disabled_models.contains(&sonnet));

    // Searching narrows the list to matching models.
    cx.update(|window, cx| {
        let search = view.read(cx).provider_searches[0].clone();
        search.update(cx, |search, cx| search.set_value("son", window, cx));
    });
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("provider-model-pin-claude-anthropic-claude-sonnet")
                .is_some()
        );
        assert!(
            window
                .try_find("provider-model-pin-claude-anthropic-claude-opus")
                .is_none()
        );
    });

    // Reset all clears every provider option and closes the list; Undo
    // brings the previous choices back.
    cx.update(|window, cx| window.click("providers-reset-all", cx));
    cx.run_until_parked();
    let providers = view.read_with(cx, |view, cx| {
        view.settings.read(cx).settings().providers.clone()
    });
    assert_eq!(providers, settings::ProviderPreferences::default());
    assert!(!view.read_with(cx, |view, _| view.provider_models_open[0]));
    // Let the toast's slide-down finish so its Undo action can be clicked.
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("providers-reset-undo").is_some());
        window.click("providers-reset-undo", cx);
    });
    cx.run_until_parked();
    let restored = view.read_with(cx, |view, cx| {
        view.settings.read(cx).settings().providers.clone()
    });
    assert_eq!(restored.get("claude").model, Some(opus));
    assert!(!restored.enabled("codex"));
    assert!(restored.usage_allowed("claude"));
}

#[test]
fn search_finds_settings_on_other_pages() {
    assert!(Category::General.matches("opacity"));
    assert!(Category::General.matches("window opacity"));
    assert!(Category::SourceControl.matches("inline blame"));
    assert!(Category::Files.matches("ignored files"));
    assert!(Category::Providers.matches("usage limits"));
    assert!(!Category::About.matches("opacity"));
}

#[gpui_kit::test]
fn searching_from_another_page_opens_the_matching_one(cx: &mut TestAppContext) {
    let (view, cx) = open_settings(cx);
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.category = Category::About;
        cx.notify();
    });
    cx.run_until_parked();
    let before = view.read_with(cx, |view, _| view.page_generation);
    let search = view.read_with(cx, |view, _| view.search.clone());
    cx.update(|window, cx| {
        let focus = search.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        window.input("opacity", cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.category, Category::General);
        // A new generation is a new scroll area, which starts at its top.
        assert!(view.page_generation > before);
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
    });
}

#[gpui_kit::test]
fn switching_pages_starts_at_the_top(cx: &mut TestAppContext) {
    let (view, cx) = open_settings(cx);
    cx.run_until_parked();
    let before = view.read_with(cx, |view, _| view.page_generation);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.choose_category(Category::Files, window, cx);
        });
    });
    view.read_with(cx, |view, _| {
        assert_eq!(view.category, Category::Files);
        assert!(view.page_generation > before);
    });
    cx.update(|window, cx| {
        window.render_frame(cx);
    });
}

#[gpui_kit::test]
fn keybindings_search_matches_by_keys_and_themes_apply_a_preset(cx: &mut TestAppContext) {
    let (view, cx) = open_settings(cx);
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.category = Category::Keybindings;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        // Command palette (index 0) and Toggle sidebar (index 1).
        assert!(window.try_find("keybinding-0").is_some());
        assert!(window.try_find("keybinding-1").is_some());
    });

    // Searching by shortcut narrows the list to that binding alone.
    let palette_keys = crate::commands::COMMANDS[0]
        .keys()
        .next()
        .expect("the palette has a shortcut")
        .replace('-', "+");
    cx.update(|window, cx| {
        let search = view.read(cx).search.clone();
        search.update(cx, |search, cx| search.set_value(&palette_keys, window, cx));
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("keybinding-0").is_some(),
            "palette shortcut row"
        );
        assert!(
            window.try_find("keybinding-1").is_none(),
            "toggle sidebar row filtered out"
        );
    });

    // Clear the search and open Themes: applying a preset row wears it.
    cx.update(|window, cx| {
        let search = view.read(cx).search.clone();
        search.update(cx, |search, cx| search.set_value("", window, cx));
    });
    view.update(cx, |view, cx| {
        view.category = Category::Themes;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("theme-new").is_some());
        assert!(
            window.try_find("theme-preset-2").is_some(),
            "Midnight preset"
        );
        window.click("theme-preset-2", cx);
    });
    cx.run_until_parked();
    let applied = view.read_with(cx, |view, cx| view.current(cx));
    assert_eq!(applied.preset().name, "Midnight");
    assert!(applied.custom_colors.is_empty());
    assert_eq!(applied.theme, settings::ThemePref::Dark);
    assert!(applied.active_theme.is_none());
}
