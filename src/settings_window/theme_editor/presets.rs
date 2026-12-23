//! The theme editor's preset themes and quick swatches.

use settings::{CustomThemeColors, GitThemeColors, SyntaxThemeColors};

pub(super) struct ThemePreset {
    pub(super) name: &'static str,
    pub(super) subtitle: &'static str,
    pub(super) accent: &'static str,
    pub(super) window: &'static str,
    pub(super) panel: &'static str,
    pub(super) overlay: &'static str,
    pub(super) apply: fn(&mut CustomThemeColors),
}

pub(super) const PRESETS: &[ThemePreset] = &[
    ThemePreset {
        name: "Default",
        subtitle: "Built-in neutral",
        accent: "#d4d4d8",
        window: "#000000",
        panel: "#111111",
        overlay: "#1e1e1e",
        apply: |c| c.clear(),
    },
    // Our own colors, written for openAE and inspired by the stormy blues of
    // popular VS Code themes. Sets code, git and cursor colors as well.
    ThemePreset {
        name: "Storm",
        subtitle: "Slate blue & bright code",
        accent: "#9fb0c8",
        window: "#232b39",
        panel: "#1f2632",
        overlay: "#2d3749",
        apply: |c| {
            c.clear();
            c.accent = Some("#9fb0c8".into());
            c.window = Some("#232b39".into());
            c.sunken = Some("#1a202b".into());
            c.panel = Some("#1f2632".into());
            c.raised = Some("#283142".into());
            c.overlay = Some("#2d3749".into());
            // Faint light lines: darker than the window they read as black.
            c.border = Some("#9fb0c833".into());
            c.border_subtle = Some("#9fb0c81f".into());
            c.hover = Some("#43526c4d".into());
            c.selected = Some("#43526c73".into());
            c.text = Some("#dae0ea".into());
            c.text_secondary = Some("#b6c0d2".into());
            c.text_tertiary = Some("#8c98ae".into());
            c.success = Some("#45e88c".into());
            c.warning = Some("#e8cb66".into());
            c.danger = Some("#e5634a".into());
            c.info = Some("#6cc2fa".into());
            c.cursor = Some("#e8cb66".into());
            c.selection = Some("#93a6c84d".into());
            c.line_number = Some("#4a5570".into());
            c.git = GitThemeColors {
                modified: Some("#6cc2fa".into()),
                added: Some("#45e88c".into()),
                deleted: Some("#e5634a".into()),
                renamed: Some("#2fe3d4".into()),
                untracked: Some("#45e88c".into()),
                conflicted: Some("#9fb0c8".into()),
            };
            c.syntax = SyntaxThemeColors {
                keyword: Some("#e8cb66".into()),
                declaration: Some("#2fe3d4".into()),
                type_: Some("#b48dfa".into()),
                function: Some("#6cc2fa".into()),
                string: Some("#45e88c".into()),
                number: Some("#f99761".into()),
                constant: Some("#e5634a".into()),
                variable: Some("#f87a92".into()),
                parameter: Some("#ee8ee8".into()),
                attribute: Some("#e8cb66".into()),
                punctuation: Some("#dae0ea66".into()),
                // Light enough to read on a changed word in a diff.
                comment: Some("#8391ae".into()),
            };
            // Its slate is close to what the OS glass looks like, so the cards
            // are thinner for the backdrop to show.
            c.card_glass = Some(40);
            // Its green and red are vivid: full washes drown the code.
            c.diff_wash = Some(50);
        },
    },
    ThemePreset {
        name: "Midnight",
        subtitle: "Deep slate & sky",
        accent: "#38bdf8",
        window: "#0b1120",
        panel: "#111827",
        overlay: "#162033",
        apply: |c| {
            c.clear();
            c.accent = Some("#38bdf8".into());
            c.window = Some("#0b1120".into());
            c.sunken = Some("#070c16".into());
            c.panel = Some("#111827".into());
            c.raised = Some("#1e293b".into());
            c.overlay = Some("#162033".into());
            c.border = Some("#334155cc".into());
            c.border_subtle = Some("#94a3b81a".into());
            c.text = Some("#e6edf5".into());
            c.text_secondary = Some("#94a3b8".into());
            c.text_tertiary = Some("#7d8da6".into());
            c.success = Some("#5bb98a".into());
            c.warning = Some("#e5b54a".into());
            c.danger = Some("#e5736b".into());
            c.info = Some("#38bdf8".into());
        },
    },
    ThemePreset {
        name: "Catppuccin",
        subtitle: "Mocha & mauve",
        accent: "#cba6f7",
        window: "#1e1e2e",
        panel: "#181825",
        overlay: "#232336",
        apply: |c| {
            c.clear();
            c.accent = Some("#cba6f7".into());
            c.window = Some("#1e1e2e".into());
            c.sunken = Some("#11111b".into());
            c.panel = Some("#181825".into());
            c.raised = Some("#313244".into());
            c.overlay = Some("#232336".into());
            c.border = Some("#45475acc".into());
            c.border_subtle = Some("#cdd6f414".into());
            c.text = Some("#cdd6f4".into());
            c.text_secondary = Some("#a6adc8".into());
            c.text_tertiary = Some("#7f849c".into());
            c.success = Some("#a6e3a1".into());
            c.warning = Some("#f9e2af".into());
            c.danger = Some("#f38ba8".into());
            c.info = Some("#89b4fa".into());
        },
    },
    ThemePreset {
        name: "Tokyo Night",
        subtitle: "Indigo & blue",
        accent: "#7aa2f7",
        window: "#1a1b26",
        panel: "#16161e",
        overlay: "#1f2335",
        apply: |c| {
            c.clear();
            c.accent = Some("#7aa2f7".into());
            c.window = Some("#1a1b26".into());
            c.sunken = Some("#13141c".into());
            c.panel = Some("#16161e".into());
            c.raised = Some("#24283b".into());
            c.overlay = Some("#1f2335".into());
            c.border = Some("#3b4261cc".into());
            c.border_subtle = Some("#c0caf514".into());
            c.text = Some("#c0caf5".into());
            c.text_secondary = Some("#9aa5ce".into());
            c.text_tertiary = Some("#7983b5".into());
            c.success = Some("#9ece6a".into());
            c.warning = Some("#e0af68".into());
            c.danger = Some("#f7768e".into());
            c.info = Some("#7dcfff".into());
        },
    },
    ThemePreset {
        name: "Nord",
        subtitle: "Arctic frost",
        accent: "#88c0d0",
        window: "#2e3440",
        panel: "#272c36",
        overlay: "#323946",
        apply: |c| {
            c.clear();
            c.accent = Some("#88c0d0".into());
            c.window = Some("#2e3440".into());
            c.sunken = Some("#242933".into());
            c.panel = Some("#272c36".into());
            c.raised = Some("#3b4252".into());
            c.overlay = Some("#323946".into());
            c.border = Some("#4c566acc".into());
            c.border_subtle = Some("#d8dee91a".into());
            c.text = Some("#e6ebf2".into());
            c.text_secondary = Some("#b3bfd2".into());
            c.text_tertiary = Some("#93a2b8".into());
            c.success = Some("#a3be8c".into());
            c.warning = Some("#ebcb8b".into());
            c.danger = Some("#bf616a".into());
            c.info = Some("#81a1c1".into());
        },
    },
    ThemePreset {
        name: "Gruvbox",
        subtitle: "Warm espresso",
        accent: "#fabd2f",
        window: "#1d2021",
        panel: "#282828",
        overlay: "#32302f",
        apply: |c| {
            c.clear();
            c.accent = Some("#fabd2f".into());
            c.window = Some("#1d2021".into());
            c.sunken = Some("#161819".into());
            c.panel = Some("#282828".into());
            c.raised = Some("#3c3836".into());
            c.overlay = Some("#32302f".into());
            c.border = Some("#504945cc".into());
            c.border_subtle = Some("#ebdbb214".into());
            c.text = Some("#ebdbb2".into());
            c.text_secondary = Some("#bdae93".into());
            c.text_tertiary = Some("#a68f76".into());
            c.success = Some("#b8bb26".into());
            c.warning = Some("#dd7a3f".into());
            c.danger = Some("#e05a4e".into());
            c.info = Some("#83a598".into());
        },
    },
    ThemePreset {
        name: "Rosé Pine",
        subtitle: "Muted plum & rose",
        accent: "#ebbcba",
        window: "#191724",
        panel: "#1f1d2e",
        overlay: "#26233a",
        apply: |c| {
            c.clear();
            c.accent = Some("#ebbcba".into());
            c.window = Some("#191724".into());
            c.sunken = Some("#14121d".into());
            c.panel = Some("#1f1d2e".into());
            c.raised = Some("#2a273f".into());
            c.overlay = Some("#26233a".into());
            c.border = Some("#403d52cc".into());
            c.border_subtle = Some("#e0def414".into());
            c.text = Some("#e0def4".into());
            c.text_secondary = Some("#9d94b4".into());
            c.text_tertiary = Some("#8d87a5".into());
            c.success = Some("#9ccfd8".into());
            c.warning = Some("#f6c177".into());
            c.danger = Some("#eb6f92".into());
            c.info = Some("#4f93a8".into());
        },
    },
    ThemePreset {
        name: "Everforest",
        subtitle: "Forest & sage",
        accent: "#a7c080",
        window: "#1e2326",
        panel: "#272e33",
        overlay: "#2e383c",
        apply: |c| {
            c.clear();
            c.accent = Some("#a7c080".into());
            c.window = Some("#1e2326".into());
            c.sunken = Some("#191d20".into());
            c.panel = Some("#272e33".into());
            c.raised = Some("#374145".into());
            c.overlay = Some("#2e383c".into());
            c.border = Some("#495156cc".into());
            c.border_subtle = Some("#d3c6aa14".into());
            c.text = Some("#d3c6aa".into());
            c.text_secondary = Some("#9da9a0".into());
            c.text_tertiary = Some("#8fa08b".into());
            c.success = Some("#a7c080".into());
            c.warning = Some("#dbbc7f".into());
            c.danger = Some("#e67e80".into());
            c.info = Some("#7fbbb3".into());
        },
    },
];

