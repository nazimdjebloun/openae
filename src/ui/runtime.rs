//! The live look of the app: the resolved palette, density, text scale and
//! code typography. [`super::tokens`] reads this, so a setting changed in the
//! settings window shows up on the next frame.
//!
//! There is one runtime for the process. It starts as the dark default and
//! is updated from [`Settings`] at launch and whenever the settings change
//! or the system appearance flips while following the system.

use std::sync::OnceLock;

use gpui_kit::Rgba;
use parking_lot::RwLock;
pub use settings::Appearance;
use settings::{
    AutoFetchPref, BackdropPref, ColorRole, CustomThemeColors, LineHeight, Preset, Settings,
    SidebarSide, SyntaxRole, TabClose,
};

/// The thinnest the light window tint gets, whatever the opacity setting. On
/// Windows the glass itself is told to be light (`window_effects`), so any
/// tint will do. Elsewhere a dark desktop would turn a thin one mid-grey.
const LIGHT_GLASS_MIN: f32 = if cfg!(target_os = "windows") { 0. } else { 0.7 };

/// How much a code block, a table or a chart is lifted off the card it lies
/// on, toward the text's color.
const BLOCK_LIFT: f32 = 0.05;

/// The same share for the chat's raised cards.
pub const CHAT_CARD_GLASS: f32 = 0.75;

/// The colors of code, by [`SyntaxRole`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyntaxPalette([Rgba; SyntaxRole::ALL.len()]);

impl SyntaxPalette {
    pub fn get(&self, role: SyntaxRole) -> Rgba {
        self.0[role as usize]
    }

    /// Code colors for a palette that names none, made from its own, so they
    /// stay in keeping with any saved theme, and moved as far as reading
    /// them on a diff takes.
    fn derived(palette: &Palette) -> Self {
        let Palette {
            text,
            text_secondary,
            text_tertiary,
            accent,
            info,
            success,
            warning,
            danger,
            ..
        } = *palette;
        let grounds = palette.code_grounds();
        Self(
            SyntaxRole::ALL
                .map(|role| match role {
                    SyntaxRole::Keyword => info,
                    SyntaxRole::Declaration => mix(info, success, 0.5),
                    SyntaxRole::Type => mix(info, accent, 0.45),
                    SyntaxRole::Function => mix(text, info, 0.55),
                    SyntaxRole::String => success,
                    SyntaxRole::Number => warning,
                    SyntaxRole::Constant => danger,
                    SyntaxRole::Variable => text,
                    SyntaxRole::Parameter => mix(text, danger, 0.4),
                    SyntaxRole::Attribute => mix(warning, text_secondary, 0.35),
                    SyntaxRole::Punctuation | SyntaxRole::Comment => text_tertiary,
                })
                .map(|color| readable(color, &grounds, palette.appearance)),
        )
    }
}

/// Resolved semantic colors for the active appearance and accent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// Active appearance.
    pub appearance: Appearance,
    // Glass.
    pub window: Rgba,
    pub window_opaque: Rgba,
    // Surfaces.
    pub sunken: Rgba,
    pub panel: Rgba,
    pub raised: Rgba,
    pub overlay: Rgba,
    /// The fill of the shell's cards: [`Palette::sunken`], thinner over glass
    /// when the theme asks for it.
    pub card: Rgba,
    /// How strong a diff's washes are, from 0 to 1.
    pub diff_wash: f32,
    /// Code blocks and tables: a little of the text's color over the card.
    pub block_surface: Rgba,
    /// Table header row on [`Palette::block_surface`], lifted once more.
    pub block_surface_header: Rgba,
    // Text.
    pub text: Rgba,
    pub text_secondary: Rgba,
    pub text_tertiary: Rgba,
    pub text_disabled: Rgba,
    // Lines.
    pub border: Rgba,
    pub border_subtle: Rgba,
    // Interaction.
    pub hover: Rgba,
    pub pressed: Rgba,
    pub selected: Rgba,
    pub selection: Rgba,
    /// The text cursor in inputs and code.
    pub cursor: Rgba,
    /// The cursor in terminals: the text's color unless the theme sets one.
    pub terminal_cursor: Rgba,
    // Accent.
    pub accent: Rgba,
    pub accent_hover: Rgba,
    pub accent_pressed: Rgba,
    pub on_accent: Rgba,
    // Status.
    pub success: Rgba,
    /// What is finished and waits to be looked at: lighter than `success`,
    /// which is what still goes on.
    pub done: Rgba,
    pub warning: Rgba,
    pub danger: Rgba,
    pub info: Rgba,
    /// An agent asking for permission, told apart from one with a question.
    pub permission: Rgba,
    /// A chat nothing was sent in yet: between the amber of a limit and the
    /// red of a failure.
    pub draft: Rgba,
    pub scrollbar: Rgba,
    pub scrollbar_hover: Rgba,
    // Git status.
    pub git_modified: Rgba,
    pub git_added: Rgba,
    pub git_deleted: Rgba,
    pub git_renamed: Rgba,
    pub git_untracked: Rgba,
    pub git_conflicted: Rgba,
    // Code.
    /// Line numbers beside code.
    pub line_number: Rgba,
    pub syntax: SyntaxPalette,
    // Misc.
    pub transparent: Rgba,
    pub group: Rgba,
    pub accent_choices: [Rgba; 6],
    pub preview_dark: [Rgba; 4],
    pub preview_light: [Rgba; 4],
    pub preview_dots: [Rgba; 3],
    pub switch_knob_on: Rgba,
    pub drop: Rgba,
    pub drop_edge: Rgba,
}

