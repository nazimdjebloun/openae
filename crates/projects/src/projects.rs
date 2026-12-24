//! Projects: the folders openAE remembers, in `projects.json`, and each one's
//! saved window in `projects/<id>.json`.
//!
//! A project has a stable id that never changes when it is renamed or moved
//! (relinked), a display name, its folder, an optional color override and
//! icon, and whether it is pinned. Each project's saved layout is a separate
//! file, so a corrupt layout only loses that project's tabs.
//!
//! Older builds kept everything in `state.json` (`recent`, `workspaces`,
//! `last_root`). [`migrate_legacy_state`] turns that into projects and
//! per-project state files and keeps the old file as `state.json.migrated`.

use std::fmt;
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use persist::{LoadProblem, store};

use crate::state::{STATE_FILE, STATE_VERSION, WindowBoundsState, WorkspaceState};

/// The version written into [`ProjectsFile`].
pub const PROJECTS_VERSION: u32 = 1;

/// The project registry's file name in the config folder.
pub const PROJECTS_FILE: &str = "projects.json";

/// The folder under the config folder holding each project's saved state.
pub const PROJECTS_DIR: &str = "projects";

/// How many monogram colors projects choose from.
pub const COLOR_COUNT: u8 = 8;

/// The largest favicon file read, in bytes.
pub const MAX_ICON_BYTES: u64 = 2 * 1024 * 1024;

/// A project's stable identifier. Never reused, never derived from the path
/// or name, so renaming or relinking a project keeps its state.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectId(pub String);

impl ProjectId {
    /// Makes a fresh id, unique for practical purposes.
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos() as u64)
            .unwrap_or(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let pid = u64::from(std::process::id());
        let mut hash = 0xcbf29ce484222325u64;
        for part in [nanos, seq, pid] {
            for byte in part.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x100000001b3);
            }
        }
        Self(format!("{hash:016x}"))
    }

    /// The id as written in files.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for ProjectId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for ProjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where a project's avatar comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectIcon {
    /// A favicon found in the project folder, or else the monogram.
    #[default]
    Auto,
    /// An image the user chose; the monogram is the fallback if it is gone.
    Custom(PathBuf),
}

/// One project in the registry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    /// Stable id.
    pub id: ProjectId,
    /// Display name; defaults to the folder name.
    pub name: String,
    /// The project folder.
    pub path: PathBuf,
    /// Monogram color override (index into the project colors).
    #[serde(default)]
    pub color: Option<u8>,
    /// Avatar source.
    #[serde(default)]
    pub icon: ProjectIcon,
    /// Pinned projects come first in the rail and switcher.
    #[serde(default)]
    pub pinned: bool,
    /// Unix seconds when the project was added.
    #[serde(default)]
    pub added_at: u64,
    /// Unix seconds when the project was last opened.
    #[serde(default)]
    pub last_opened_at: u64,
}

impl Project {
    /// A new project on `path`, named after the folder.
    pub fn new(id: ProjectId, path: PathBuf, now: u64) -> Self {
        let name = folder_name(&path);
        Self {
            id,
            name,
            path,
            color: None,
            icon: ProjectIcon::Auto,
            pinned: false,
            added_at: now,
            last_opened_at: now,
        }
    }

    /// The monogram color index: the user's choice, or a stable one derived
    /// from the id.
    pub fn color_index(&self) -> u8 {
        match self.color {
            Some(color) => color % COLOR_COUNT,
            None => stable_color_index(self.id.as_str()),
        }
    }

    /// One or two letters for the avatar when no image is shown.
    pub fn monogram(&self) -> String {
        monogram(&self.name)
    }

    /// The image to show for this project, if one is found and small enough:
    /// the custom icon when set and present, otherwise a favicon found in the
    /// project folder for [`ProjectIcon::Auto`].
    pub fn icon_path(&self) -> Option<PathBuf> {
        match &self.icon {
            ProjectIcon::Custom(path) => usable_icon(path).then(|| path.clone()),
            ProjectIcon::Auto => find_favicon(&self.path),
        }
    }
}

/// The project registry, as stored in `projects.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectsFile {
    /// [`PROJECTS_VERSION`] when written.
    pub version: u32,
    /// The project to reopen on launch.
    pub last_project: Option<ProjectId>,
    /// Where the window used last was, for the next launch.
    pub last_window: Option<WindowBoundsState>,
    /// Every added project, in the order the user put them.
    pub projects: Vec<Project>,
}

impl Default for ProjectsFile {
    fn default() -> Self {
        Self {
            version: PROJECTS_VERSION,
            last_project: None,
            last_window: None,
            projects: Vec::new(),
        }
    }
}

