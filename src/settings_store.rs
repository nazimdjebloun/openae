//! The user's settings, kept in memory: one owner of `settings.json` for the
//! whole app, shared by the settings window and every workspace window.
//!
//! Changes reach memory at once and the ui re-renders; the file is written
//! in the background, coalescing changes that arrive while a write is
//! running. A file from a newer openAE is never overwritten: the store starts
//! from defaults and says so in [`SettingsStore::problem`]. The last write as
//! the app closes is done on the calling thread with
//! [`SettingsStore::flush_blocking`].

use std::path::PathBuf;

use gpui_kit::SharedString;
use gpui_kit::prelude::*;
use persist::LoadProblem;
use settings::{self, Settings};

use crate::background_write::{BackgroundWrite, WriteDriver};

/// Only the newest settings are ever written: a newer save supersedes any
/// older one still waiting.
fn newest_supersedes(_older: &Settings, _newer: &Settings) -> bool {
    true
}

pub struct SettingsStore {
    /// Where settings live; `None` keeps them in memory only.
    file: Option<PathBuf>,
    settings: Settings,
    /// Set when a newer openAE wrote the file: changes stay in memory and the
    /// file is left alone.
    locked: bool,
    launch_note: Option<SharedString>,
    writer: WriteDriver<Settings>,
    write_error: Option<SharedString>,
}

impl SettingsStore {
    /// Loads settings from `file` when one is given, or starts from defaults
    /// in memory.
    pub fn load(file: Option<PathBuf>) -> Self {
        let (settings, problem) = match &file {
            Some(path) => settings::load(path),
            None => (Settings::default(), None),
        };
        let locked = matches!(problem, Some(LoadProblem::UnknownVersion(_)));
        let launch_note = problem.and_then(|problem| {
            let file = file.as_ref()?;
            Some(match problem {
                LoadProblem::Corrupt(err) => format!(
                    "openAE started with default settings: the settings file couldn't be read ({err}). \
                     The old file was kept as {}.",
                    persist::backup_path(file).display()
                ),
                LoadProblem::Partial(names) => format!(
                    "Some settings couldn't be read and are back to their defaults: {}. The old \
                     file was kept as {}.",
                    names.join(", "),
                    persist::backup_path(file).display()
                ),
                LoadProblem::UnknownVersion(version) => format!(
                    "openAE started with default settings: a newer openAE saved the settings file \
                     (version {version}). The file was left untouched at {}.",
                    file.display()
                ),
            }
            .into())
        });
        let target = file.clone();
        let writer = WriteDriver::new(newest_supersedes, move |settings| match &target {
            Some(file) => settings::save(file, settings).map_err(|err| err.to_string()),
            None => Ok(()),
        });
        Self {
            file,
            settings,
            locked,
            launch_note,
            writer,
            write_error: None,
        }
    }

    /// Settings kept in memory only (tests).
    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::load(None)
    }

    /// The current settings.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Whether the file was written by a newer openAE and must not be touched.
    #[cfg(test)]
    pub fn locked(&self) -> bool {
        self.locked
    }

    /// What the user should know about saving or loading: the last write's
    /// failure, or launch starting from defaults.
    pub fn problem(&self) -> Option<SharedString> {
        self.write_error
            .clone()
            .or_else(|| self.launch_note.clone())
    }

    /// Hides [`Self::problem`] until something new goes wrong.
    pub fn dismiss_problem(&mut self, cx: &mut Context<Self>) {
        if self.write_error.take().is_some() | self.launch_note.take().is_some() {
            cx.notify();
        }
    }

    /// Changes the settings in place, normalizes them and queues a save.
    pub fn update_settings(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings)) {
        let before = self.settings.clone();
        change(&mut self.settings);
        self.settings.normalize();
        if self.settings == before {
            return;
        }
        if !self.locked && self.file.is_some() {
            self.writer.queue(self.settings.clone());
            self.write_soon(cx);
        }
        cx.notify();
    }

    /// Writes settings now, on this thread: the app may quit before a
    /// background write would run.
    pub fn flush_blocking(&mut self) {
        let Some(file) = self.file.clone() else {
            return;
        };
        if self.locked {
            return;
        }
        if let Err(err) = self.writer.flush_blocking() {
            host::log::error(
                "settings",
                format_args!("couldn't save {}: {err}", file.display()),
            );
        }
    }

    fn set_write_result(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        let error = result.err().map(|err| {
            SharedString::from(format!(
                "Couldn't save settings: {err}. openAE tries again on the next change. ({})",
                self.file
                    .as_ref()
                    .map(|file| file.display().to_string())
                    .unwrap_or_default()
            ))
        });
        if error != self.write_error {
            self.write_error = error;
            cx.notify();
        }
    }
}