/// Parses `#rrggbb` (keeping `fallback_alpha`) or `#rrggbbaa` into [`Rgba`].
pub fn parse_hex_rgba(input: &str, fallback_alpha: f32) -> Option<Rgba> {
    let normalized = settings::normalize_hex(input)?;
    let raw = normalized.strip_prefix('#')?;
    let r = u8::from_str_radix(&raw[0..2], 16).ok()?;
    let g = u8::from_str_radix(&raw[2..4], 16).ok()?;
    let b = u8::from_str_radix(&raw[4..6], 16).ok()?;
    let a = if raw.len() == 8 {
        f32::from(u8::from_str_radix(&raw[6..8], 16).ok()?) / 255.
    } else {
        fallback_alpha
    };
    Some(Rgba {
        r: f32::from(r) / 255.,
        g: f32::from(g) / 255.,
        b: f32::from(b) / 255.,
        a,
    })
}

/// Formats an [`Rgba`] color as lowercase `#rrggbb` or `#rrggbbaa`.
pub fn format_hex(color: Rgba, include_alpha: bool) -> String {
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    if include_alpha {
        format!(
            "#{:02x}{:02x}{:02x}{:02x}",
            byte(color.r),
            byte(color.g),
            byte(color.b),
            byte(color.a)
        )
    } else {
        format!(
            "#{:02x}{:02x}{:02x}",
            byte(color.r),
            byte(color.g),
            byte(color.b)
        )
    }
}

/// Reads the current color for `role` from `palette`.
pub fn palette_role_color(palette: &Palette, role: ColorRole) -> Rgba {
    match role {
        ColorRole::Accent => palette.accent,
        ColorRole::Window => palette.window,
        ColorRole::Sunken => palette.sunken,
        ColorRole::Panel => palette.panel,
        ColorRole::Raised => palette.raised,
        ColorRole::Overlay => palette.overlay,
        ColorRole::Text => palette.text,
        ColorRole::TextSecondary => palette.text_secondary,
        ColorRole::TextTertiary => palette.text_tertiary,
        ColorRole::Border => palette.border,
        ColorRole::BorderSubtle => palette.border_subtle,
        ColorRole::Hover => palette.hover,
        ColorRole::Selected => palette.selected,
        ColorRole::Success => palette.success,
        ColorRole::Warning => palette.warning,
        ColorRole::Danger => palette.danger,
        ColorRole::Info => palette.info,
    }
}

