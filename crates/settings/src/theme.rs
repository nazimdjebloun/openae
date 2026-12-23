//! Theme colors: the roles a theme sets, the user's saved themes and the
//! names and ids they get.

use serde::{Deserialize, Serialize};

use crate::code_theme::{GitThemeColors, SyntaxThemeColors, normalize_slots};
use crate::{Appearance, ThemePref};

/// Semantic UI color roles users can override in the advanced theme editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorRole {
    /// Primary accent color.
    Accent,
    /// Base window tint behind the glass.
    Window,
    /// Sunken surface (wells, footers, tracks).
    Sunken,
    /// Panel surface (sidebars and main panels).
    Panel,
    /// Raised surface (controls, inputs, active tabs).
    Raised,
    /// Overlay surface (dialogs, menus, popovers).
    Overlay,
    /// Primary foreground text.
    Text,
    /// Secondary foreground text.
    TextSecondary,
    /// Muted tertiary text.
    TextTertiary,
    /// Standard border color.
    Border,
    /// Subtle hairline border color.
    BorderSubtle,
    /// Hover background highlight.
    Hover,
    /// Selected row or item background.
    Selected,
    /// Success status color.
    Success,
    /// Warning status color.
    Warning,
    /// Danger or destructive status color.
    Danger,
    /// Informational status color.
    Info,
}

impl ColorRole {
    /// Every customizable color role in display order.
    pub const ALL: [Self; 17] = [
        Self::Accent,
        Self::Window,
        Self::Sunken,
        Self::Panel,
        Self::Raised,
        Self::Overlay,
        Self::Text,
        Self::TextSecondary,
        Self::TextTertiary,
        Self::Border,
        Self::BorderSubtle,
        Self::Hover,
        Self::Selected,
        Self::Success,
        Self::Warning,
        Self::Danger,
        Self::Info,
    ];

    /// Short display label for the theme editor.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Accent => "Accent",
            Self::Window => "Window tint",
            Self::Sunken => "Sunken surface",
            Self::Panel => "Panel surface",
            Self::Raised => "Raised surface",
            Self::Overlay => "Overlay / Dialog",
            Self::Text => "Primary text",
            Self::TextSecondary => "Secondary text",
            Self::TextTertiary => "Muted text",
            Self::Border => "Border",
            Self::BorderSubtle => "Subtle hairline",
            Self::Hover => "Hover highlight",
            Self::Selected => "Selected fill",
            Self::Success => "Success",
            Self::Warning => "Warning",
            Self::Danger => "Danger",
            Self::Info => "Info",
        }
    }

    /// Whether, unless the theme says otherwise, how see-through this color
    /// is comes from the opacity and backdrop settings. A theme must not take
    /// that alpha as its own, or the settings stop reaching it.
    pub const fn alpha_follows_settings(self) -> bool {
        matches!(
            self,
            Self::Window | Self::Sunken | Self::Panel | Self::Raised
        )
    }

    /// Brief explanation of where the color role is used.
    pub const fn description(self) -> &'static str {
        match self {
            Self::Accent => "Primary buttons, focus rings, active rail mark and switches.",
            Self::Window => "Base tint painted behind the frosted glass window.",
            Self::Sunken => "Wells, dialog footers, code blocks and inset tracks.",
            Self::Panel => "Sidebars, explorer and main workspace panels.",
            Self::Raised => "Controls, inputs, active tabs and secondary buttons.",
            Self::Overlay => "Dialogs, menus, popovers and tooltips.",
            Self::Text => "Headings, labels and primary body text.",
            Self::TextSecondary => "Descriptions, icons and secondary labels.",
            Self::TextTertiary => "Placeholders, hints and muted metadata.",
            Self::Border => "Control outlines, focused borders and dividers.",
            Self::BorderSubtle => "Hairlines separating panels, groups and sections.",
            Self::Hover => "Background tint when hovering interactive rows.",
            Self::Selected => "Active row and selected navigation item fill.",
            Self::Success => "Passing checks, added items and positive status.",
            Self::Warning => "Pending states, cautions and modified notices.",
            Self::Danger => "Destructive actions, errors and failed checks.",
            Self::Info => "Informational badges, notes and neutral callouts.",
        }
    }
}