impl BackgroundWrite<Settings> for SettingsStore {
    fn driver(&mut self) -> &mut WriteDriver<Settings> {
        &mut self.writer
    }

    fn wants_continue(&self) -> bool {
        !self.locked
    }

    fn on_write_finished(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.set_write_result(result, cx);
    }
}

#[cfg(test)]
mod tests {
    use assert_fs::TempDir;
    use assert_fs::prelude::*;
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::SettingsStore;
    use settings::{SETTINGS_FILE, Settings, ThemePref};

    #[gpui_kit::test]
    fn changes_show_at_once_and_reach_the_file(cx: &mut TestAppContext) {
        let dir = TempDir::new().expect("temp dir");
        let file = dir.child(SETTINGS_FILE).to_path_buf();
        let store = cx.new(|_| SettingsStore::load(Some(file.clone())));
        store.update(cx, |store, cx| {
            store.update_settings(cx, |settings| settings.theme = ThemePref::Light);
        });
        store.read_with(cx, |store, _| {
            assert_eq!(store.settings().theme, ThemePref::Light);
        });
        cx.run_until_parked();
        let (on_disk, problem) = settings::load(&file);
        assert_eq!(problem, None);
        assert_eq!(on_disk.theme, ThemePref::Light);

        store.update(cx, |store, cx| {
            store.update_settings(cx, |settings| settings.accent = 4);
            store.flush_blocking();
        });
        let (on_disk, _) = settings::load(&file);
        assert_eq!(on_disk.accent, 4);
    }

    #[gpui_kit::test]
    fn newer_files_are_never_overwritten(cx: &mut TestAppContext) {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.child(SETTINGS_FILE);
        let raw = "{ \"version\": 99, \"theme\": \"light\" }";
        path.write_str(raw).expect("write");
        let store = cx.new(|_| SettingsStore::load(Some(path.to_path_buf())));
        assert!(store.read_with(cx, |store, _| store.locked()));
        assert_eq!(
            store.read_with(cx, |store, _| store.settings().theme),
            ThemePref::Dark
        );
        assert!(store.read_with(cx, |store, _| store.problem()).is_some());
        store.update(cx, |store, cx| {
            store.update_settings(cx, |settings| settings.accent = 3);
            store.flush_blocking();
        });
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(path.path()).expect("kept"), raw);
        // The change still applies in memory for this run.
        assert_eq!(store.read_with(cx, |store, _| store.settings().accent), 3);
    }

    #[gpui_kit::test]
    fn corrupt_files_start_from_defaults_and_are_set_aside(cx: &mut TestAppContext) {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.child(SETTINGS_FILE);
        path.write_str("{ nope").expect("write");
        let store = cx.new(|_| SettingsStore::load(Some(path.to_path_buf())));
        assert_eq!(
            store.read_with(cx, |store, _| store.settings().clone()),
            Settings::default()
        );
        assert!(store.read_with(cx, |store, _| store.problem()).is_some());
        assert!(!path.path().exists());
        assert!(dir.child("settings.json.bak").path().exists());
    }
}