/// Overlays user-defined hex color overrides onto `palette`.
pub fn apply_custom_colors(palette: &mut Palette, custom: &CustomThemeColors) {
    let dark = palette.appearance == Appearance::Dark;
    if let Some(c) = custom
        .accent
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.accent.a))
    {
        palette.accent = c;
        palette.accent_hover = if dark {
            mix(c, hex(0xffffffff), 0.14)
        } else {
            mix(c, hex(0x000000ff), 0.08)
        };
        palette.accent_pressed = if dark {
            mix(c, hex(0x000000ff), 0.14)
        } else {
            mix(c, hex(0x000000ff), 0.16)
        };
        let on = on_color(c);
        palette.on_accent = on;
        palette.switch_knob_on = on;
        palette.drop = with_alpha(c, 0.12);
        palette.drop_edge = with_alpha(c, 0.6);
        palette.selection = selection(palette.appearance, c);
    }
    if let Some(c) = custom
        .window
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.window.a))
    {
        palette.window = c;
        palette.window_opaque = with_alpha(c, 1.0);
    }
    if let Some(c) = custom
        .sunken
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.sunken.a))
    {
        palette.sunken = c;
    }
    if let Some(c) = custom
        .panel
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.panel.a))
    {
        palette.panel = c;
    }
    if let Some(c) = custom
        .raised
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.raised.a))
    {
        palette.raised = c;
    }
    if let Some(c) = custom
        .overlay
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, 1.0))
    {
        palette.overlay = c;
    }
    if let Some(c) = custom
        .text
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.text.a))
    {
        palette.text = c;
    }
    if let Some(c) = custom
        .text_secondary
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.text_secondary.a))
    {
        palette.text_secondary = c;
    }
    if let Some(c) = custom
        .text_tertiary
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.text_tertiary.a))
    {
        palette.text_tertiary = c;
    }
    // There is no "disabled" role to set, so it follows the muted text and
    // stays readable on the theme's own surfaces.
    if custom.text_tertiary.is_some() || custom.window.is_some() {
        palette.text_disabled = mix(palette.text_tertiary, palette.window_opaque, 0.25);
    }
    if let Some(c) = custom
        .border
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.border.a))
    {
        palette.border = c;
    }
    if let Some(c) = custom
        .border_subtle
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.border_subtle.a))
    {
        palette.border_subtle = c;
    }
    if let Some(c) = custom
        .hover
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.hover.a))
    {
        palette.hover = c;
    }
    if let Some(c) = custom
        .selected
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.selected.a))
    {
        palette.selected = c;
    }
    if let Some(c) = custom
        .success
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.success.a))
    {
        palette.success = c;
    }
    if let Some(c) = custom
        .warning
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.warning.a))
    {
        palette.warning = c;
    }
    if let Some(c) = custom
        .danger
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.danger.a))
    {
        palette.danger = c;
    }
    if let Some(c) = custom
        .info
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.info.a))
    {
        palette.info = c;
    }
    palette.done = done(palette);
    apply_ink(palette);
    apply_code_colors(palette, custom);
}

/// The theme's green, made lighter for as long as its words can be read.
fn done(palette: &Palette) -> Rgba {
    let dark = palette.appearance == Appearance::Dark;
    let lighter = mix(
        palette.success,
        hex(0xffffffff),
        if dark { 0.5 } else { 0.3 },
    );
    let card = with_alpha(palette.sunken, 1.);
    readable(lighter, &[(card, 4.)], palette.appearance)
}

/// What is drawn as a trace of the text's color, so it suits any theme:
/// pressed fills, scrollbars, groups and code blocks.
fn apply_ink(palette: &mut Palette) {
    let dark = palette.appearance == Appearance::Dark;
    let ink = |alpha: f32| with_alpha(palette.text, alpha);
    palette.pressed = ink(if dark { 0.17 } else { 0.13 });
    palette.scrollbar = ink(if dark { 0.16 } else { 0.18 });
    palette.scrollbar_hover = ink(if dark { 0.28 } else { 0.30 });
    palette.group = ink(0.03);
    // A solid window gets solid blocks: the card they lie on, lifted.
    (palette.block_surface, palette.block_surface_header) = if palette.sunken.a < 1. {
        (ink(BLOCK_LIFT), ink(BLOCK_LIFT * 0.8))
    } else {
        let lifted = |by: f32| with_alpha(mix(palette.sunken, palette.text, by), 1.);
        (lifted(BLOCK_LIFT), lifted(BLOCK_LIFT * 1.8))
    };
}

/// The fill of selected text.
fn selection(appearance: Appearance, accent: Rgba) -> Rgba {
    let dark = appearance == Appearance::Dark;
    with_alpha(accent, if dark { 0.28 } else { 0.24 })
}

