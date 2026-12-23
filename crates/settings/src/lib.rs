//! User settings, kept in `settings.json` in the config folder.
//!
//! The file is written atomically and loaded with defaults for anything
//! missing, so a hand-edited or older file still opens. Values are clamped
//! into their allowed ranges on load. A corrupt file is moved aside as
//! `settings.json.bak`; a file saved by a newer version is left untouched and
//! the store that loaded it must not overwrite it.

mod code_theme;
mod options;
mod provider;
#[cfg(test)]
mod tests;
mod theme;

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use persist::{LoadProblem, store};

pub use self::code_theme::*;
use self::options::sidebar_gap;
pub use self::options::*;
pub use self::provider::*;
pub use self::theme::*;
use self::theme::{next_theme_id, unique_theme_name};

/// The version written into [`Settings`]. Bump when the format changes in a
/// way older data can't be read as.
pub const SETTINGS_VERSION: u32 = 1;

/// The settings file's name in the config folder.
pub const SETTINGS_FILE: &str = "settings.json";

/// How many accent colors the settings offer.
pub const ACCENT_COUNT: u8 = 6;

/// The smallest and largest window opacity, in percent.
pub const OPACITY_RANGE: std::ops::RangeInclusive<u8> = 45..=100;

/// The smallest and largest interface and code font sizes, in points.
pub const FONT_SIZE_RANGE: std::ops::RangeInclusive<u8> = 10..=20;

/// The font family offered first for interface text.
pub const DEFAULT_UI_FONT: &str = "Inter";

/// The font family offered first for code.
pub const DEFAULT_CODE_FONT: &str = "JetBrains Mono";

/// Everything the user can set, as stored in `settings.json`.
///
/// Fields missing from an older file take their [`Default`] values, and
/// [`Settings::normalize`] clamps them into range.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// [`SETTINGS_VERSION`] when written.
    pub version: u32,
    /// Dark, light or follow the system.
    pub theme: ThemePref,
    /// Index into the accent colors ([`ACCENT_COUNT`] choices).
    pub accent: u8,
    /// Window tint opacity, in percent ([`OPACITY_RANGE`]).
    pub opacity: u8,
    /// What is behind the window's glass.
    pub backdrop: BackdropPref,
    /// Which side the sidebar sits on.
    pub sidebar_side: SidebarSide,
    /// Row and spacing density.
    pub density: Density,
    /// The gap between the sidebar and the content.
    #[serde(default, deserialize_with = "sidebar_gap")]
    pub card_gap: SidebarGap,
    /// When tabs show their close button.
    pub tab_close: TabClose,
    /// Whether the status bar is shown.
    pub status_bar: bool,
    /// Interface font family.
    pub ui_font: String,
    /// Interface font size, in points ([`FONT_SIZE_RANGE`]).
    pub ui_font_size: u8,
    /// Code font family.
    pub code_font: String,
    /// Code font size, in points ([`FONT_SIZE_RANGE`]).
    pub code_font_size: u8,
    /// Code line height.
    pub line_height: LineHeight,
    /// Whether code uses font ligatures.
    pub ligatures: bool,
    /// Collapse interface animation to near-instant (or freeze loops).
    #[serde(default)]
    pub reduce_motion: bool,
    /// Reopen the last project on launch.
    pub reopen_last: bool,
    /// Restore open tabs, splits and expanded folders.
    pub restore_tabs: bool,
    /// Show what is left of each usage limit instead of what has been used.
    pub invert_usage: bool,
    /// Per-provider switches, usage permission and default model.
    pub providers: ProviderPreferences,
    /// Optional user-defined UI color overrides.
    pub custom_colors: CustomThemeColors,
    /// Themes the user created and named, in creation order.
    #[serde(default)]
    pub themes: Vec<UserTheme>,
    /// The active user theme's id, or `None` when a built-in palette (or an
    /// unsaved set of custom colors) is on show. While set,
    /// [`Settings::normalize`] keeps `theme` and `custom_colors` in step
    /// with that theme, so the theme is what is actually saved.
    #[serde(default)]
    pub active_theme: Option<String>,
    /// How often git remotes are fetched on a timer.
    #[serde(default)]
    pub auto_fetch: AutoFetchPref,
    /// Ask before discarding uncommitted changes (source control and diff
    /// line discards). Off discards at once.
    #[serde(default = "yes")]
    pub confirm_discard: bool,
    /// The sidebar's width in pixels ([`SIDEBAR_WIDTH_RANGE`]). No field
    /// default: the container default supplies [`DEFAULT_SIDEBAR_WIDTH`]
    /// for files written before the setting existed.
    pub sidebar_width: u16,
    /// Whether the sidebar can be dragged wider or narrower. Off keeps it
    /// at [`Settings::sidebar_width`] with no drag handle.
    #[serde(default)]
    pub sidebar_resizable: bool,
    /// Show `target` and `node_modules` in the explorer. `.git` stays
    /// hidden either way.
    #[serde(default)]
    pub show_build_folders: bool,
    /// How each explorer folder orders its entries.
    #[serde(default)]
    pub explorer_sort: ExplorerSort,
    /// Whether opening a file takes one click or two.
    #[serde(default)]
    pub open_click: OpenClick,
    /// Whether new file tabs show the caret line's blame. A workspace's
    /// saved layout, when it has one, still wins for that workspace.
    #[serde(default = "yes")]
    pub inline_blame_default: bool,
    /// New diff tabs start side by side rather than inline, unless a
    /// workspace's saved layout says otherwise.
    #[serde(default)]
    pub diff_side_by_side: bool,
    /// New diff tabs wrap long lines, unless a workspace's saved layout
    /// says otherwise.
    #[serde(default)]
    pub diff_wrap: bool,
    /// What every new chat starts on. `None` leaves it to the provider.
    #[serde(default)]
    pub default_chat: Option<DefaultChat>,
    /// A message sent while the agent works goes to it at once. Off, it waits
    /// until the agent is done.
    #[serde(default = "yes")]
    pub steer_agents: bool,
    /// When a long chat moves to another agent, the one it leaves writes a
    /// summary for the next. Off, the next gets the newest messages alone.
    #[serde(default = "yes")]
    pub summarize_switches: bool,
    /// Whether the rail shows the design-system button.
    #[serde(default)]
    pub show_design_system: bool,
    /// The program new terminals run. Empty for the user's own shell.
    #[serde(default)]
    pub terminal_shell: String,
    /// The installed font terminals take the icons of shell prompts from.
    /// Empty for the one openAE ships.
    #[serde(default)]
    pub terminal_icon_font: String,
    /// How many lines new terminals keep above their screen.
    #[serde(default)]
    pub terminal_scrollback: Scrollback,
    /// Agents may read the user's terminals, and ask to type in them. They
    /// can always use the ones they open.
    #[serde(default)]
    pub agents_use_terminals: bool,
    /// Agents may use the browser tabs the user opens. They can always use
    /// the ones they open.
    #[serde(default)]
    pub agents_use_browser: bool,
    /// Ask npm for newer versions of the agents, at launch and once a day.
    /// On unless turned off.
    #[serde(default = "yes")]
    pub check_agent_updates: bool,
}

fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            theme: ThemePref::Dark,
            accent: 0,
            opacity: 70,
            backdrop: BackdropPref::Acrylic,
            sidebar_side: SidebarSide::Left,
            density: Density::Default,
            card_gap: SidebarGap::Medium,
            tab_close: TabClose::OnHover,
            status_bar: true,
            ui_font: DEFAULT_UI_FONT.to_owned(),
            ui_font_size: 13,
            code_font: DEFAULT_CODE_FONT.to_owned(),
            code_font_size: 13,
            line_height: LineHeight::Normal,
            ligatures: true,
            reduce_motion: false,
            reopen_last: true,
            restore_tabs: true,
            invert_usage: false,
            providers: ProviderPreferences::default(),
            custom_colors: CustomThemeColors::default(),
            themes: Vec::new(),
            active_theme: None,
            auto_fetch: AutoFetchPref::default(),
            confirm_discard: true,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            sidebar_resizable: false,
            show_build_folders: false,
            explorer_sort: ExplorerSort::default(),
            open_click: OpenClick::default(),
            inline_blame_default: true,
            diff_side_by_side: false,
            diff_wrap: false,
            default_chat: None,
            steer_agents: true,
            summarize_switches: true,
            show_design_system: false,
            terminal_shell: String::new(),
            terminal_icon_font: String::new(),
            terminal_scrollback: Scrollback::default(),
            agents_use_terminals: false,
            agents_use_browser: false,
            check_agent_updates: true,
        }
    }
}