impl ProjectsFile {
    /// Looks a project up by id.
    pub fn get(&self, id: &ProjectId) -> Option<&Project> {
        self.projects.iter().find(|project| &project.id == id)
    }

    /// Looks a project up by id, mutably.
    pub fn get_mut(&mut self, id: &ProjectId) -> Option<&mut Project> {
        self.projects.iter_mut().find(|project| &project.id == id)
    }

    /// Looks a project up by folder, comparing normalized paths.
    pub fn find_by_path(&self, path: &Path) -> Option<&Project> {
        let key = path_key(path);
        self.projects
            .iter()
            .find(|project| path_key(&project.path) == key)
    }

    /// Projects in rail order: pinned first, then as listed, which is the
    /// order they were added until the user moves one.
    pub fn ordered(&self) -> Vec<&Project> {
        let mut ordered: Vec<&Project> = self.projects.iter().collect();
        ordered.sort_by_key(|project| !project.pinned);
        ordered
    }

    /// Moves `id` to where `target` is in [`Self::ordered`], and the ones
    /// between along by one. Among pinned projects it becomes pinned, and
    /// among the others it stops being so. `false` when nothing moved.
    pub fn move_to(&mut self, id: &ProjectId, target: &ProjectId) -> bool {
        let ordered = self.ordered();
        let place = |id: &ProjectId| ordered.iter().position(|project| &project.id == id);
        let (Some(from), Some(to)) = (place(id), place(target)) else {
            return false;
        };
        if from == to {
            return false;
        }
        let pinned = ordered[to].pinned;
        let mut projects: Vec<Project> = ordered.into_iter().cloned().collect();
        let mut moved = projects.remove(from);
        moved.pinned = pinned;
        projects.insert(to, moved);
        self.projects = projects;
        true
    }

    /// The project to open on launch: `last_project` if it exists, else the
    /// most recently opened one.
    pub fn last_or_recent(&self) -> Option<&Project> {
        if let Some(id) = &self.last_project
            && let Some(project) = self.get(id)
        {
            return Some(project);
        }
        self.projects
            .iter()
            .max_by_key(|project| project.last_opened_at)
    }

    /// Removes `id` from the registry. If it was the last project, the most
    /// recently opened remaining project becomes the last one.
    pub fn remove(&mut self, id: &ProjectId) -> Option<Project> {
        let ix = self.projects.iter().position(|project| &project.id == id)?;
        let removed = self.projects.remove(ix);
        if self.last_project.as_ref() == Some(id) {
            self.last_project = self
                .projects
                .iter()
                .max_by_key(|project| project.last_opened_at)
                .map(|project| project.id.clone());
        }
        Some(removed)
    }

    /// Marks `id` opened now and as the project to reopen.
    pub fn touch_opened(&mut self, id: &ProjectId, now: u64) {
        if let Some(project) = self.get_mut(id) {
            project.last_opened_at = now;
            self.last_project = Some(id.clone());
        }
    }

    /// Adds the folder at `path` unless it is already in the registry, in
    /// which case it is marked opened instead. Returns the project's id and
    /// whether it was newly added.
    pub fn add(&mut self, path: &Path, now: u64) -> (ProjectId, bool) {
        let path = normalize_path(path);
        if let Some(existing) = self.find_by_path(&path) {
            let id = existing.id.clone();
            self.touch_opened(&id, now);
            return (id, false);
        }
        let mut id = ProjectId::new();
        while self.get(&id).is_some() {
            id = ProjectId::new();
        }
        let mut project = Project::new(id.clone(), path, now);
        // A new project is last-opened now; never before projects added later.
        project.last_opened_at = now;
        self.projects.push(project);
        self.touch_opened(&id, now);
        (id, true)
    }

    /// Moves a project to a new folder (relink), keeping its id, name, color
    /// and saved layout.
    pub fn relink(&mut self, id: &ProjectId, path: &Path) {
        let path = normalize_path(path);
        if let Some(project) = self.get_mut(id) {
            project.path = path;
        }
    }
}

/// Loads the project registry at `path`. A missing file gives an empty
/// registry. A corrupt file is set aside as `.bak`; a newer version is left
/// untouched.
pub fn load_projects(path: &Path) -> (ProjectsFile, Option<LoadProblem>) {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return (ProjectsFile::default(), None);
        }
        Err(err) => {
            store::set_aside(path);
            return (
                ProjectsFile::default(),
                Some(LoadProblem::Corrupt(err.to_string())),
            );
        }
    };
    let mut registry: ProjectsFile = match serde_json::from_str(&text) {
        Ok(registry) => registry,
        Err(err) => {
            store::set_aside(path);
            return (
                ProjectsFile::default(),
                Some(LoadProblem::Corrupt(err.to_string())),
            );
        }
    };
    if registry.version > PROJECTS_VERSION {
        return (
            ProjectsFile::default(),
            Some(LoadProblem::UnknownVersion(registry.version)),
        );
    }
    registry.version = PROJECTS_VERSION;
    (registry, None)
}

