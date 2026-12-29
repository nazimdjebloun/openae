use assert_fs::TempDir;
use assert_fs::prelude::*;
use serde_json::json;

use super::*;

#[test]
fn defaults_round_trip_and_normalize() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.child(SETTINGS_FILE);
    let settings = Settings::default();
    save(path.path(), &settings).expect("save");
    let (loaded, problem) = load(path.path());
    assert_eq!(problem, None);
    assert_eq!(loaded, settings);
}

#[test]
fn rail_side_defaults_to_match_and_resolves_to_the_sidebar() {
    let settings = Settings::default();
    assert_eq!(settings.rail_side, RailSide::Match);
    assert_eq!(
        settings.rail_side.resolve(SidebarSide::Left),
        SidebarSide::Left
    );
    assert_eq!(
        settings.rail_side.resolve(SidebarSide::Right),
        SidebarSide::Right
    );
    assert_eq!(
        RailSide::Left.resolve(SidebarSide::Right),
        SidebarSide::Left
    );
    assert_eq!(
        RailSide::Right.resolve(SidebarSide::Left),
        SidebarSide::Right
    );
}

#[test]
fn missing_fields_take_defaults_and_ranges_clamp() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.child(SETTINGS_FILE);
    let raw = json!({
        "theme": "light",
        "opacity": 5,
        "accent": 42,
        "ui_font_size": 99,
        "code_font_size": 1,
        "code_font": ""
    });
    path.write_str(&raw.to_string()).expect("write");
    let (settings, problem) = load(path.path());
    assert_eq!(problem, None);
    assert_eq!(settings.theme, ThemePref::Light);
    assert_eq!(settings.opacity, *OPACITY_RANGE.start());
    assert_eq!(settings.accent, 42 % ACCENT_COUNT);
    assert_eq!(settings.ui_font_size, *FONT_SIZE_RANGE.end());
    assert_eq!(settings.code_font_size, *FONT_SIZE_RANGE.start());
    assert_eq!(settings.code_font, DEFAULT_CODE_FONT);
    // Fields not in the file keep their defaults.
    assert!(settings.status_bar);
    assert_eq!(settings.density, Density::Default);
    assert_eq!(settings.card_gap, SidebarGap::Medium);
}

#[test]
fn an_older_file_keeps_its_gap_and_drops_its_corner_radius() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.child(SETTINGS_FILE);
    // What an earlier openAE wrote: the gap as pixels, and a corner radius
    // setting that no longer exists.
    let raw = json!({ "card_gap": 20, "corner_radius": 4 });
    path.write_str(&raw.to_string()).expect("write");
    let (settings, problem) = load(path.path());
    assert_eq!(problem, None);
    assert_eq!(settings.card_gap, SidebarGap::Large);

    for (pixels, gap) in [
        (0, SidebarGap::None),
        (3, SidebarGap::Small),
        (8, SidebarGap::Medium),
        (24, SidebarGap::Large),
    ] {
        assert_eq!(SidebarGap::from_pixels(pixels), gap);
    }
}