impl Settings {
    /// Puts every value into its allowed range and stamps the current version.
    pub fn normalize(&mut self) {
        self.version = SETTINGS_VERSION;
        if self.accent >= ACCENT_COUNT {
            self.accent %= ACCENT_COUNT;
        }
        self.opacity = self
            .opacity
            .clamp(*OPACITY_RANGE.start(), *OPACITY_RANGE.end());
        self.ui_font_size = self
            .ui_font_size
            .clamp(*FONT_SIZE_RANGE.start(), *FONT_SIZE_RANGE.end());
        self.code_font_size = self
            .code_font_size
            .clamp(*FONT_SIZE_RANGE.start(), *FONT_SIZE_RANGE.end());
        self.sidebar_width = self
            .sidebar_width
            .clamp(*SIDEBAR_WIDTH_RANGE.start(), *SIDEBAR_WIDTH_RANGE.end());
        if self.ui_font.trim().is_empty() {
            self.ui_font = DEFAULT_UI_FONT.to_owned();
        }
        if self.code_font.trim().is_empty() {
            self.code_font = DEFAULT_CODE_FONT.to_owned();
        }
        // Keep the map to real overrides: an incomplete model choice clears
        // and an entry that matches the defaults is dropped.
        let defaults = ProviderPreference::default();
        self.providers.0.retain(|id, preference| {
            if id.trim().is_empty() {
                return false;
            }
            if preference.model.as_ref().is_some_and(|model| {
                model.provider_id.trim().is_empty() || model.model_id.trim().is_empty()
            }) {
                preference.model = None;
            }
            preference.pinned_models.retain(model_is_complete);
            preference.disabled_models.retain(model_is_complete);
            if preference
                .model
                .as_ref()
                .is_some_and(|model| preference.disabled_models.contains(model))
            {
                preference.model = None;
            }
            *preference != defaults
        });
        // A default that names nothing, or a model since switched off, is
        // no default.
        let providers = &self.providers;
        if self.default_chat.as_ref().is_some_and(|default| {
            default.provider.trim().is_empty()
                || !model_is_complete(&default.model)
                || providers
                    .get(&default.provider)
                    .disabled_models
                    .contains(&default.model)
        }) {
            self.default_chat = None;
        }
        self.custom_colors.normalize();
        // Keep only usable user themes: a nameless or id-less entry is
        // dropped, a repeated id keeps its first entry, and `System` is
        // not a concrete appearance a snapshot can wear.
        let mut seen_ids = BTreeSet::new();
        self.themes.retain_mut(|theme| {
            theme.name = theme.name.trim().to_owned();
            theme.id = theme.id.trim().to_owned();
            theme.colors.normalize();
            if theme.appearance == ThemePref::System {
                theme.appearance = ThemePref::Dark;
            }
            !theme.name.is_empty() && !theme.id.is_empty() && seen_ids.insert(theme.id.clone())
        });
        if self
            .active_theme
            .as_ref()
            .is_some_and(|id| !self.themes.iter().any(|theme| &theme.id == id))
        {
            self.active_theme = None;
        }
        self.sync_active_theme();
    }

    /// The user theme named `id`, if there is one.
    pub fn theme_by_id(&self, id: &str) -> Option<&UserTheme> {
        self.themes.iter().find(|theme| theme.id == id)
    }

    /// The active user theme, if the app is wearing one.
    pub fn active_user_theme(&self) -> Option<&UserTheme> {
        self.active_theme
            .as_deref()
            .and_then(|id| self.theme_by_id(id))
    }

    /// Copies the active theme's appearance and colors onto the working
    /// fields the runtime reads. No-op without an active theme.
    fn sync_active_theme(&mut self) {
        if let Some(theme) = self.active_user_theme().cloned() {
            self.theme = theme.appearance;
            self.custom_colors = theme.colors;
        }
    }

    /// Creates a theme from `appearance` and `colors`, makes it active and
    /// returns its new id. The name is trimmed, defaulted when empty and
    /// made unique with a number suffix when taken.
    pub fn create_theme(
        &mut self,
        name: &str,
        appearance: ThemePref,
        colors: CustomThemeColors,
    ) -> String {
        let name = unique_theme_name(&self.themes, name, None);
        let id = next_theme_id(&self.themes);
        self.themes.push(UserTheme {
            id: id.clone(),
            name,
            appearance,
            colors,
        });
        self.active_theme = Some(id.clone());
        self.sync_active_theme();
        id
    }

    /// Makes the theme `id` the active one, copying its colors onto the
    /// working fields. Returns whether there was such a theme.
    pub fn activate_theme(&mut self, id: &str) -> bool {
        if self.theme_by_id(id).is_none() {
            return false;
        }
        self.active_theme = Some(id.to_owned());
        self.sync_active_theme();
        true
    }

    /// Stops wearing a user theme without discarding the colors on show:
    /// they become unsaved custom colors.
    pub fn detach_theme(&mut self) {
        self.active_theme = None;
    }

    /// Copies the theme `id` under a new name and makes the copy active.
    /// Returns the copy's id, or `None` when there was no such theme.
    pub fn duplicate_theme(&mut self, id: &str, name: &str) -> Option<String> {
        let theme = self.theme_by_id(id)?.clone();
        Some(self.create_theme(name, theme.appearance, theme.colors))
    }

