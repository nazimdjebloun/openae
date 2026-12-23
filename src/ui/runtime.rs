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
use settings::{
    AutoFetchPref, BackdropPref, ColorRole, CustomThemeColors, LineHeight, Settings, SidebarSide,
    SyntaxRole, TabClose, ThemePref,
};

/// Which palette is resolved right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Appearance {
    /// Dark glass.
    #[default]
    Dark,
    /// Light glass.
    Light,
}

/// The thinnest the light window tint gets, whatever the opacity setting.
const LIGHT_GLASS_MIN: f32 = 0.7;

/// How much of the window's opacity a chat's code blocks, tables and charts
/// take. They lie on the content card, itself on the window's glass, so a
/// share this small keeps them nearly as see-through as the app.
const BLOCK_GLASS: f32 = 0.35;

/// The same share for the chat's raised cards.
pub const CHAT_CARD_GLASS: f32 = 0.75;

/// The colors of code, by [`SyntaxRole`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyntaxPalette([Rgba; SyntaxRole::ALL.len()]);

impl SyntaxPalette {
    pub fn get(&self, role: SyntaxRole) -> Rgba {
        self.0[role as usize]
    }

    /// Code colors for a palette that names none, made from its own: they
    /// stay in keeping with every built-in palette, preset and saved theme.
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
        Self(SyntaxRole::ALL.map(|role| match role {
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
        }))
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
    /// Code blocks and tables: follows the window transparency setting and
    /// sits a little darker than the glass behind it.
    pub block_surface: Rgba,
    /// Table header row on [`Palette::block_surface`], lifted just enough to
    /// separate it while keeping the same window transparency.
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
    pub warning: Rgba,
    pub danger: Rgba,
    pub info: Rgba,
    /// An agent asking for permission, told apart from one with a question.
    pub permission: Rgba,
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
    }
    if let Some(c) = custom
        .window
        .as_deref()
        .and_then(|s| parse_hex_rgba(s, palette.window.a))
    {
        let dark = palette.appearance == Appearance::Dark;
        palette.window = c;
        palette.window_opaque = with_alpha(c, 1.0);
        let darker = if dark {
            mix(c, hex(0x000000ff), 0.35)
        } else {
            mix(c, hex(0x000000ff), 0.12)
        };
        let block_alpha = if c.a < 1. { c.a * BLOCK_GLASS } else { 1. };
        palette.block_surface = with_alpha(darker, block_alpha);
        let header = mix(darker, hex(0xffffffff), if dark { 0.07 } else { 0.35 });
        palette.block_surface_header = with_alpha(header, block_alpha);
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
    apply_code_colors(palette, custom);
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
            hex(0x52525bff),
            hex(0x3b76e8ff),
            hex(0x7c5cf0ff),
            hex(0x1f9d6bff),
            hex(0xc9881eff),
            hex(0xe0526aff),
        ],
    }
}

impl Palette {
    /// Resolves the palette for `appearance`, the accent index, opacity
    /// (percent) and whether the backdrop is solid.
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