#[test]
fn provider_preferences_default_missing_and_round_trip() {
    let mut settings = Settings::default();
    assert!(settings.providers.enabled("claude"));
    assert!(!settings.providers.usage_allowed("claude"));
    assert_eq!(settings.providers.get("codex").model, None);

    settings.update_provider("codex", |preference| {
        preference.enabled = false;
        preference.allow_usage = true;
        preference.permission = Some("auto".into());
        preference.model = Some(ProviderModelPreference {
            provider_id: "openai".into(),
            model_id: "gpt-5".into(),
        });
        preference.pinned_models.insert(ProviderModelPreference {
            provider_id: "openai".into(),
            model_id: "gpt-5".into(),
        });
        preference.disabled_models.insert(ProviderModelPreference {
            provider_id: "openai".into(),
            model_id: "gpt-4".into(),
        });
    });
    assert!(!settings.providers.enabled("codex"));
    // Usage is only allowed while the provider itself is enabled.
    assert!(!settings.providers.usage_allowed("codex"));

    // A model that is both the default and disabled loses the default on
    // normalization instead of surviving as an unusable choice.
    let claude = ProviderModelPreference {
        provider_id: "anthropic".into(),
        model_id: "claude-opus".into(),
    };
    settings.update_provider("claude", |preference| {
        preference.model = Some(claude.clone());
        preference.disabled_models.insert(claude);
    });
    settings.normalize();
    assert_eq!(settings.providers.get("claude").model, None);

    let dir = TempDir::new().expect("temp dir");
    let path = dir.child(SETTINGS_FILE);
    save(path.path(), &settings).expect("save");
    let (loaded, problem) = load(path.path());
    assert_eq!(problem, None);
    assert_eq!(loaded.providers, settings.providers);
    assert_eq!(
        loaded.providers.get("codex").permission.as_deref(),
        Some("auto")
    );
    assert!(
        loaded
            .providers
            .get("codex")
            .pinned_models
            .contains(&ProviderModelPreference {
                provider_id: "openai".into(),
                model_id: "gpt-5".into(),
            })
    );

    // Restoring defaults drops the override again.
    loaded_provider_defaults(path.path());
}

fn loaded_provider_defaults(path: &Path) {
    let (mut loaded, _) = load(path);
    loaded.update_provider("codex", |preference| {
        *preference = ProviderPreference::default();
    });
    assert!(!loaded.providers.0.contains_key("codex"));
}

#[test]
fn corrupt_file_is_set_aside() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.child(SETTINGS_FILE);
    path.write_str("{ not json").expect("write");
    let (settings, problem) = load(path.path());
    assert_eq!(settings, Settings::default());
    assert!(matches!(problem, Some(LoadProblem::Corrupt(_))));
    assert!(!path.path().exists());
    assert!(dir.child("settings.json.bak").path().exists());
}

#[test]
fn newer_version_is_left_untouched() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.child(SETTINGS_FILE);
    let raw = json!({ "version": 99, "theme": "light" }).to_string();
    path.write_str(&raw).expect("write");
    let (settings, problem) = load(path.path());
    assert_eq!(settings, Settings::default());
    assert_eq!(problem, Some(LoadProblem::UnknownVersion(99)));
    assert_eq!(
        std::fs::read_to_string(path.path()).expect("still there"),
        raw
    );
}

#[test]
fn behaviour_settings_default_and_clamp() {
    let settings = Settings::default();
    assert_eq!(settings.auto_fetch, AutoFetchPref::Every3Min);
    assert_eq!(settings.auto_fetch.minutes(), Some(3));
    assert_eq!(AutoFetchPref::Off.minutes(), None);
    assert!(settings.confirm_discard);
    assert!(settings.inline_blame_default);
    assert_eq!(settings.sidebar_width, DEFAULT_SIDEBAR_WIDTH);
    assert!(!settings.sidebar_resizable);
    assert!(!settings.show_build_folders);
    assert!(settings.wrap_code_blocks);
    assert!(settings.wrap_tables);
    assert_eq!(settings.explorer_sort, ExplorerSort::Name);
    assert_eq!(settings.open_click, OpenClick::Single);

    // An older file without the fields takes the same defaults, and an
    // out-of-range width clamps instead of surviving.
    let dir = TempDir::new().expect("temp dir");
    let path = dir.child(SETTINGS_FILE);
    path.write_str(&json!({ "sidebar_width": 9999 }).to_string())
        .expect("write");
    let (settings, _) = load(path.path());
    assert_eq!(settings.sidebar_width, *SIDEBAR_WIDTH_RANGE.end());
    assert_eq!(settings.auto_fetch, AutoFetchPref::Every3Min);
    assert!(settings.confirm_discard);
    assert!(settings.wrap_code_blocks);
    assert!(settings.wrap_tables);
}

