//! The typefaces: Inter, JetBrains Mono and the terminal's icons, bundled
//! with openAE, and the families installed on the machine.
//!
//! The settings offer only families that can actually be drawn: the bundled
//! ones and the machine's own fonts. A family saved in settings that is no
//! longer installed resolves to a font that is there, so text never falls
//! back to whatever the platform picks.

use std::borrow::Cow;
use std::sync::OnceLock;

use gpui_kit::App;

/// The interface font openAE ships. Its family name is also its asset name.
pub const DEFAULT_UI_FONT: &str = "Inter";

/// The code font openAE ships.
pub const DEFAULT_CODE_FONT: &str = "JetBrains Mono";

/// The font with the icons of shell prompts openAE ships. It has no letters,
/// so it is not offered for text.
pub const DEFAULT_ICON_FONT: &str = "Symbols Nerd Font Mono";

/// The bundled files: Inter from regular to bold, then JetBrains Mono in
/// regular and bold, upright and italic, then the icons.
const BUNDLED: [&[u8]; 9] = [
    include_bytes!("../../assets/fonts/Inter-400.ttf"),
    include_bytes!("../../assets/fonts/Inter-500.ttf"),
    include_bytes!("../../assets/fonts/Inter-600.ttf"),
    include_bytes!("../../assets/fonts/Inter-700.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMono-Italic.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMono-Bold.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMono-BoldItalic.ttf"),
    include_bytes!("../../assets/fonts/SymbolsNerdFontMono-Regular.ttf"),
];

/// Shown in the dropdowns before the real list is known (headless tests).
const FALLBACK: &[&str] = &[
    DEFAULT_UI_FONT,
    DEFAULT_CODE_FONT,
    "Cascadia Mono",
    "Cascadia Code",
    "Consolas",
    "Segoe UI",
];

/// Monospaced fonts to try, in order, when the chosen code font is missing.
const MONO_FALLBACKS: &[&str] = &[
    DEFAULT_CODE_FONT,
    "Cascadia Mono",
    "Cascadia Code",
    "Consolas",
    "Courier New",
];

static FAMILIES: OnceLock<Vec<&'static str>> = OnceLock::new();

/// Loads the bundled fonts and remembers every family the text system can
/// draw. Call once, before the first window opens.
pub fn install(cx: &App) {
    let fonts: Vec<Cow<'static, [u8]>> = BUNDLED.iter().map(|data| Cow::Borrowed(*data)).collect();
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        host::log::error("ui", format_args!("couldn't load the bundled fonts: {err}"));
    }
    let mut names = cx.text_system().all_font_names();
    names.sort_by_key(|name| name.to_ascii_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    let mut families: Vec<&'static str> = Vec::with_capacity(names.len() + 2);
    let bundled = [DEFAULT_UI_FONT, DEFAULT_CODE_FONT];
    families.extend(bundled);
    for name in names {
        let known = bundled.iter().chain([&DEFAULT_ICON_FONT]);
        if !known
            .into_iter()
            .any(|font| name.eq_ignore_ascii_case(font))
        {
            families.push(Box::leak(name.into_boxed_str()));
        }
    }
    let _ = FAMILIES.set(families);
}

/// Every family the app can draw: the bundled ones first, then the machine's
/// installed fonts in alphabetical order.
pub fn all() -> &'static [&'static str] {
    match FAMILIES.get() {
        Some(families) if !families.is_empty() => families,
        _ => FALLBACK,
    }
}

/// Whether `family` is one of [`all`].
pub fn available(family: &str) -> bool {
    find(family).is_some()
}

fn find(family: &str) -> Option<&'static str> {
    all()
        .iter()
        .copied()
        .find(|name| name.eq_ignore_ascii_case(family.trim()))
}

/// The interface family to draw with: the chosen one when installed, else
/// the bundled Inter.
pub fn ui() -> &'static str {
    let chosen = crate::ui::runtime::with(|runtime| runtime.ui_font.clone());
    find(&chosen).unwrap_or(DEFAULT_UI_FONT)
}

/// The code family to draw with: the chosen one when installed, else the
/// bundled JetBrains Mono.
pub fn code() -> &'static str {
    let chosen = crate::ui::runtime::with(|runtime| runtime.code_font.clone());
    resolve_code(&chosen)
}

/// `name` when installed, else the first of [`MONO_FALLBACKS`] that is.
pub fn resolve_code(name: &str) -> &'static str {
    if let Some(found) = find(name) {
        return found;
    }
    if let Some(found) = MONO_FALLBACKS.iter().find_map(|name| find(name)) {
        return found;
    }
    all()
        .iter()
        .copied()
        .find(|name| is_mono(name))
        .unwrap_or("Courier New")
}

/// The font terminals take the icons of shell prompts from: the chosen one
/// when installed, else the bundled one.
pub fn icons() -> &'static str {
    let chosen = crate::ui::runtime::with(|runtime| runtime.icon_font.clone());
    find(&chosen)
        .filter(|name| has_icons(name))
        .unwrap_or(DEFAULT_ICON_FONT)
}

/// The installed "Nerd Fonts": those with nothing but icons first.
pub fn installed_icons() -> Vec<&'static str> {
    let mut fonts: Vec<_> = all()
        .iter()
        .copied()
        .filter(|name| has_icons(name))
        .collect();
    fonts.sort_by_key(|name| !name.starts_with("Symbols"));
    fonts
}

/// Whether a family is one of the "Nerd Fonts", which carry the icons. Those
/// with icons of any width ("Propo") don't fit a terminal's cells.
fn has_icons(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["nerd font", "nerd font mono", " nf", " nfm"]
        .iter()
        .any(|ending| name.ends_with(ending))
}

/// The interface fonts a dropdown offers, with the current choice first when
/// it is not installed any more.
pub fn ui_choices(current: &str) -> Vec<&'static str> {
    with_current(all(), current)
}

/// The code fonts a dropdown offers: the installed monospaced ones, with the
/// current choice first when it is not installed any more.
pub fn code_choices(current: &str) -> Vec<&'static str> {
    let mono: Vec<&'static str> = all().iter().copied().filter(|name| is_mono(name)).collect();
    let list: &'static [&'static str] = if mono.is_empty() {
        all()
    } else {
        Box::leak(mono.into_boxed_slice())
    };
    with_current(list, current)
}

/// `list` with `current` in front when `list` does not already hold it.
fn with_current(list: &'static [&'static str], current: &str) -> Vec<&'static str> {
    let mut choices: Vec<&'static str> = Vec::with_capacity(list.len() + 1);
    let current = current.trim();
    if !current.is_empty() && !available(current) {
        choices.push(Box::leak(current.to_owned().into_boxed_str()));
    }
    choices.extend_from_slice(list);
    choices
}

/// Whether a family name looks monospaced.
fn is_mono(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "mono",
        "code",
        "consol",
        "courier",
        "terminal",
        "fixed",
        "hack",
        "iosevka",
        "inconsolata",
        "menlo",
        "monaco",
        "cascadia",
        "typewriter",
    ]
    .iter()
    .any(|hint| name.contains(hint))
}