        // The default dark palette: pure black glass, soft off-white text,
        // restrained greys. Each surface is one quiet step above the last
        // (window, panel, raised, overlay) and the text tiers step down
        // clearly (primary, secondary, muted, disabled).
        let mut palette = Self {
            appearance,
            window: hex(0x00000000),
            window_opaque: hex(0x000000ff),
            sunken: hex(0x08080880),
            panel: hex(0x111111a6),
            raised: hex(0x191919d9),
            // Popovers must fully cover text behind them, including in a
            // translucent window backdrop.
            overlay: hex(0x1e1e1eff),
            card: hex(0x00000000),
            diff_wash: 1.,
            block_surface: hex(0x00000000),
            block_surface_header: hex(0x00000000),
            text: hex(0xdededeff),
            text_secondary: hex(0xa6a6a6ff),
            text_tertiary: hex(0x949494ff),
            text_disabled: hex(0x7a7a7aff),
            border: hex(0x292929ff),
            border_subtle: hex(0x1f1f1fff),
            // Interaction fills stay translucent white: over the black
            // glass they land near #242424, and over a lighter preset
            // surface (Nord, Gruvbox) they still lift instead of darkening.
            hover: hex(0xffffff14),
            pressed: hex(0xffffff24),
            selected: hex(0xffffff1c),
            selection: hex(0xffffff2e),
            cursor: base_accent,
            terminal_cursor: hex(0x00000000),
            accent: base_accent,
            accent_hover,
            accent_pressed,
            on_accent,
            success: hex(0x53bd8aff),
            warning: hex(0xe9b44cff),
            danger: hex(0xe5736bff),
            info: hex(0x6db3e8ff),
            permission: hex(0xc4a2f2ff),
            scrollbar: hex(0xffffff1f),
            scrollbar_hover: hex(0xffffff38),
            git_modified: hex(0xe2c08dff),
            git_added: hex(0x8fc99aff),
            git_deleted: hex(0xe58a8aff),
            git_renamed: hex(0x8cbfe6ff),
            git_untracked: hex(0x7fcbb4ff),
            git_conflicted: hex(0xf08c6eff),
            line_number: hex(0x00000000),
            syntax: SyntaxPalette([hex(0x00000000); SyntaxRole::ALL.len()]),
            transparent: hex(0x00000000),
            group: hex(0xffffff08),
            accent_choices: choices,
            preview_dark: [
                hex(0x000000ff),
                hex(0x2b2b2bff),
                hex(0x292929ff),
                hex(0x1a1a1aff),
            ],
            preview_light: [
                hex(0xf7f7f8ff),
                hex(0xe3e3e8ff),
                hex(0xdbdbe0ff),
                hex(0xfcfcfcff),
            ],
            preview_dots,
            switch_knob_on: on_accent,
            drop: with_alpha(base_accent, 0.12),
            drop_edge: with_alpha(base_accent, 0.6),
        };

        if !dark {
            // The light palette mirrors the dark one's hierarchy: wells
            // inset below the window, panels a step down, raised controls
            // lifted back toward white, and text tiers that step down
            // clearly instead of clustering near-black.
            palette.window_opaque = hex(0xf5f5f6ff);
            palette.window = hex(0xf5f5f600);
            // Over glass the wells and panels are as see-through as the dark
            // ones. On a solid window they keep more of their own tone.
            let solid = backdrop == BackdropPref::Solid;
            palette.sunken = hex(if solid { 0xececf0cc } else { 0xececf080 });
            palette.panel = hex(if solid { 0xefeff2cc } else { 0xefeff2a6 });
            palette.raised = hex(0xfcfcfcd9);
            palette.overlay = hex(0xffffffff);
            palette.text = hex(0x1b1b1eff);
            palette.text_secondary = hex(0x45464dff);
            palette.text_tertiary = hex(0x5a5b63ff);
            palette.text_disabled = hex(0x73747cff);
            palette.border = hex(0x0000001f);
            palette.border_subtle = hex(0x0000000d);
            palette.hover = hex(0x0000000d);
            palette.pressed = hex(0x00000017);
            palette.selected = hex(0x00000018);
            palette.selection = hex(0x3b76e840);
            palette.success = hex(0x177a4cff);
            palette.warning = hex(0x9c6508ff);
            palette.danger = hex(0xcf3238ff);
            palette.info = hex(0x1f6fb4ff);
            palette.permission = hex(0x7a48bdff);
            palette.scrollbar = hex(0x00000026);
            palette.scrollbar_hover = hex(0x00000040);
            palette.git_modified = hex(0x9a6b1fff);
            palette.git_added = hex(0x2f8a52ff);
            palette.git_deleted = hex(0xc53b3bff);
            palette.git_renamed = hex(0x2c6fb3ff);
            palette.git_untracked = hex(0x1f8a7aff);
            palette.git_conflicted = hex(0xc2542bff);
            palette.group = hex(0x00000007);
        }

        // Solid dark (no transparency): resolve the surfaces fully opaque
        // and take one step off the borders. Over a blurred backdrop the
        // translucent surfaces and firmer borders blend softly; over a
        // solid black window the same values composite into hard, stacked
        // near-black layers with bright outlines — the shell reads rough.
        // Opaque steps and softer lines keep the same hierarchy calm.
        if dark && backdrop == BackdropPref::Solid {
            palette.sunken = hex(0x080808ff);
            palette.panel = hex(0x111111ff);
            palette.raised = hex(0x191919ff);
            palette.border = hex(0x242424ff);
            palette.border_subtle = hex(0x1c1c1cff);
        }

