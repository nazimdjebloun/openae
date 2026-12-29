use settings::PRESETS;

use super::*;

/// What a window's glass comes to over the least favorable desktop: white
/// behind a dark window, black behind a light one. Measured on Windows 11,
/// with the glass told which of the two it is.
fn worst_glass(appearance: Appearance) -> Rgba {
    match appearance {
        Appearance::Dark => hex(0x787878ff),
        Appearance::Light => hex(0x878788ff),
    }
}

fn wearing(preset: &Preset, appearance: Appearance, backdrop: BackdropPref) -> Palette {
    let mut palette = Palette::resolve(appearance, 0, 60, backdrop);
    apply_custom_colors(&mut palette, &preset.colors(appearance));
    palette
}

/// Every built-in theme, in both halves, on a solid window and on glass at
/// 60%, with the solid colors its window, card and controls come out as.
fn every_look() -> Vec<(String, Palette, [Rgba; 3])> {
    let mut looks = Vec::new();
    for preset in PRESETS {
        for appearance in [Appearance::Dark, Appearance::Light] {
            for backdrop in [BackdropPref::Solid, BackdropPref::Acrylic] {
                let palette = wearing(preset, appearance, backdrop);
                let window = over(palette.window, worst_glass(appearance));
                let card = over(palette.card, window);
                let raised = over(palette.raised, card);
                looks.push((
                    format!("{} {appearance:?} {backdrop:?}", preset.name),
                    palette,
                    [window, card, raised],
                ));
            }
        }
    }
    looks
}

/// Collects every miss, so one run shows them all.
#[derive(Default)]
struct Misses(Vec<String>);

impl Misses {
    fn check(&mut self, look: &str, what: &str, color: Rgba, ground: Rgba, least: f32) {
        let color = over(color, ground);
        let got = contrast(color, ground);
        if got < least {
            self.0.push(format!("{look}: {what} {got:.2} < {least}"));
        }
    }
}

impl Drop for Misses {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
        }
    }
}

#[test]
fn text_is_readable_in_every_theme() {
    let mut misses = Misses::default();
    for (look, palette, [window, card, raised]) in every_look() {
        let mut check = |what: &str, color, ground, least| {
            misses.check(&look, what, color, ground, least);
        };
        check("text", palette.text, card, 8.);
        check("secondary text", palette.text_secondary, card, 5.5);
        check("muted text", palette.text_tertiary, card, 4.2);
        check(
            "muted text on a control",
            palette.text_tertiary,
            raised,
            3.6,
        );
        check("text on the window", palette.text, window, 4.5);
        check(
            "secondary text on the window",
            palette.text_secondary,
            window,
            4.,
        );
        check("line numbers", palette.line_number, card, 3.5);
        for (what, color) in [
            ("accent", palette.accent),
            ("success", palette.success),
            ("warning", palette.warning),
            ("danger", palette.danger),
            ("info", palette.info),
            ("permission", palette.permission),
            ("draft", palette.draft),
            ("git modified", palette.git_modified),
            ("git added", palette.git_added),
            ("git deleted", palette.git_deleted),
            ("git renamed", palette.git_renamed),
            ("git untracked", palette.git_untracked),
            ("git conflicted", palette.git_conflicted),
        ] {
            check(what, color, card, 4.3);
        }
        check("done", palette.done, card, 3.5);
    }
}

#[test]
fn code_is_readable_in_every_theme() {
    let mut misses = Misses::default();
    for (look, palette, [_, card, _]) in every_look() {
        let block = over(palette.block_surface, card);
        for role in SyntaxRole::ALL {
            let color = palette.syntax.get(role);
            misses.check(&look, &format!("{role:?} on the card"), color, card, 4.5);
            misses.check(&look, &format!("{role:?} in a block"), color, block, 4.2);
            for status in [palette.success, palette.danger] {
                let line = over(with_alpha(status, LINE_WASH * palette.diff_wash), card);
                let word = over(with_alpha(status, WORD_WASH * palette.diff_wash), line);
                misses.check(
                    &look,
                    &format!("{role:?} on a changed line"),
                    color,
                    line,
                    4.4,
                );
                misses.check(
                    &look,
                    &format!("{role:?} on a changed word"),
                    color,
                    word,
                    3.2,
                );
            }
        }
    }
}

#[test]
fn surfaces_stand_apart_in_every_theme() {
    let mut misses = Misses::default();
    for (look, palette, [window, card, _]) in every_look() {
        misses.check(&look, "hairlines", palette.border_subtle, card, 1.2);
        misses.check(&look, "borders", palette.border, card, 1.3);
        if palette.window.a == 1. {
            misses.check(&look, "card and window", window, card, 1.08);
        }
    }
}

