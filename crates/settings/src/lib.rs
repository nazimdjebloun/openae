//! User settings, kept in `settings.json` in the config folder.
//!
//! The file is written atomically and loaded with defaults for anything
//! missing, so a hand-edited or older file still opens. Values are clamped
//! into their allowed ranges on load. A corrupt file is moved aside as
//! `settings.json.bak`; a file saved by a newer version is left untouched and
//! the store that loaded it must not overwrite it.

mod code_theme;
mod options;
mod presets;
mod provider;
#[cfg(test)]
mod tests;
mod theme;

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use persist::{LoadProblem, store};

pub use self::code_theme::*;
use self::options::sidebar_gap;
pub use self::options::*;
pub use self::presets::*;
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

/// A usage limit the chats don't warn of for now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiddenLimit {
    /// The provider's id.
    pub provider: String,
    /// The limit, as its warning names it.
    pub limit: String,
    /// When it starts over, as a Unix timestamp in seconds.
    pub until: i64,
}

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
    /// Which side the icon rail sits on.
    #[serde(default)]
    pub rail_side: RailSide,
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
    /// Blur account emails in Settings until one is clicked to show it.
    #[serde(default = "yes")]
    pub hide_emails: bool,
    /// Per-provider switches, usage permission and default model.
    pub providers: ProviderPreferences,
    /// The built-in theme worn, by [`Preset::id`]; `None` for the default.
    #[serde(default)]
    pub preset: Option<String>,
    /// The user's unsaved changes to the built-in theme's dark half.
    pub custom_colors: CustomThemeColors,
    /// The same for its light half. Colors picked for one don't read on the
    /// other, so the two are never mixed.
    #[serde(default)]
    pub custom_colors_light: CustomThemeColors,
    /// Whether the file already keeps the two apart. An older one has a
    /// single set of custom colors, with a built-in theme's copied into it.
    #[serde(default)]
    pub paired_themes: bool,
    /// Themes the user created and named, in creation order.
    #[serde(default)]
    pub themes: Vec<UserTheme>,
    /// The active user theme's id, or `None` when a built-in theme is on
    /// show. While set, [`Settings::normalize`] keeps `theme` in step with
    /// that theme's appearance.
    #[serde(default)]
    pub active_theme: Option<String>,
    /// How often git remotes are fetched on a timer.
    #[serde(default)]
    pub auto_fetch: AutoFetchPref,
    /// Ask before discarding uncommitted changes (source control and diff
    /// line discards). Off discards at once.
    #[serde(default = "yes")]
    pub confirm_discard: bool,
    /// The sidebar's width in pixels ([`SIDEBAR_WIDTH_RANGE`]), in projects
    /// where it wasn't dragged to another. No field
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
    /// Show what `.gitignore` leaves out in the explorer, in a quieter color.
    #[serde(default = "yes")]
    pub show_ignored: bool,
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
    /// The steps an agent took start unfolded in the chat. Off, each group of
    /// them is one line until it is clicked.
    #[serde(default)]
    pub unfold_steps: bool,
    /// Long lines in chat code blocks wrap to the card width. Off, they stay
    /// on one line with a horizontal scrollbar.
    #[serde(default = "yes")]
    pub wrap_code_blocks: bool,
    /// Long cells in chat tables wrap to the card width. Off, rows stay on one
    /// line with a horizontal scrollbar.
    #[serde(default = "yes")]
    pub wrap_tables: bool,
    /// A chat says when a usage limit is nearly used up. One that is used up
    /// is always said.
    #[serde(default = "yes")]
    pub warn_limits: bool,
    /// The limits the user took that line away for, until they start over.
    #[serde(default)]
    pub hidden_limits: Vec<HiddenLimit>,
    /// The titles of openAE's chats start with its name in the agents' own
    /// lists. Off, openAE names nothing there.
    #[serde(default = "yes")]
    pub mark_chats: bool,
    /// Where the `openAE-worktrees` folder is that new worktrees go in. Empty
    /// for the user's home folder.
    #[serde(default)]
    pub worktree_folder: String,
    /// Where it was before. There may be worktrees left.
    #[serde(default)]
    pub former_worktree_folders: Vec<String>,
    /// Which sessions the chat list shows.
    #[serde(default)]
    pub session_filter: SessionFilter,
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
            rail_side: RailSide::Match,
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
            hide_emails: true,
            providers: ProviderPreferences::default(),
            preset: None,
            custom_colors: CustomThemeColors::default(),
            custom_colors_light: CustomThemeColors::default(),
            paired_themes: true,
            themes: Vec::new(),
            active_theme: None,
            auto_fetch: AutoFetchPref::default(),
            confirm_discard: true,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            sidebar_resizable: false,
            show_build_folders: false,
            show_ignored: true,
            explorer_sort: ExplorerSort::default(),
            open_click: OpenClick::default(),
            inline_blame_default: true,
            diff_side_by_side: false,
            diff_wrap: false,
            default_chat: None,
            steer_agents: true,
            summarize_switches: true,
            unfold_steps: false,
            wrap_code_blocks: true,
            wrap_tables: true,
            warn_limits: true,
            hidden_limits: Vec::new(),
            mark_chats: true,
            worktree_folder: String::new(),
            former_worktree_folders: Vec::new(),
            session_filter: SessionFilter::default(),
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
    /// The folder the user wants worktrees in, if they chose one.
    pub fn chosen_worktree_folder(&self) -> Option<PathBuf> {
        let chosen = self.worktree_folder.trim();
        (!chosen.is_empty()).then(|| PathBuf::from(chosen))
    }

    /// Has new worktrees go in `folder`, and remembers the one before.
    pub fn choose_worktree_folder(&mut self, folder: String) {
        let before = std::mem::replace(&mut self.worktree_folder, folder);
        let former = &mut self.former_worktree_folders;
        if !before.trim().is_empty() && !former.contains(&before) {
            former.push(before);
        }
        former.retain(|former| *former != self.worktree_folder);
    }

    /// Says no more of `hidden` until it starts over, and forgets the ones
    /// that did by `now`.
    pub fn hide_limit(&mut self, hidden: HiddenLimit, now: i64) {
        self.hidden_limits.retain(|other| {
            other.until > now
                && (&other.provider, &other.limit) != (&hidden.provider, &hidden.limit)
        });
        self.hidden_limits.push(hidden);
    }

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
        // A default that names nothing is no default. One that can't be used
        // right now stays: it counts again once it can.
        if self.default_chat.as_ref().is_some_and(|default| {
            default.provider.trim().is_empty() || !model_is_complete(&default.model)
        }) {
            self.default_chat = None;
        }
        self.custom_colors.normalize();
        self.custom_colors_light.normalize();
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
        if !self.paired_themes {
            self.pair_themes();
        }
        self.preset = self
            .preset
            .take()
            .filter(|id| Preset::by_id(id).is_some_and(|preset| !preset.is_default()));
        self.sync_active_theme();
    }

    /// Reads what a file from before themes had two halves meant: which
    /// built-in theme its colors were, and which half the rest belong to.
    fn pair_themes(&mut self) {
        self.paired_themes = true;
        let colors = std::mem::take(&mut self.custom_colors);
        if self.active_theme.is_some() {
            // A copy of the active theme's.
            return;
        }
        if let Some((preset, edits)) = Preset::from_loose_colors(&colors) {
            self.preset = Some(preset.id.to_owned());
            self.custom_colors = edits;
            return;
        }
        match (colors.appearance(), self.theme) {
            (Some(Appearance::Light), _) | (None, ThemePref::Light) => {
                self.custom_colors_light = colors;
            }
            (Some(Appearance::Dark), _) | (None, ThemePref::Dark) => self.custom_colors = colors,
            (None, ThemePref::System) => {
                self.custom_colors_light = colors.clone();
                self.custom_colors = colors;
            }
        }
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

    /// Takes on the active theme's appearance. No-op without an active theme.
    fn sync_active_theme(&mut self) {
        if let Some(appearance) = self.active_user_theme().map(|theme| theme.appearance) {
            self.theme = appearance;
        }
    }

    /// The built-in theme worn while no user theme is.
    pub fn preset(&self) -> &'static Preset {
        self.preset
            .as_deref()
            .and_then(Preset::by_id)
            .unwrap_or_else(Preset::default_theme)
    }

    /// Wears a built-in theme, without what the user had changed on the last.
    /// Dark, light or system stays as it is.
    pub fn apply_preset(&mut self, preset: &Preset) {
        self.detach_theme();
        self.preset = (!preset.is_default()).then(|| preset.id.to_owned());
        self.custom_colors.clear();
        self.custom_colors_light.clear();
    }

    /// The built-in theme's colors for `appearance`, with the user's changes.
    pub fn preset_colors(&self, appearance: Appearance) -> CustomThemeColors {
        self.unsaved_colors(appearance)
            .clone()
            .over(self.preset().colors(appearance))
    }

    /// Every color on show in `appearance`.
    pub fn colors(&self, appearance: Appearance) -> CustomThemeColors {
        match self.active_user_theme() {
            Some(theme) => theme.colors.clone(),
            None => self.preset_colors(appearance),
        }
    }

    /// The colors the user set themselves: the active user theme's, or the
    /// changes made to the built-in one's half for `appearance`.
    pub fn edited_colors(&self, appearance: Appearance) -> &CustomThemeColors {
        match self.active_user_theme() {
            Some(theme) => &theme.colors,
            None => self.unsaved_colors(appearance),
        }
    }

    fn unsaved_colors(&self, appearance: Appearance) -> &CustomThemeColors {
        match appearance {
            Appearance::Dark => &self.custom_colors,
            Appearance::Light => &self.custom_colors_light,
        }
    }

    /// Where an edit made in `appearance` goes: see
    /// [`Settings::edited_colors`].
    fn editable_colors(&mut self, appearance: Appearance) -> &mut CustomThemeColors {
        if let Some(id) = &self.active_theme
            && let Some(at) = self.themes.iter().position(|theme| &theme.id == id)
        {
            return &mut self.themes[at].colors;
        }
        match appearance {
            Appearance::Dark => &mut self.custom_colors,
            Appearance::Light => &mut self.custom_colors_light,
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

    /// Makes the theme `id` the active one. Returns whether there was such a theme.
    pub fn activate_theme(&mut self, id: &str) -> bool {
        if self.theme_by_id(id).is_none() {
            return false;
        }
        self.active_theme = Some(id.to_owned());
        self.sync_active_theme();
        true
    }

    /// Stops wearing a user theme: the built-in one shows again. The theme
    /// stays saved.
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
        let Some(at) = self.themes.iter().position(|theme| theme.id == id) else {
            return false;
        };
        let theme = self.themes.remove(at);
        if self.active_theme.as_deref() == Some(id) {
            self.apply_preset(Preset::default_theme());
            match theme.appearance {
                ThemePref::Light => self.custom_colors_light = theme.colors,
                ThemePref::Dark | ThemePref::System => self.custom_colors = theme.colors,
            }
        }
        true
    }

    /// Sets or clears one color role: on the active user theme when there is
    /// one (so the theme itself changes), otherwise on the unsaved colors of
    /// `appearance`.
    pub fn edit_color(&mut self, role: ColorRole, value: Option<&str>, appearance: Appearance) {
        self.editable_colors(appearance).set(role, value);
    }

    /// Clears the colors [`Settings::edited_colors`] gives.
    pub fn clear_custom_colors(&mut self, appearance: Appearance) {
        self.editable_colors(appearance).clear();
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