/// Optional hex color overrides (`#rrggbb` or `#rrggbbaa`) for the app UI.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomThemeColors {
    /// Override for [`ColorRole::Accent`].
    pub accent: Option<String>,
    /// Override for [`ColorRole::Window`].
    pub window: Option<String>,
    /// Override for [`ColorRole::Sunken`].
    pub sunken: Option<String>,
    /// Override for [`ColorRole::Panel`].
    pub panel: Option<String>,
    /// Override for [`ColorRole::Raised`].
    pub raised: Option<String>,
    /// Override for [`ColorRole::Overlay`].
    pub overlay: Option<String>,
    /// Override for [`ColorRole::Text`].
    pub text: Option<String>,
    /// Override for [`ColorRole::TextSecondary`].
    pub text_secondary: Option<String>,
    /// Override for [`ColorRole::TextTertiary`].
    pub text_tertiary: Option<String>,
    /// Override for [`ColorRole::Border`].
    pub border: Option<String>,
    /// Override for [`ColorRole::BorderSubtle`].
    pub border_subtle: Option<String>,
    /// Override for [`ColorRole::Hover`].
    pub hover: Option<String>,
    /// Override for [`ColorRole::Selected`].
    pub selected: Option<String>,
    /// Override for [`ColorRole::Success`].
    pub success: Option<String>,
    /// Override for [`ColorRole::Warning`].
    pub warning: Option<String>,
    /// Override for [`ColorRole::Danger`].
    pub danger: Option<String>,
    /// Override for [`ColorRole::Info`].
    pub info: Option<String>,
    // The rest have no row in the theme editor (they aren't `ColorRole`s).
    /// The text cursor; the accent when unset.
    pub cursor: Option<String>,
    /// Selected text.
    pub selection: Option<String>,
    /// Line numbers beside code.
    pub line_number: Option<String>,
    /// What git says of a file.
    pub git: GitThemeColors,
    /// Code.
    pub syntax: SyntaxThemeColors,
    // Not colors, but how strongly two of them are drawn, in percent of the
    // app's own; 100 when unset.
    /// The fill of the shell's cards over glass. Lower lets more of the
    /// backdrop through.
    pub card_glass: Option<u8>,
    /// The washes behind changed lines and words in a diff.
    pub diff_wash: Option<u8>,
}

impl CustomThemeColors {
    /// Returns the hex override for `role`, if any.
    pub fn get(&self, role: ColorRole) -> Option<&str> {
        match role {
            ColorRole::Accent => self.accent.as_deref(),
            ColorRole::Window => self.window.as_deref(),
            ColorRole::Sunken => self.sunken.as_deref(),
            ColorRole::Panel => self.panel.as_deref(),
            ColorRole::Raised => self.raised.as_deref(),
            ColorRole::Overlay => self.overlay.as_deref(),
            ColorRole::Text => self.text.as_deref(),
            ColorRole::TextSecondary => self.text_secondary.as_deref(),
            ColorRole::TextTertiary => self.text_tertiary.as_deref(),
            ColorRole::Border => self.border.as_deref(),
            ColorRole::BorderSubtle => self.border_subtle.as_deref(),
            ColorRole::Hover => self.hover.as_deref(),
            ColorRole::Selected => self.selected.as_deref(),
            ColorRole::Success => self.success.as_deref(),
            ColorRole::Warning => self.warning.as_deref(),
            ColorRole::Danger => self.danger.as_deref(),
            ColorRole::Info => self.info.as_deref(),
        }
    }

    /// Sets or clears the override for `role`. Invalid hex strings clear it.
    pub fn set(&mut self, role: ColorRole, value: Option<&str>) {
        let normalized = value.and_then(normalize_hex);
        let slot = match role {
            ColorRole::Accent => &mut self.accent,
            ColorRole::Window => &mut self.window,
            ColorRole::Sunken => &mut self.sunken,
            ColorRole::Panel => &mut self.panel,
            ColorRole::Raised => &mut self.raised,
            ColorRole::Overlay => &mut self.overlay,
            ColorRole::Text => &mut self.text,
            ColorRole::TextSecondary => &mut self.text_secondary,
            ColorRole::TextTertiary => &mut self.text_tertiary,
            ColorRole::Border => &mut self.border,
            ColorRole::BorderSubtle => &mut self.border_subtle,
            ColorRole::Hover => &mut self.hover,
            ColorRole::Selected => &mut self.selected,
            ColorRole::Success => &mut self.success,
            ColorRole::Warning => &mut self.warning,
            ColorRole::Danger => &mut self.danger,
            ColorRole::Info => &mut self.info,
        };
        *slot = normalized;
    }

    /// Normalizes every stored hex string and drops invalid values.
    pub fn normalize(&mut self) {
        for role in ColorRole::ALL {
            let normalized = self.get(role).and_then(normalize_hex);
            self.set(role, normalized.as_deref());
        }
        normalize_slots(self.extra_slots());
    }