#[test]
fn light_is_light_and_dark_is_dark_in_every_theme() {
    for (look, palette, [window, card, raised]) in every_look() {
        let dark = palette.appearance == Appearance::Dark;
        for surface in [window, card, raised, palette.overlay] {
            assert_eq!(luminance(surface) < 0.5, dark, "{look}: {surface:?}");
        }
        // The card is the end of the scale: darkest or whitest.
        let (window, card) = (luminance(window), luminance(card));
        assert_eq!(card < window, dark, "{look}: card {card}, window {window}");
    }
    for preset in PRESETS {
        for appearance in [Appearance::Dark, Appearance::Light] {
            assert_eq!(preset.colors(appearance).appearance(), Some(appearance));
        }
    }
}

#[test]
fn added_is_green_and_removed_is_red_in_every_theme() {
    for (look, palette, _) in every_look() {
        let (added, removed) = (palette.success, palette.danger);
        assert!(added.g > added.r && added.g > added.b, "{look}: {added:?}");
        assert!(
            removed.r > removed.g && removed.r > removed.b,
            "{look}: {removed:?}"
        );
    }
}

#[test]
fn what_a_theme_leaves_out_stays_readable_on_a_diff() {
    // A saved theme from before the built-in ones named their code colors.
    let nord = CustomThemeColors {
        window: Some("#2e3440".into()),
        sunken: Some("#242933".into()),
        text: Some("#e6ebf2".into()),
        text_tertiary: Some("#93a2b8".into()),
        success: Some("#a3be8c".into()),
        danger: Some("#bf616a".into()),
        info: Some("#81a1c1".into()),
        ..Default::default()
    };
    let mut palette = Palette::resolve(Appearance::Dark, 0, 100, BackdropPref::Solid);
    apply_custom_colors(&mut palette, &nord);
    let mut misses = Misses::default();
    for role in SyntaxRole::ALL {
        for (ground, least) in palette.code_grounds() {
            let color = palette.syntax.get(role);
            misses.check("old Nord", &format!("{role:?}"), color, ground, least);
        }
    }
}

#[test]
fn chat_wrap_defaults_follow_settings() {
    let mut runtime = Runtime::default();
    assert!(runtime.wrap_code_blocks);
    assert!(runtime.wrap_tables);

    let settings = Settings {
        wrap_code_blocks: false,
        wrap_tables: true,
        ..Settings::default()
    };
    runtime.apply(&settings, false);
    assert!(!runtime.wrap_code_blocks);
    assert!(runtime.wrap_tables);

    let settings = Settings {
        wrap_code_blocks: true,
        wrap_tables: false,
        ..Settings::default()
    };
    runtime.apply(&settings, false);
    assert!(runtime.wrap_code_blocks);
    assert!(!runtime.wrap_tables);
}

#[test]
fn a_theme_s_colors_decide_how_it_is_drawn() {
    let mut settings = Settings::default();
    settings.create_theme(
        "Dark, saved as light",
        settings::ThemePref::Light,
        CustomThemeColors {
            window: Some("#232b39".into()),
            ..Default::default()
        },
    );
    let mut runtime = Runtime::default();
    runtime.apply(&settings, false);
    assert_eq!(runtime.mode, Appearance::Light);
    assert_eq!(runtime.palette.appearance, Appearance::Dark);
}

#[test]
fn switching_appearance_switches_the_half() {
    let mut settings = Settings::default();
    settings.apply_preset(Preset::by_id("storm").expect("Storm"));
    let mut runtime = Runtime::default();
    for (theme, system_light, expected) in [
        (settings::ThemePref::Dark, true, Appearance::Dark),
        (settings::ThemePref::Light, false, Appearance::Light),
        (settings::ThemePref::System, true, Appearance::Light),
        (settings::ThemePref::System, false, Appearance::Dark),
    ] {
        settings.theme = theme;
        runtime.apply(&settings, system_light);
        assert_eq!(runtime.palette.appearance, expected);
        assert_eq!(
            luminance(runtime.palette.window) < 0.5,
            expected == Appearance::Dark
        );
    }
}

#[test]
fn glass_follows_the_opacity_and_what_holds_text_covers_more() {
    let least = if cfg!(target_os = "windows") {
        0.45
    } else {
        0.7
    };
    for (appearance, window) in [(Appearance::Dark, 0.45), (Appearance::Light, least)] {
        let glass = Palette::resolve(appearance, 0, 45, BackdropPref::Acrylic);
        assert!((glass.window.a - window).abs() < 1e-6);
        assert!(glass.card.a >= 0.72 && glass.card.a < 1.);
        assert!(glass.raised.a > glass.card.a);
        assert!(glass.block_surface.a < 1.);

        // Thinner glass than the card's own least takes the card with it.
        let thick = Palette::resolve(appearance, 0, 95, BackdropPref::Acrylic);
        assert!((thick.card.a - 0.95).abs() < 1e-6);

        let solid = Palette::resolve(appearance, 0, 45, BackdropPref::Solid);
        for surface in [solid.window, solid.card, solid.raised, solid.block_surface] {
            assert_eq!(surface.a, 1.);
        }
    }
}