        let base_tint = if dark {
            hex(0x000000ff)
        } else {
            hex(0xf5f5f6ff)
        };
        // Light glass takes its text on a light tint: thinner than this, a
        // dark desktop behind turns it mid-grey and the text fades out.
        let alpha = if dark {
            alpha
        } else {
            alpha.max(LIGHT_GLASS_MIN)
        };
        palette.window = with_alpha(base_tint, alpha);
        // Code blocks, tables and charts follow the window's transparency (so
        // they turn solid only when the backdrop is solid), kept distinct
        // from what is under them: darker on light glass, lifted off the
        // black dark glass.
        let solid = backdrop == BackdropPref::Solid;
        let (block_alpha, block_tint, header_tint) = match (solid, dark) {
            (true, true) => (1.0, hex(0x050505ff), hex(0x131313ff)),
            (true, false) => (1.0, hex(0xe4e4e9ff), hex(0xeaeaefff)),
            (false, true) => (alpha * BLOCK_GLASS, hex(0x2a2a2aff), hex(0x3a3a3aff)),
            (false, false) => (alpha * BLOCK_GLASS, hex(0xd4d4dcff), hex(0xe0e0e8ff)),
        };
        palette.block_surface = with_alpha(block_tint, block_alpha);
        palette.block_surface_header = with_alpha(header_tint, block_alpha);
        apply_code_colors(&mut palette, &CustomThemeColors::default());
        palette
    }
}

/// Everything the design tokens vary at runtime.
#[derive(Debug, Clone, PartialEq)]
pub struct Runtime {
    /// Resolved palette.
    pub palette: Palette,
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
}

impl Default for Runtime {
    fn default() -> Self {
        let settings = Settings::default();
        let mut runtime = Self {
            palette: Palette::dark(),
            backdrop: settings.backdrop,
            density: 1.0,
            card_gap: f32::from(settings.card_gap.pixels()),
            ui_scale: 1.0,
            tab_close: TabClose::OnHover,
            sidebar_side: settings.sidebar_side,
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
        };
        runtime.apply(&settings, false);
        runtime
    }
}

