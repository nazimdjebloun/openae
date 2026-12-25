//! Projects: the folders openAE remembers.
//!
//! A project has a stable id that never changes when it is renamed or moved
//! (relinked), a display name, its folder, an optional color override and
//! icon, and whether it is pinned. The model only: `sessions` stores it.

use std::fmt;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::state::WindowBoundsState;

/// How many monogram colors projects choose from.
pub const COLOR_COUNT: u8 = 8;

/// The largest favicon file read, in bytes.
pub const MAX_ICON_BYTES: u64 = 2 * 1024 * 1024;

/// A project's stable identifier. Never reused, never derived from the path
/// or name, so renaming or relinking a project keeps its state.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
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

    /// The id as it is stored.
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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ProjectIcon {
    /// A favicon found in the project folder, or else the monogram.
    #[default]
    Auto,
    /// An image the user chose; the monogram is the fallback if it is gone.
    Custom(PathBuf),
}

/// One project in the registry.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    /// Stable id.
    pub id: ProjectId,
    /// Display name; defaults to the folder name.
    pub name: String,
    /// The project folder: where its main checkout is.
    pub path: PathBuf,
    /// The id of that checkout. A project's worktrees are others.
    pub main_checkout: i64,
    /// Monogram color override (index into the project colors).
    pub color: Option<u8>,
    /// Avatar source.
    pub icon: ProjectIcon,
    /// Pinned projects come first in the rail and switcher.
    pub pinned: bool,
    /// When the project was added, Unix milliseconds.
    pub added_at: i64,
    /// When it was last opened, Unix milliseconds.
    pub opened_at: i64,
    /// When it was removed, Unix milliseconds. It comes back as it was once
    /// its folder is added again.
    pub removed_at: Option<i64>,
}

impl Project {
    /// A new project on `path`, named after the folder.
    pub fn new(id: ProjectId, main_checkout: i64, path: PathBuf, now: i64) -> Self {
        let name = folder_name(&path);
        Self {
            id,
            name,
            path,
            main_checkout,
            color: None,
            icon: ProjectIcon::Auto,
            pinned: false,
            added_at: now,
            opened_at: now,
            removed_at: None,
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

/// Every project, and where the window was.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Registry {
    /// Every added project, in the order the user put them.
    pub projects: Vec<Project>,
    /// The projects that were removed but kept.
    pub removed: Vec<Project>,
    /// Where the window used last was, for the next launch.
    pub last_window: Option<WindowBoundsState>,
}

impl Registry {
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

    /// The project to open on launch: the one opened last.
    pub fn last_opened(&self) -> Option<&Project> {
        self.projects.iter().max_by_key(|project| project.opened_at)
    }

    /// Takes `id` out of the list, to be kept among the removed ones. `false`
    /// when it isn't in the list.
    pub fn remove(&mut self, id: &ProjectId, now: i64) -> bool {
        let Some(ix) = self.projects.iter().position(|project| &project.id == id) else {
            return false;
        };
        let mut project = self.projects.remove(ix);
        project.removed_at = Some(now);
        self.removed.push(project);
        true
    }

    /// Takes `id` out of the list for good. `None` when it isn't in it.
    pub fn forget(&mut self, id: &ProjectId) -> Option<Project> {
        let ix = self.projects.iter().position(|project| &project.id == id)?;
        Some(self.projects.remove(ix))
    }

    /// Marks `id` opened now, after every other.
    pub fn touch_opened(&mut self, id: &ProjectId, now: i64) {
        let newest = self.last_opened().map_or(0, |project| project.opened_at);
        if let Some(project) = self.get_mut(id) {
            project.opened_at = now.max(newest + 1);
        }
    }

    /// Opens the folder at `path`: the project it already is, the one it was
    /// before it was removed, or else a new one whose main checkout gets its
    /// id from `new_checkout`.
    pub fn add(&mut self, path: &Path, now: i64, new_checkout: impl FnOnce() -> i64) -> ProjectId {
        let path = normalize_path(path);
        let id = if let Some(existing) = self.find_by_path(&path) {
            existing.id.clone()
        } else if let Some(ix) = self.removed_at_path(&path) {
            let mut project = self.removed.remove(ix);
            project.removed_at = None;
            let id = project.id.clone();
            self.projects.push(project);
            id
        } else {
            let id = ProjectId::new();
            self.projects
                .push(Project::new(id.clone(), new_checkout(), path, now));
            id
        };
        self.touch_opened(&id, now);
        id
    }

    /// The removed project the folder at `path` was, if any.
    pub fn removed_by_path(&self, path: &Path) -> Option<&Project> {
        self.removed_at_path(path).map(|ix| &self.removed[ix])
    }

    fn removed_at_path(&self, path: &Path) -> Option<usize> {
        let key = path_key(path);
        self.removed
            .iter()
            .position(|project| path_key(&project.path) == key)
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

/// A comparison key for paths: on Windows and Macs without case, as their
/// disks take names, and on Windows with `\` separators; elsewhere the path as
/// written.
pub fn path_key(path: &Path) -> String {
    let normalized = normalize_path(path);
    let text = normalized.to_string_lossy().into_owned();
    if cfg!(windows) {
        text.replace('/', "\\").to_lowercase()
    } else if cfg!(target_os = "macos") {
        text.to_lowercase()
    } else {
        text
    }
}

#[cfg(test)]
mod tests;