pub(super) const QUICK_SWATCHES: &[&str] = &[
    "#d4d4d8", "#f8fafc", "#4c8dff", "#38bdf8", "#818cf8", "#a78bfa", "#e879f9", "#fb7185",
    "#ff6b6b", "#f97316", "#f5b544", "#a3e635", "#4cc38a", "#2dd4bf", "#1e1e1e", "#000000",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::runtime::parse_hex_rgba;

    fn contrast(a_hex: &str, b_hex: &str) -> f32 {
        let lum = |hex: &str| {
            let c = parse_hex_rgba(hex, 1.0).expect("preset hex parses");
            let linear = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
        };
        let (la, lb) = (lum(a_hex), lum(b_hex));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn every_preset_keeps_readable_text_tiers_on_its_window() {
        for preset in PRESETS {
            if preset.name == "Default" {
                continue; // the built-in palette, covered in ui::runtime
            }
            let mut colors = CustomThemeColors::default();
            (preset.apply)(&mut colors);
            let window = preset.window;
            let text = colors.text.as_deref().expect("preset sets text");
            let secondary = colors
                .text_secondary
                .as_deref()
                .expect("preset sets secondary text");
            let tertiary = colors
                .text_tertiary
                .as_deref()
                .expect("preset sets muted text");
            assert!(
                contrast(text, window) >= 9.0,
                "{} primary text {} on {}",
                preset.name,
                text,
                window
            );
            assert!(
                contrast(secondary, window) >= 5.0,
                "{} secondary text {} on {}",
                preset.name,
                secondary,
                window
            );
            assert!(
                contrast(tertiary, window) >= 4.0,
                "{} muted text {} on {}",
                preset.name,
                tertiary,
                window
            );
        }
    }
}