    /// Renames the theme `id`, keeping names unique. Returns whether there
    /// was such a theme.
    pub fn rename_theme(&mut self, id: &str, name: &str) -> bool {
        if self.theme_by_id(id).is_none() {
            return false;
        }
        let unique = unique_theme_name(&self.themes, name, Some(id));
        if let Some(theme) = self.themes.iter_mut().find(|theme| theme.id == id) {
            theme.name = unique;
        }
        true
    }

    /// Deletes the theme `id`. Deleting the active theme leaves its colors
    /// on show as unsaved custom colors. Returns whether there was such a
    /// theme.
    pub fn delete_theme(&mut self, id: &str) -> bool {
        let before = self.themes.len();
        self.themes.retain(|theme| theme.id != id);
        if self.active_theme.as_deref() == Some(id) {
            self.active_theme = None;
        }
        self.themes.len() != before
    }

    /// Sets or clears one color role: on the active user theme when there
    /// is one (so the theme itself changes), otherwise on the unsaved
    /// custom colors.
    pub fn edit_color(&mut self, role: ColorRole, value: Option<&str>) {
        if let Some(id) = self.active_theme.clone()
            && let Some(theme) = self.themes.iter_mut().find(|theme| theme.id == id)
        {
            theme.colors.set(role, value);
        } else {
            self.custom_colors.set(role, value);
        }
        self.sync_active_theme();
    }

    /// Clears every custom color: the active theme's, or the unsaved ones.
    pub fn clear_custom_colors(&mut self) {
        if let Some(id) = self.active_theme.clone()
            && let Some(theme) = self.themes.iter_mut().find(|theme| theme.id == id)
        {
            theme.colors.clear();
        } else {
            self.custom_colors.clear();
        }
        self.sync_active_theme();
    }

    /// Changes one provider's preference, creating its entry when needed.
    pub fn update_provider(&mut self, id: &str, change: impl FnOnce(&mut ProviderPreference)) {
        let preference = self.providers.preference_mut(id);
        change(preference);
        if *preference == ProviderPreference::default() {
            self.providers.0.remove(id);
        }
    }
}

fn model_is_complete(model: &ProviderModelPreference) -> bool {
    !model.provider_id.trim().is_empty() && !model.model_id.trim().is_empty()
}

/// Reads settings at `path`. A missing file gives defaults with no problem.
/// A corrupt file is moved aside to `<path>.bak` and defaults are returned.
/// A file from a newer openAE is left where it is, with
/// [`LoadProblem::UnknownVersion`].
pub fn load(path: &Path) -> (Settings, Option<LoadProblem>) {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return (Settings::default(), None),
        Err(err) => {
            store::set_aside(path);
            return (
                Settings::default(),
                Some(LoadProblem::Corrupt(err.to_string())),
            );
        }
    };
    let mut problem = None;
    let mut settings: Settings = match serde_json::from_str(&text) {
        Ok(settings) => settings,
        Err(err) => {
            if let Some((settings, refused)) = salvage(&text) {
                // The next save drops what wasn't understood: keep it.
                let _ = fs::copy(path, store::backup_path(path));
                problem = Some(LoadProblem::Partial(refused));
                settings
            } else {
                store::set_aside(path);
                return (
                    Settings::default(),
                    Some(LoadProblem::Corrupt(err.to_string())),
                );
            }
        }
    };
    if settings.version > SETTINGS_VERSION {
        // Don't overwrite what a newer version wrote; start from defaults.
        let mut defaults = Settings::default();
        defaults.normalize();
        return (
            defaults,
            Some(LoadProblem::UnknownVersion(settings.version)),
        );
    }
    settings.normalize();
    (settings, problem)
}

/// The settings in `text` that can be used, and the names of those that
/// can't; `None` when it isn't a JSON object at all.
fn salvage(text: &str) -> Option<(Settings, Vec<String>)> {
    let Ok(serde_json::Value::Object(fields)) = serde_json::from_str(text) else {
        return None;
    };
    let mut kept = serde_json::Map::new();
    let mut settings = Settings::default();
    let mut refused = Vec::new();
    for (name, value) in fields {
        kept.insert(name.clone(), value);
        match serde_json::from_value(serde_json::Value::Object(kept.clone())) {
            Ok(read) => settings = read,
            Err(_) => {
                kept.remove(&name);
                refused.push(name);
            }
        }
    }
    Some((settings, refused))
}

/// Writes `settings` to `path` atomically.
pub fn save(path: &Path, settings: &Settings) -> io::Result<()> {
    store::write_atomic(path, settings)
}