    /// The colors the theme editor has no row for.
    fn extra_slots(&mut self) -> impl Iterator<Item = &mut Option<String>> {
        [&mut self.cursor, &mut self.selection, &mut self.line_number]
            .into_iter()
            .chain(self.git.slots())
            .chain(self.syntax.slots())
    }

    /// Returns whether no color overrides are set.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Returns how many colors are currently set.
    pub fn count(&self) -> usize {
        let roles = ColorRole::ALL
            .iter()
            .filter(|role| self.get(**role).is_some())
            .count();
        let extra = self
            .clone()
            .extra_slots()
            .filter(|slot| slot.is_some())
            .count();
        roles + extra
    }

    /// These colors, and `base`'s wherever none is set here.
    pub fn over(mut self, mut base: Self) -> Self {
        for role in ColorRole::ALL {
            if self.get(role).is_none() {
                self.set(role, base.get(role));
            }
        }
        for (own, below) in self.extra_slots().zip(base.extra_slots()) {
            if own.is_none() {
                *own = below.take();
            }
        }
        self.card_glass = self.card_glass.or(base.card_glass);
        self.diff_wash = self.diff_wash.or(base.diff_wash);
        self
    }

    /// Which appearance the window color belongs to, when one is set.
    pub fn appearance(&self) -> Option<Appearance> {
        let hex = self.window.as_deref()?.strip_prefix('#')?;
        let channel = |at: usize| {
            let digits = hex.get(at..at + 2)?;
            u8::from_str_radix(digits, 16).ok().map(f32::from)
        };
        let light = 0.2126 * channel(0)? + 0.7152 * channel(2)? + 0.0722 * channel(4)?;
        Some(if light > 127.5 {
            Appearance::Light
        } else {
            Appearance::Dark
        })
    }

    /// Clears all color overrides.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Validates and canonicalizes a hex color (`#rgb`, `#rgba`, `#rrggbb`, or
/// `#rrggbbaa`, with optional leading `#`) to lowercase `#rrggbb` or `#rrggbbaa`.
pub fn normalize_hex(input: &str) -> Option<String> {
    let raw = input.trim().strip_prefix('#').unwrap_or(input.trim());
    if !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    match lower.len() {
        3 => {
            let mut chars = lower.chars();
            let (r, g, b) = (chars.next()?, chars.next()?, chars.next()?);
            Some(format!("#{r}{r}{g}{g}{b}{b}"))
        }
        4 => {
            let mut chars = lower.chars();
            let (r, g, b, a) = (chars.next()?, chars.next()?, chars.next()?, chars.next()?);
            Some(format!("#{r}{r}{g}{g}{b}{b}{a}{a}"))
        }
        6 | 8 => Some(format!("#{lower}")),
        _ => None,
    }
}

/// A theme the user created and named: a concrete appearance (dark or
/// light) plus the color overrides that go with it. Stored in
/// `settings.json` next to the built-in palettes, so a theme the user makes
/// by starting from Dark, a preset or another of their themes survives
/// restarts. While a user theme is the active one, editing a color edits
/// the theme itself (see [`Settings::edit_color`](crate::Settings::edit_color)).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserTheme {
    /// Stable id, generated when the theme is created. Never reused.
    pub id: String,
    /// The name the user gave it, unique among the user's themes.
    pub name: String,
    /// Dark or light. A user theme is a concrete snapshot, so it never
    /// follows the system; normalization turns `System` into `Dark`.
    pub appearance: ThemePref,
    /// The theme's color overrides over its appearance's built-in palette.
    pub colors: CustomThemeColors,
}

/// The name given to a new theme when the user left the name empty.
pub const DEFAULT_THEME_NAME: &str = "My theme";

pub(crate) fn unique_theme_name(
    themes: &[UserTheme],
    wanted: &str,
    excluding: Option<&str>,
) -> String {
    let base = {
        let trimmed = wanted.trim();
        if trimmed.is_empty() {
            DEFAULT_THEME_NAME.to_owned()
        } else {
            trimmed.to_owned()
        }
    };
    let taken = |name: &str| {
        themes
            .iter()
            .any(|theme| Some(theme.id.as_str()) != excluding && theme.name == name)
    };
    if !taken(&base) {
        return base;
    }
    let mut n = 2;
    loop {
        let candidate = format!("{base} {n}");
        if !taken(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

pub(crate) fn next_theme_id(themes: &[UserTheme]) -> String {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut n = seed;
    loop {
        let candidate = format!("theme-{n:x}");
        if !themes.iter().any(|theme| theme.id == candidate) {
            return candidate;
        }
        n += 1;
    }
}