/// What a theme has no editor row for: the cursor, selected text, git, code
/// and how strong the cards and diff washes are. What it doesn't set follows
/// the palette as it is by now.
fn apply_code_colors(palette: &mut Palette, custom: &CustomThemeColors) {
    let strength = |percent: Option<u8>| f32::from(percent.unwrap_or(100).min(100)) / 100.;
    palette.card = palette.sunken;
    // A solid card stays solid: thinner is only for what lies on glass.
    if palette.card.a < 1. {
        palette.card.a *= strength(custom.card_glass);
    }
    palette.diff_wash = strength(custom.diff_wash);
    let color = |hex: &Option<String>| hex.as_deref().and_then(|hex| parse_hex_rgba(hex, 1.0));
    let cursor = color(&custom.cursor);
    palette.cursor = cursor.unwrap_or(palette.accent);
    palette.terminal_cursor = cursor.unwrap_or(palette.text);
    palette.line_number = color(&custom.line_number).unwrap_or(palette.text_secondary);
    let git = &custom.git;
    for (slot, hex) in [
        (&mut palette.selection, &custom.selection),
        (&mut palette.git_modified, &git.modified),
        (&mut palette.git_added, &git.added),
        (&mut palette.git_deleted, &git.deleted),
        (&mut palette.git_renamed, &git.renamed),
        (&mut palette.git_untracked, &git.untracked),
        (&mut palette.git_conflicted, &git.conflicted),
    ] {
        if let Some(color) = color(hex) {
            *slot = color;
        }
    }
    let mut syntax = SyntaxPalette::derived(palette);
    for role in SyntaxRole::ALL {
        if let Some(color) = custom
            .syntax
            .get(role)
            .and_then(|hex| parse_hex_rgba(hex, 1.0))
        {
            // A see-through text color would be drawn over the plain text's
            // color, not over what is behind it: settle it here, on the
            // surface code lies on.
            let behind = with_alpha(palette.sunken, 1.0);
            syntax.0[role as usize] = mix(behind, with_alpha(color, 1.0), color.a);
        }
    }
    palette.syntax = syntax;
}

const fn hex(c: u32) -> Rgba {
    Rgba {
        r: ((c >> 24) & 0xff) as f32 / 255.,
        g: ((c >> 16) & 0xff) as f32 / 255.,
        b: ((c >> 8) & 0xff) as f32 / 255.,
        a: (c & 0xff) as f32 / 255.,
    }
}

fn with_alpha(color: Rgba, alpha: f32) -> Rgba {
    Rgba { a: alpha, ..color }
}

/// `a` blended toward `b` by `t` (0 gives `a`, 1 gives `b`).
pub fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

fn luminance(color: Rgba) -> f32 {
    0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b
}

/// `top` as it comes out over the opaque `below`.
fn over(top: Rgba, below: Rgba) -> Rgba {
    with_alpha(mix(below, with_alpha(top, below.a), top.a), below.a)
}