#[test]
fn user_themes_create_activate_edit_and_survive() {
    let mut settings = Settings::default();
    let colors = CustomThemeColors {
        accent: Some("#38bdf8".into()),
        window: Some("#0b1120".into()),
        ..Default::default()
    };
    let id = settings.create_theme("  Midnight mine  ", ThemePref::Dark, colors);
    assert_eq!(settings.themes.len(), 1);
    assert_eq!(settings.themes[0].name, "Midnight mine");
    assert_eq!(settings.active_theme.as_deref(), Some(id.as_str()));
    let shown = |settings: &Settings| settings.colors(Appearance::Dark);
    assert_eq!(shown(&settings).accent.as_deref(), Some("#38bdf8"));

    // Editing a role while the theme is active edits the theme.
    settings.edit_color(ColorRole::Panel, Some("#111827"), Appearance::Dark);
    settings.normalize();
    assert_eq!(
        settings
            .theme_by_id(&id)
            .expect("theme")
            .colors
            .panel
            .as_deref(),
        Some("#111827")
    );
    assert_eq!(shown(&settings).panel.as_deref(), Some("#111827"));
    assert!(settings.custom_colors.is_empty());

    // A second theme with the same name gets a unique name, and
    // activating the first puts its colors back on show.
    let other = settings.create_theme(
        "Midnight mine",
        ThemePref::Light,
        CustomThemeColors::default(),
    );
    assert_eq!(
        settings.theme_by_id(&other).expect("other").name,
        "Midnight mine 2"
    );
    assert_eq!(settings.theme, ThemePref::Light);
    assert!(settings.activate_theme(&id));
    assert_eq!(settings.theme, ThemePref::Dark);
    assert_eq!(shown(&settings).window.as_deref(), Some("#0b1120"));

    // Duplicating copies and activates; renaming keeps names unique;
    // deleting the active theme detaches but keeps its colors shown.
    let copy = settings
        .duplicate_theme(&id, "Midnight mine")
        .expect("duplicate");
    assert_eq!(
        settings.theme_by_id(&copy).expect("copy").name,
        "Midnight mine 3"
    );
    assert!(settings.rename_theme(&copy, "Other"));
    assert_eq!(settings.theme_by_id(&copy).expect("copy").name, "Other");
    assert!(settings.delete_theme(&copy));
    assert_eq!(settings.active_theme, None);
    assert_eq!(settings.custom_colors.accent.as_deref(), Some("#38bdf8"));

    // The surviving theme round-trips through the file.
    let dir = TempDir::new().expect("temp dir");
    let path = dir.child(SETTINGS_FILE);
    save(path.path(), &settings).expect("save");
    let (loaded, problem) = load(path.path());
    assert_eq!(problem, None);
    assert_eq!(loaded.themes, settings.themes);
    assert_eq!(loaded.active_theme, settings.active_theme);
}

#[test]
fn normalize_drops_unusable_themes_and_stale_active_id() {
    let themes = vec![
        UserTheme {
            id: "a".into(),
            name: "One".into(),
            appearance: ThemePref::System,
            colors: CustomThemeColors::default(),
        },
        UserTheme {
            id: "a".into(),
            name: "Duplicate id".into(),
            appearance: ThemePref::Dark,
            colors: CustomThemeColors::default(),
        },
        UserTheme {
            id: " b ".into(),
            name: "  ".into(),
            appearance: ThemePref::Light,
            colors: CustomThemeColors::default(),
        },
    ];
    let mut settings = Settings {
        themes,
        active_theme: Some("gone".into()),
        ..Settings::default()
    };
    settings.normalize();
    assert_eq!(settings.themes.len(), 1);
    assert_eq!(settings.themes[0].name, "One");
    assert_eq!(settings.themes[0].appearance, ThemePref::Dark);
    assert_eq!(settings.active_theme, None);
}

/// What an openAE from before themes had two halves left in the settings.
fn from_older_file(raw: serde_json::Value) -> Settings {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.child(SETTINGS_FILE);
    path.write_str(&raw.to_string()).expect("write");
    let (settings, problem) = load(path.path());
    assert_eq!(problem, None);
    settings
}