impl Runtime {
    /// Updates the runtime from settings; `system_light` is the OS appearance
    /// used when the theme is set to follow the system.
    pub fn apply(&mut self, settings: &Settings, system_light: bool) {
        let appearance = match settings.theme {
            ThemePref::Dark => Appearance::Dark,
            ThemePref::Light => Appearance::Light,
            ThemePref::System if system_light => Appearance::Light,
            ThemePref::System => Appearance::Dark,
        };
        self.palette = Palette::resolve(
            appearance,
            settings.accent,
            settings.opacity,
            settings.backdrop,
        );
        apply_custom_colors(&mut self.palette, &settings.custom_colors);
        self.backdrop = settings.backdrop;
        self.density = settings.density.scale();
        self.card_gap = f32::from(settings.card_gap.pixels());
        self.ui_scale = f32::from(settings.ui_font_size) / 13.0;
        self.tab_close = settings.tab_close;
        self.sidebar_side = settings.sidebar_side;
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

/// Applies settings to the runtime; returns the resolved appearance.
pub fn apply(settings: &Settings, system_light: bool) -> Appearance {
    let mut runtime = lock().write();
    runtime.apply(settings, system_light);
    runtime.palette.appearance
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_surface_follows_window_opacity_and_stays_off_the_glass() {
        let dark = Palette::resolve(Appearance::Dark, 0, 45, BackdropPref::Acrylic);
        assert!((dark.window.a - 0.45).abs() < 1e-6);
        assert!((dark.block_surface.a - dark.window.a * BLOCK_GLASS).abs() < 1e-6);
        // The dark glass is pure black, so code blocks lift a shade off it
        // instead of sinking below it (there is nowhere darker to go).
        assert!(luminance(dark.block_surface) > luminance(dark.window));

        // Light glass never thins past its floor, or it greys over a dark
        // desktop.
        let light = Palette::resolve(Appearance::Light, 0, 60, BackdropPref::Acrylic);
        assert!((light.window.a - LIGHT_GLASS_MIN).abs() < 1e-6);
        assert!((light.block_surface.a - light.window.a * BLOCK_GLASS).abs() < 1e-6);
        assert!(luminance(light.block_surface) < luminance(light.window));
        // Table headers stay on the same transparent glass, lifted from the
        // body so header labels read as a separate row.
        assert!((dark.block_surface_header.a - dark.block_surface.a).abs() < 1e-6);
        assert!((light.block_surface_header.a - light.block_surface.a).abs() < 1e-6);
        assert!(luminance(dark.block_surface_header) > luminance(dark.block_surface));
        assert!(luminance(light.block_surface_header) > luminance(light.block_surface));
        assert!(luminance(light.block_surface_header) < luminance(light.window));

        // A solid backdrop makes the window opaque, so code and tables turn
        // solid too.
        let solid = Palette::resolve(Appearance::Dark, 0, 45, BackdropPref::Solid);
        assert_eq!(solid.window.a, 1.0);
        assert_eq!(solid.block_surface.a, 1.0);
    }

    #[test]
    fn solid_dark_resolves_opaque_surfaces_with_softer_borders() {
        let solid = Palette::resolve(Appearance::Dark, 0, 70, BackdropPref::Solid);
        assert_eq!(solid.sunken.a, 1.0);
        assert_eq!(solid.panel.a, 1.0);
        assert_eq!(solid.raised.a, 1.0);
        assert_eq!(solid.window.a, 1.0);

        let glass = Palette::resolve(Appearance::Dark, 0, 70, BackdropPref::Acrylic);
        assert!(glass.panel.a < 1.0, "glass keeps translucent surfaces");
        assert!(
            luminance(solid.border) < luminance(glass.border),
            "solid borders sit softer than glass borders"
        );
        assert!(
            luminance(solid.border_subtle) < luminance(glass.border_subtle),
            "solid hairlines sit softer than glass hairlines"
        );
    }

    /// WCAG contrast ratio between two opaque colors.
    fn contrast(a: Rgba, b: Rgba) -> f32 {
        let lum = |c: Rgba| {
            let linear = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
        };
        let (hi, lo) = {
            let (la, lb) = (lum(a), lum(b));
            (la.max(lb), la.min(lb))
        };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn built_in_palettes_keep_readable_tiers_on_the_window() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let palette = Palette::resolve(appearance, 0, 100, BackdropPref::Solid);
            let bg = palette.window_opaque;
            assert!(
                contrast(palette.text, bg) >= 9.0,
                "{appearance:?} primary text"
            );
            assert!(
                contrast(palette.text_secondary, bg) >= 5.0,
                "{appearance:?} secondary text"
            );
            assert!(
                contrast(palette.text_tertiary, bg) >= 4.0,
                "{appearance:?} muted text"
            );
            // The tiers step down strictly (toward the background), and
            // disabled sits below muted — never brighter than body text.
            let step = |a: Rgba, b: Rgba| {
                let from_bg = |c: Rgba| (luminance(c) - luminance(bg)).abs();
                from_bg(a) > from_bg(b)
            };
            assert!(step(palette.text, palette.text_secondary), "{appearance:?}");
            assert!(
                step(palette.text_secondary, palette.text_tertiary),
                "{appearance:?}"
            );
            assert!(
                step(palette.text_tertiary, palette.text_disabled),
                "{appearance:?} disabled below muted"
            );
        }
    }

    #[test]
    fn custom_window_color_recomputes_the_block_surface() {
        let mut palette = Palette::resolve(Appearance::Dark, 0, 50, BackdropPref::Acrylic);
        let custom = CustomThemeColors {
            window: Some("#336699".to_owned()),
            ..Default::default()
        };
        apply_custom_colors(&mut palette, &custom);
        assert!((palette.window.a - 0.5).abs() < 1e-6);
        assert!((palette.block_surface.a - palette.window.a * BLOCK_GLASS).abs() < 1e-6);
        assert!(luminance(palette.block_surface) < luminance(palette.window));
    }
}