/// The WCAG contrast ratio between two opaque colors, from 1 to 21.
fn contrast(a: Rgba, b: Rgba) -> f32 {
    let light = |color: Rgba| {
        let linear = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        luminance(Rgba {
            r: linear(color.r),
            g: linear(color.g),
            b: linear(color.b),
            a: 1.,
        })
    };
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// How strong gpui-component draws a diff's washes, before
/// [`Palette::diff_wash`].
const LINE_WASH: f32 = 0.12;
const WORD_WASH: f32 = 0.3;

/// `color`, moved toward white in dark or black in light until it has the
/// contrast each ground asks for.
fn readable(color: Rgba, grounds: &[(Rgba, f32)], appearance: Appearance) -> Rgba {
    let end = match appearance {
        Appearance::Dark => hex(0xffffffff),
        Appearance::Light => hex(0x000000ff),
    };
    (0..=20)
        .map(|step| mix(color, end, step as f32 * 0.05))
        .find(|color| {
            grounds
                .iter()
                .all(|(ground, least)| contrast(*color, *ground) >= *least)
        })
        .unwrap_or(end)
}

/// Text or icon color that reads on `background`.
pub fn on_color(background: Rgba) -> Rgba {
    if luminance(background) > 0.55 {
        hex(0x111113ff)
    } else {
        hex(0xfbfbfdff)
    }
}

/// The six offered accents for an appearance. The first is the neutral
/// default: soft light grey on dark glass, deep slate on light glass.
fn accent_choices(appearance: Appearance) -> [Rgba; 6] {
    match appearance {
        Appearance::Dark => [
            hex(0xd4d4d8ff),
            hex(0x4c8dffff),
            hex(0xa78bfaff),
            hex(0x4cc38aff),
            hex(0xf5b544ff),
            hex(0xff7a90ff),
        ],
        Appearance::Light => [
            hex(0x3f3f46ff),
            hex(0x3b76e8ff),
            hex(0x7c5cf0ff),
            hex(0x1f9d6bff),
            hex(0xc9881eff),
            hex(0xe0526aff),
        ],
    }
}

impl Palette {
    /// What code is read on, and the contrast it needs there: the card, a
    /// diff's changed lines, and the changed words in them.
    fn code_grounds(&self) -> Vec<(Rgba, f32)> {
        let card = with_alpha(self.sunken, 1.);
        let mut grounds = vec![(card, 4.5)];
        for status in [self.success, self.danger] {
            let line = over(with_alpha(status, LINE_WASH * self.diff_wash), card);
            let word = over(with_alpha(status, WORD_WASH * self.diff_wash), line);
            grounds.extend([(line, 4.5), (word, 3.)]);
        }
        grounds
    }

    /// The default theme's palette for `appearance`, the accent index, opacity
    /// (percent) and backdrop. Another theme's colors go over it with
    /// [`apply_custom_colors`].
    pub fn resolve(
        appearance: Appearance,
        accent: u8,
        opacity: u8,
        backdrop: BackdropPref,
    ) -> Self {
        let alpha = if backdrop == BackdropPref::Solid {
            1.0
        } else {
            f32::from(opacity.clamp(45, 100)) / 100.0
        };
        let choices = accent_choices(appearance);
        let base_accent = choices[usize::from(accent % 6)];
        let dark = appearance == Appearance::Dark;
        let accent_hover = if dark {
            mix(base_accent, hex(0xffffffff), 0.14)
        } else {
            mix(base_accent, hex(0x000000ff), 0.08)
        };
        let accent_pressed = if dark {
            mix(base_accent, hex(0x000000ff), 0.14)
        } else {
            mix(base_accent, hex(0x000000ff), 0.16)
        };
        let on_accent = on_color(base_accent);
        let preview_dots = [
            if dark {
                hex(0x4cc38aff)
            } else {
                hex(0x1e9e63ff)
            },
            hex(0xa78bfaff),
            if dark {
                hex(0xf5b544ff)
            } else {
                hex(0xc07c12ff)
            },
        ];

        // Glass. The window shows as much of the desktop as the opacity
        // setting says. What holds text covers more of it, so neither the
        // desktop nor a thin tint takes the contrast away.
        let solid = backdrop == BackdropPref::Solid;
        let window = if dark {
            alpha
        } else {
            alpha.max(LIGHT_GLASS_MIN)
        };
        let cover = |least: f32| {
            let glass = if solid { 1. } else { window.max(least) };
            with_alpha(hex(0x000000ff), glass)
        };
        let unset = hex(0x00000000);

        let mut palette = Self {
            appearance,
            window: cover(0.),
            window_opaque: cover(1.),
            sunken: cover(if dark { 0.72 } else { 0.78 }),
            panel: cover(0.85),
            raised: cover(if dark { 0.9 } else { 0.92 }),
            // Popovers must fully cover text behind them, including in a
            // translucent window backdrop.
            overlay: cover(1.),
            card: unset,
            diff_wash: 1.,
            block_surface: unset,
            block_surface_header: unset,
            text: cover(1.),
            text_secondary: cover(1.),
            text_tertiary: cover(1.),
            text_disabled: cover(1.),
            border: cover(1.),
            border_subtle: cover(1.),
            hover: cover(1.),
            pressed: unset,
            selected: cover(1.),
            selection: selection(appearance, base_accent),
            cursor: base_accent,
            terminal_cursor: unset,
            accent: base_accent,
            accent_hover,
            accent_pressed,
            on_accent,
            success: cover(1.),
            done: unset,
            warning: cover(1.),
            danger: cover(1.),
            info: cover(1.),
            permission: hex(if dark { 0xc4a2f2ff } else { 0x7440b8ff }),
            draft: hex(if dark { 0xff8f33ff } else { 0xba4a00ff }),
            scrollbar: unset,
            scrollbar_hover: unset,
            git_modified: unset,
            git_added: unset,
            git_deleted: unset,
            git_renamed: unset,
            git_untracked: unset,
            git_conflicted: unset,
            line_number: unset,
            syntax: SyntaxPalette([unset; SyntaxRole::ALL.len()]),
            transparent: unset,
            group: unset,
            accent_choices: choices,
            preview_dark: [unset; 4],
            preview_light: [unset; 4],
            preview_dots,
            switch_knob_on: on_accent,
            drop: with_alpha(base_accent, 0.12),
            drop_edge: with_alpha(base_accent, 0.6),
        };
        let theme = Preset::default_theme();
        apply_custom_colors(&mut palette, &theme.colors(appearance));
        palette.preview_dark = preview(&theme.colors(Appearance::Dark));
        palette.preview_light = preview(&theme.colors(Appearance::Light));
        palette
    }
}

/// A theme's half as the miniature windows on the theme picker draw it:
/// `[backdrop, fill, hairline, popover]`.
fn preview(colors: &CustomThemeColors) -> [Rgba; 4] {
    let color = |role| {
        colors
            .get(role)
            .and_then(|hex| parse_hex_rgba(hex, 1.))
            .unwrap_or(hex(0x000000ff))
    };
    let (card, text) = (color(ColorRole::Sunken), color(ColorRole::Text));
    [
        card,
        mix(card, text, 0.14),
        mix(card, text, 0.16),
        color(ColorRole::Overlay),
    ]
}

/// Everything the design tokens vary at runtime.
#[derive(Debug, Clone, PartialEq)]
pub struct Runtime {
    /// Resolved palette.
    pub palette: Palette,
    /// Which half of a theme the settings ask for. The palette's own
    /// appearance can differ, for a saved theme whose colors do.
    pub mode: Appearance,
    /// What material sits behind the windows.
    pub backdrop: BackdropPref,
    /// Row and spacing scale.
    pub density: f32,
    /// The gap between the sidebar and the content, in pixels.
    pub card_gap: f32,
    /// Interface text scale (`ui_font_size / 13`).
    pub ui_scale: f32,
    /// When tabs show their close buttons.
    pub tab_close: TabClose,
    /// Which side of the window the sidebar sits on.
    pub sidebar_side: SidebarSide,
    /// Which side of the window the icon rail sits on, resolved.
    pub rail_side: SidebarSide,
    /// The sidebar's width in pixels.
    pub sidebar_width: f32,
    /// Whether the sidebar shows its drag handle.
    pub sidebar_resizable: bool,
    /// How often git remotes are fetched on a timer.
    pub auto_fetch: AutoFetchPref,
    /// Whether the status bar is shown.
    pub status_bar: bool,
    /// Interface font family.
    pub ui_font: String,
    /// Code font family.
    pub code_font: String,
    /// The font terminals take icons from; empty for the bundled one.
    pub icon_font: String,
    /// Code font size in pixels.
    pub code_font_size: f32,
    /// Code line-height multiple.
    pub line_height: f32,
    /// Code ligatures.
    pub ligatures: bool,
    /// Collapse animation when the user asks for reduced motion.
    pub reduced_motion: bool,
    /// Long lines in chat code blocks wrap instead of scrolling sideways.
    pub wrap_code_blocks: bool,
    /// Long cells in chat tables wrap instead of scrolling sideways.
    pub wrap_tables: bool,
}

impl Default for Runtime {
    fn default() -> Self {
        let settings = Settings::default();
        let mut runtime = Self {
            palette: Palette::dark(),
            mode: Appearance::Dark,
            backdrop: settings.backdrop,
            density: 1.0,
            card_gap: f32::from(settings.card_gap.pixels()),
            ui_scale: 1.0,
            tab_close: TabClose::OnHover,
            sidebar_side: settings.sidebar_side,
            rail_side: settings.rail_side.resolve(settings.sidebar_side),
            sidebar_width: f32::from(settings.sidebar_width),
            sidebar_resizable: settings.sidebar_resizable,
            auto_fetch: settings.auto_fetch,
            status_bar: settings.status_bar,
            ui_font: settings.ui_font.clone(),
            code_font: settings.code_font.clone(),
            icon_font: settings.terminal_icon_font.clone(),
            code_font_size: 13.0,
            line_height: LineHeight::Normal.factor(),
            ligatures: true,
            reduced_motion: settings.reduce_motion,
            wrap_code_blocks: settings.wrap_code_blocks,
            wrap_tables: settings.wrap_tables,
        };
        runtime.apply(&settings, false);
        runtime
    }
}

impl Runtime {
    /// Updates the runtime from settings; `system_light` is the OS appearance
    /// used when the theme is set to follow the system.
    pub fn apply(&mut self, settings: &Settings, system_light: bool) {
        self.mode = settings.theme.appearance(system_light);
        let colors = settings.colors(self.mode);
        let backdrop = effective_backdrop(settings.backdrop);
        // What the colors are goes over what the theme calls itself: dark
        // surfaces need light icons, glass and controls whatever its name.
        self.palette = Palette::resolve(
            colors.appearance().unwrap_or(self.mode),
            settings.accent,
            settings.opacity,
            backdrop,
        );
        apply_custom_colors(&mut self.palette, &colors);
        self.palette.preview_dark = preview(&settings.preset_colors(Appearance::Dark));
        self.palette.preview_light = preview(&settings.preset_colors(Appearance::Light));
        self.backdrop = backdrop;
        self.density = settings.density.scale();
        self.card_gap = f32::from(settings.card_gap.pixels());
        self.ui_scale = f32::from(settings.ui_font_size) / 13.0;
        self.tab_close = settings.tab_close;
        self.sidebar_side = settings.sidebar_side;
        self.rail_side = settings.rail_side.resolve(settings.sidebar_side);
        self.sidebar_width = f32::from(settings.sidebar_width);
        self.sidebar_resizable = settings.sidebar_resizable;
        self.auto_fetch = settings.auto_fetch;
        self.status_bar = settings.status_bar;
        self.ui_font = settings.ui_font.clone();
        self.code_font = settings.code_font.clone();
        self.icon_font = settings.terminal_icon_font.clone();
        self.code_font_size = f32::from(settings.code_font_size);
        self.line_height = settings.line_height.factor();
        self.ligatures = settings.ligatures;
        self.reduced_motion = settings.reduce_motion;
        self.wrap_code_blocks = settings.wrap_code_blocks;
        self.wrap_tables = settings.wrap_tables;
    }
}

/// What the window can really be made of: on Linux without a compositor blur,
/// Glass is a blurred wallpaper painted in the window (`ui::wallpaper`), so it
/// still counts as glass. Other systems that can't blur fall back to solid.
fn effective_backdrop(backdrop: BackdropPref) -> BackdropPref {
    if backdrop == BackdropPref::Solid
        || cfg!(target_os = "linux")
        || super::window_effects::blur_available()
    {
        backdrop
    } else {
        BackdropPref::Solid
    }
}

impl Palette {
    fn dark() -> Self {
        Self::resolve(Appearance::Dark, 0, 70, BackdropPref::Acrylic)
    }
}

static RUNTIME: OnceLock<RwLock<Runtime>> = OnceLock::new();

fn lock() -> &'static RwLock<Runtime> {
    RUNTIME.get_or_init(|| RwLock::new(Runtime::default()))
}

/// A snapshot of the runtime. Cheap: everything is copy or a short clone.
pub fn snapshot() -> Runtime {
    lock().read().clone()
}

/// Reads one value from the runtime.
pub fn with<R>(f: impl FnOnce(&Runtime) -> R) -> R {
    f(&lock().read())
}

/// The active palette.
pub fn palette() -> Palette {
    lock().read().palette
}

/// Which half of a theme the settings ask for: the one an edit goes to.
pub fn mode() -> Appearance {
    lock().read().mode
}

/// Applies settings to the runtime; returns the resolved appearance.
pub fn apply(settings: &Settings, system_light: bool) -> Appearance {
    let mut runtime = lock().write();
    runtime.apply(settings, system_light);
    runtime.palette.appearance
}

#[cfg(test)]
mod tests;