/// Writes the registry to `path` atomically.
pub fn save_projects(path: &Path, registry: &ProjectsFile) -> io::Result<()> {
    store::write_atomic(path, registry)
}

/// Where `id`'s saved window lives under `dir`.
pub fn project_state_path(dir: &Path, id: &ProjectId) -> PathBuf {
    dir.join(PROJECTS_DIR).join(format!("{}.json", id.as_str()))
}

/// Reads a project's saved window. A missing file gives `None`. A corrupt
/// file is set aside as `.bak` and gives `None` with the problem. A file from
/// a newer openAE is left where it is and gives `None` with
/// [`LoadProblem::UnknownVersion`]: the caller must not write over it. An
/// older file is read with defaults for what it lacks.
pub fn load_project_state(path: &Path) -> (Option<WorkspaceState>, Option<LoadProblem>) {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return (None, None),
        Err(err) => {
            store::set_aside(path);
            return (None, Some(LoadProblem::Corrupt(err.to_string())));
        }
    };
    let mut state: WorkspaceState = match serde_json::from_str(&text) {
        Ok(state) => state,
        Err(err) => {
            store::set_aside(path);
            return (None, Some(LoadProblem::Corrupt(err.to_string())));
        }
    };
    if state.version > STATE_VERSION {
        return (None, Some(LoadProblem::UnknownVersion(state.version)));
    }
    state.version = STATE_VERSION;
    (Some(state), None)
}

/// Writes a project's saved window atomically.
pub fn save_project_state(path: &Path, state: &WorkspaceState) -> io::Result<()> {
    store::write_atomic(path, state)
}

/// Turns an older `state.json` into `projects.json` and per-project state
/// files. Does nothing when `projects.json` already exists or there is no
/// `state.json`. The old file is renamed to `state.json.migrated`.
pub fn migrate_legacy_state(dir: &Path) -> io::Result<Option<ProjectsFile>> {
    let projects_path = dir.join(PROJECTS_FILE);
    let state_path = dir.join(STATE_FILE);
    if projects_path.exists() || !state_path.exists() {
        return Ok(None);
    }
    let (old, _) = crate::state::load(&state_path);
    let mut registry = ProjectsFile::default();
    let mut now = store::unix_now();
    for root in old.recent_roots() {
        let (id, _) = registry.add(&root, now);
        now += 1;
        if let Some(workspace) = old.workspaces.get(&root)
            && workspace.version == STATE_VERSION
        {
            let _ = save_project_state(&project_state_path(dir, &id), workspace);
        }
    }
    if let Some(last) = &old.last_root {
        let (id, _) = registry.add(last, now);
        registry.touch_opened(&id, now + 1);
    }
    store::write_atomic(&projects_path, &registry)?;
    let migrated = dir.join("state.json.migrated");
    let _ = fs::remove_file(&migrated);
    fs::rename(&state_path, &migrated)?;
    Ok(Some(registry))
}

/// The bundled monogram colors: muted, readable on both dark and light
/// glass, with white or near-black lettering chosen by the UI.
pub const PROJECT_COLORS: [u32; COLOR_COUNT as usize] = [
    0x5b8def, // blue
    0x8b6fe8, // violet
    0x2fa37a, // green
    0xc9872b, // amber
    0xd45d7a, // rose
    0x2f9bb3, // teal
    0xc0603f, // terracotta
    0x6b7a90, // slate
];

/// A stable color index for `id`, the same every run.
pub fn stable_color_index(id: &str) -> u8 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    (hash % u64::from(COLOR_COUNT)) as u8
}

/// One or two uppercase initials for `name`.
pub fn monogram(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let mut letters: Vec<char> = Vec::new();
    match words.as_slice() {
        [] => {}
        [only] => letters.extend(only.chars().take(2)),
        [first, second, ..] => {
            letters.extend(first.chars().take(1));
            letters.extend(second.chars().take(1));
        }
    }
    if letters.is_empty() {
        return "?".into();
    }
    letters.into_iter().flat_map(char::to_uppercase).collect()
}

/// Why `name` can't be a new folder's name on any of the platforms openAE runs
/// on, or `None` when it can.
pub fn folder_name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("Give the project a name.");
    }
    if name == "." || name == ".." {
        return Some("That name can't be used for a folder.");
    }
    if name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
    {
        return Some("Folder names can't contain / \\ : * ? \" < > |.");
    }
    if name.ends_with(['.', ' ']) {
        return Some("Folder names can't end with a dot or a space.");
    }
    // Windows reserves these device names, with or without an extension.
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    reserved.then_some("Windows reserves that name; pick another.")
}

