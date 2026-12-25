//! Every worktree on this computer that openAE knows of or finds, by the
//! place it is in: the folder new ones go in, those that were used before,
//! and anywhere else.
//!
//! The folders themselves are read, not only what the database holds, so
//! worktrees of projects openAE has forgotten show too. Nothing here changes
//! a file.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use git::WorktreeState;
use projects::{Project, folder_name, path_key};
use settings::Settings;

use crate::project_store::{Checkout, ProjectStore};

/// What the places are read with.
pub(crate) struct Wanted {
    /// The roots to look in, the one new worktrees go in first.
    roots: Vec<PathBuf>,
    known: Vec<(Checkout, Project)>,
    projects: Vec<Project>,
}

/// Which kind of place worktrees are in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlaceKind {
    /// New ones go here.
    Current,
    /// New ones went here before.
    Old,
    /// Folders the user picked for one of them.
    Elsewhere,
    /// Wherever they are, openAE didn't make them.
    Foreign,
}

/// Worktrees that show together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) kind: PlaceKind,
    /// The folder they are all in, if they are in one.
    pub(crate) root: Option<PathBuf>,
    /// That folder is there. It isn't on a drive that is unplugged.
    pub(crate) there: bool,
    /// Those of a project come after each other.
    pub(crate) worktrees: Vec<Found>,
}

/// One worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) path: PathBuf,
    /// Its project's name and folder.
    pub(crate) project: (String, PathBuf),
    pub(crate) checkout: Option<Checkout>,
    pub(crate) ours: bool,
    pub(crate) there: bool,
    /// The repo it is of is there and knows it.
    pub(crate) repo_there: bool,
    pub(crate) locked: bool,
}

/// What was found, a part at a time: how big a folder is takes a while.
pub(crate) enum Step {
    /// All there is, with the folders in a root that are no worktrees.
    Listed(Vec<Place>, Vec<PathBuf>),
    /// How a worktree stands. `None` when Git can't say, as of one it has let
    /// go of, whose folder was left behind.
    State(PathBuf, Option<WorktreeState>, bool),
    Size(PathBuf, u64),
}

impl Wanted {
    pub(crate) fn new(settings: &Settings, projects: &ProjectStore) -> Self {
        let known: Vec<_> = projects
            .all_worktrees()
            .into_iter()
            .filter_map(|checkout| {
                let project = projects.listed_or_removed(&checkout.project)?;
                Some((checkout, project))
            })
            .collect();
        let chosen = settings.chosen_worktree_folder();
        let former = settings
            .former_worktree_folders
            .iter()
            .map(|folder| git::worktrees_root(Path::new(folder.trim())));
        let used = known
            .iter()
            .filter_map(|(checkout, _)| git::root_of_worktree(&checkout.path))
            .map(Path::to_path_buf);
        let mut roots: Vec<PathBuf> = Vec::new();
        for root in super::root(chosen.as_deref())
            .into_iter()
            .chain(super::root(None))
            .chain(former)
            .chain(used)
        {
            if !roots.iter().any(|have| path_key(have) == path_key(&root)) {
                roots.push(root);
            }
        }
        Self {
            roots,
            known,
            projects: projects.ordered(),
        }
    }

    /// Reads all of it and hands it to `tell`, until `stop` is set. The sizes
    /// of the folders that are `measured` already are left out. One after the
    /// other: adding up several at once would keep the disk from the user's
    /// own work. Blocking.
    pub(crate) fn read(self, measured: &HashSet<PathBuf>, stop: &AtomicBool, tell: impl Fn(Step)) {
        let stopped = || stop.load(Ordering::Relaxed);
        let (places, unknown) = self.list();
        let there: Vec<Found> = places
            .iter()
            .flat_map(|place| &place.worktrees)
            .filter(|found| found.there)
            .cloned()
            .collect();
        tell(Step::Listed(places, unknown.clone()));
        for found in &there {
            if stopped() {
                return;
            }
            let base = found
                .checkout
                .as_ref()
                .and_then(|checkout| checkout.base_branch.as_deref());
            let state = found
                .repo_there
                .then(|| git::worktree_state(&found.path, base).ok())
                .flatten();
            let leftover = found.ours && git::is_leftover(&found.path);
            let state = state.filter(|_| !leftover);
            tell(Step::State(found.path.clone(), state, leftover));
        }
        for folder in there.into_iter().map(|found| found.path).chain(unknown) {
            if measured.contains(&folder) {
                continue;
            }
            match git::folder_size(&folder, stop) {
                Some(size) => tell(Step::Size(folder, size)),
                None => return,
            }
        }
    }