#[test]
fn an_older_file_s_copied_preset_becomes_that_theme() {
    // Midnight as it was copied in, with the danger color changed since.
    let settings = from_older_file(json!({
        "theme": "light",
        "custom_colors": {
            "accent": "#38bdf8", "window": "#0b1120", "sunken": "#070c16",
            "panel": "#111827", "raised": "#1e293b", "overlay": "#162033",
            "border": "#334155cc", "border_subtle": "#94a3b81a",
            "text": "#e6edf5", "text_secondary": "#94a3b8",
            "text_tertiary": "#7d8da6", "success": "#5bb98a",
            "warning": "#e5b54a", "danger": "#ff0000", "info": "#38bdf8"
        }
    }));
    assert_eq!(settings.preset().name, "Midnight");
    assert_eq!(settings.custom_colors.count(), 1);
    assert_eq!(settings.custom_colors.danger.as_deref(), Some("#ff0000"));
    // Light is the theme's own light half, with none of the dark one's.
    assert!(settings.custom_colors_light.is_empty());
    let light = settings.colors(Appearance::Light);
    assert_eq!(light.appearance(), Some(Appearance::Light));
    let dark = settings.colors(Appearance::Dark);
    assert_eq!(dark.appearance(), Some(Appearance::Dark));

    // Reading it again changes nothing.
    let mut again = settings.clone();
    again.normalize();
    assert_eq!(again, settings);
}

#[test]
fn an_older_file_s_own_colors_go_to_the_half_they_suit() {
    let dark = json!({ "window": "#101010" });
    let settings = from_older_file(json!({ "theme": "light", "custom_colors": dark }));
    assert_eq!(settings.custom_colors.window.as_deref(), Some("#101010"));
    assert!(settings.custom_colors_light.is_empty());

    let accent = json!({ "accent": "#336699" });
    let settings = from_older_file(json!({ "theme": "light", "custom_colors": accent }));
    assert!(settings.custom_colors.is_empty());
    assert_eq!(
        settings.custom_colors_light.accent.as_deref(),
        Some("#336699")
    );

    // What an active theme had copied out of it isn't an edit.
    let settings = from_older_file(json!({
        "custom_colors": { "window": "#0b1120" },
        "themes": [{
            "id": "a", "name": "Mine", "appearance": "dark",
            "colors": { "window": "#0b1120" }
        }],
        "active_theme": "a"
    }));
    assert!(settings.custom_colors.is_empty());
    assert_eq!(
        settings.colors(Appearance::Dark).window.as_deref(),
        Some("#0b1120")
    );
}

#[test]
fn an_edit_belongs_to_the_half_it_was_made_in() {
    let mut settings = Settings::default();
    settings.apply_preset(Preset::by_id("nord").expect("Nord"));
    settings.edit_color(ColorRole::Window, Some("#123456"), Appearance::Dark);
    settings.normalize();
    assert_eq!(
        settings.colors(Appearance::Dark).window.as_deref(),
        Some("#123456")
    );
    assert_eq!(
        settings.colors(Appearance::Light),
        settings.preset().colors(Appearance::Light)
    );
    settings.clear_custom_colors(Appearance::Dark);
    assert!(settings.custom_colors.is_empty());

    // A name this openAE doesn't know shows the default theme.
    settings.preset = Some("from-a-newer-version".into());
    settings.normalize();
    assert!(settings.preset().is_default());
}

#[test]
fn every_built_in_theme_names_every_color() {
    let mut seen = BTreeSet::new();
    for preset in PRESETS {
        assert!(seen.insert(preset.id), "{} twice", preset.id);
        for appearance in [Appearance::Dark, Appearance::Light] {
            let colors = preset.colors(appearance);
            let mut valid = colors.clone();
            valid.normalize();
            assert_eq!(valid, colors, "{} {appearance:?}", preset.name);
            for role in ColorRole::ALL {
                let left_out = role == ColorRole::Accent && preset.is_default();
                assert_eq!(colors.get(role).is_none(), left_out, "{role:?}");
            }
            for role in SyntaxRole::ALL {
                assert!(colors.syntax.get(role).is_some(), "{role:?}");
            }
        }
    }
}