/// The image types a project icon can be.
pub const ICON_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg"];

/// Whether `path` names an image openAE can draw as a project icon, by extension.
pub fn is_icon_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ICON_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

/// Where a project says what its icon in openAE is. Always wins.
const OWN_ICONS: &[&str] = &[".openae/icon.svg", ".openae/icon.png", ".openae/icon.ico"];

/// The folders a project keeps its icon in, most likely first.
const ICON_FOLDERS: &[&str] = &[
    "",
    "public",
    "static",
    "app",
    "src/app",
    "src",
    "assets",
    "src/assets",
    "resources",
    "brand",
    "src-tauri/icons",
    "web/public",
    "frontend/public",
    "client/public",
    "apps/web/public",
    "apps/web/app",
];

/// What an icon is called, by how surely it is one. Every folder is searched
/// for one name before the next is tried.
const ICON_NAMES: &[&[&str]] = &[
    &["favicon.svg", "favicon.ico", "favicon.png"],
    &["icon.svg", "icon.png", "icon.ico", "apple-touch-icon.png"],
    &["logo.svg", "logo.png"],
];

/// An icon with at least this many pixels a side is sharp in the rail, on a
/// screen at double scale too.
const SHARP_SIDE: u32 = 48;

/// Finds the best icon in `root`: the first that is sharp, or else the
/// largest.
pub fn find_favicon(root: &Path) -> Option<PathBuf> {
    let own = OWN_ICONS
        .iter()
        .map(|name| root.join(name))
        .find(|path| usable_icon(path));
    if own.is_some() {
        return own;
    }
    let mut best: Option<(u32, PathBuf)> = None;
    for names in ICON_NAMES {
        for folder in ICON_FOLDERS {
            for name in *names {
                let path = root.join(folder).join(name);
                if !usable_icon(&path) {
                    continue;
                }
                let side = icon_side(&path);
                if side >= SHARP_SIDE {
                    return Some(path);
                }
                if best.as_ref().is_none_or(|(best, _)| side > *best) {
                    best = Some((side, path));
                }
            }
        }
    }
    best.map(|(_, path)| path)
}

/// How many pixels a side the image at `path` has, from the head of the
/// file: no limit for an SVG, and 0 for what can't be told.
fn icon_side(path: &Path) -> u32 {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
    {
        return u32::MAX;
    }
    /// An ICO's list of images, 16 bytes each after the first 6, is short.
    const HEAD: u64 = 512;

    let mut head = Vec::new();
    let read = fs::File::open(path).and_then(|file| file.take(HEAD).read_to_end(&mut head));
    if read.is_err() {
        return 0;
    }
    if head.starts_with(b"\x89PNG") {
        return head
            .get(16..20)
            .and_then(|width| width.try_into().ok())
            .map_or(0, u32::from_be_bytes);
    }
    if head.starts_with(&[0, 0, 1, 0]) {
        let count = head.get(4).copied().map_or(0, usize::from);
        return head
            .get(6..)
            .unwrap_or_default()
            .as_chunks::<16>()
            .0
            .iter()
            .take(count)
            // A width of 256 doesn't fit its byte and is written as 0.
            .map(|image| if image[0] == 0 { 256 } else { image[0].into() })
            .max()
            .unwrap_or(0);
    }
    0
}

/// Whether `path` is an image file small enough to use as an icon.
fn usable_icon(path: &Path) -> bool {
    is_icon_file(path)
        && fs::metadata(path)
            .map(|meta| meta.is_file() && meta.len() > 0 && meta.len() <= MAX_ICON_BYTES)
            .unwrap_or(false)
}

/// A folder's display name: its last path component, or the whole path.
pub fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

/// Cleans `path` to an absolute path without trailing separators or `.`
/// components. Falls back to the path as given if the current folder can't
/// be read.
pub fn normalize_path(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut cleaned = PathBuf::new();
    for component in absolute.components() {
        cleaned.push(component.as_os_str());
    }
    if cleaned.as_os_str().is_empty() {
        absolute
    } else {
        cleaned
    }
}

/// A comparison key for paths: on Windows case-insensitive with `\`
/// separators; elsewhere the path as written.
pub fn path_key(path: &Path) -> String {
    let normalized = normalize_path(path);
    let text = normalized.to_string_lossy().into_owned();
    if cfg!(windows) {
        text.replace('/', "\\").to_lowercase()
    } else {
        text
    }
}

#[cfg(test)]
mod tests;