    fn list(&self) -> (Vec<Place>, Vec<PathBuf>) {
        let mut seen = HashSet::new();
        let (mut places, mut foreign, mut unknown) = (Vec::new(), Vec::new(), Vec::new());
        for (ix, root) in self.roots.iter().enumerate() {
            let inside = git::read_root(root);
            let mut worktrees: Vec<Found> = inside
                .worktrees
                .into_iter()
                .filter(|worktree| seen.insert(path_key(&worktree.path)))
                .map(|worktree| self.found_in_root(worktree))
                .collect();
            // Those that were here and aren't anymore.
            let gone = self.known.iter().filter(|(checkout, _)| {
                git::root_of_worktree(&checkout.path)
                    .is_some_and(|of| path_key(of) == path_key(root))
            });
            worktrees.extend(
                gone.filter(|(checkout, _)| seen.insert(path_key(&checkout.path)))
                    .map(known_one),
            );
            let (ours, others): (Vec<_>, Vec<_>) =
                worktrees.into_iter().partition(|found| found.ours);
            let used = !ours.is_empty() || !others.is_empty();
            foreign.extend(others);
            if ix == 0 || used {
                unknown.extend(inside.unknown);
            }
            if ix == 0 || !ours.is_empty() {
                places.push(Place {
                    kind: if ix == 0 {
                        PlaceKind::Current
                    } else {
                        PlaceKind::Old
                    },
                    there: root.is_dir(),
                    root: Some(root.clone()),
                    worktrees: ours,
                });
            }
        }
        let rest = self
            .known
            .iter()
            .filter(|(checkout, _)| seen.insert(path_key(&checkout.path)))
            .map(known_one);
        let (elsewhere, others): (Vec<_>, Vec<_>) = rest.partition(|found| found.ours);
        foreign.extend(others);
        for project in &self.projects {
            seen.insert(path_key(&project.path));
        }
        for project in &self.projects {
            foreign.extend(made_by_others(project, &mut seen));
        }
        for (kind, worktrees) in [
            (PlaceKind::Elsewhere, elsewhere),
            (PlaceKind::Foreign, foreign),
        ] {
            if !worktrees.is_empty() {
                places.push(Place {
                    kind,
                    root: None,
                    there: true,
                    worktrees,
                });
            }
        }
        for place in &mut places {
            place
                .worktrees
                .sort_by_cached_key(|found| (path_key(&found.project.1), path_key(&found.path)));
        }
        (places, unknown)
    }

    fn found_in_root(&self, worktree: git::WorktreeInRoot) -> Found {
        let key = path_key(&worktree.path);
        let known = self
            .known
            .iter()
            .find(|(checkout, _)| path_key(&checkout.path) == key);
        let project = known.map(|(_, project)| project).or_else(|| {
            let main = path_key(&worktree.main);
            self.projects
                .iter()
                .find(|project| path_key(&project.path) == main)
        });
        Found {
            project: project.map_or_else(
                || (folder_name(&worktree.main), worktree.main.clone()),
                |project| (project.name.clone(), project.path.clone()),
            ),
            checkout: known.map(|(checkout, _)| checkout.clone()),
            ours: worktree.made || known.is_some_and(|(checkout, _)| checkout.ours),
            there: true,
            repo_there: worktree.repo_there,
            locked: worktree.locked,
            path: projects::normalize_path(&worktree.path),
        }
    }
}

/// A worktree openAE knows, which no root has.
fn known_one((checkout, project): &(Checkout, Project)) -> Found {
    Found {
        path: checkout.path.clone(),
        project: (project.name.clone(), project.path.clone()),
        ours: checkout.ours,
        there: checkout.path.is_dir(),
        repo_there: true,
        locked: false,
        checkout: Some(checkout.clone()),
    }
}

/// The worktrees Git has for `project` that weren't `seen`: the user or an
/// agent made them.
fn made_by_others(project: &Project, seen: &mut HashSet<String>) -> Vec<Found> {
    let entries = git::open(&project.path)
        .ok()
        .flatten()
        .and_then(|info| git::read_worktrees(&info).ok())
        .unwrap_or_default();
    entries
        .into_iter()
        .filter(|entry| !entry.is_main)
        .filter_map(|entry| Some((entry.path?, entry.locked.is_some())))
        .filter(|(path, _)| path.is_dir() && seen.insert(path_key(path)))
        .map(|(path, locked)| Found {
            path: projects::normalize_path(&path),
            project: (project.name.clone(), project.path.clone()),
            checkout: None,
            ours: false,
            there: true,
            repo_there: true,
            locked,
        })
        .collect()
}
