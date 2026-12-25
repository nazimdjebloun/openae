//! Projects, the folders they are worked on in, and how their windows were
//! left.

use std::collections::HashMap;
use std::path::PathBuf;

use projects::state::{CheckoutLayout, ProjectView, WindowBoundsState};
use projects::{Project, ProjectIcon, ProjectId, Registry, path_key};
use rusqlite::{Connection, OptionalExtension as _, Row, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{SessionError, SessionStore};

/// Everything there is about projects, but for their chats.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedProjects {
    /// The projects themselves.
    pub registry: Registry,
    /// What each project's windows look like.
    pub views: HashMap<ProjectId, ProjectView>,
    /// The tabs of each checkout, by its id.
    pub layouts: HashMap<i64, CheckoutLayout>,
    /// The worktrees of every project, those that are gone too, oldest first.
    pub worktrees: Vec<Worktree>,
    /// What each project's new worktrees need, where the user chose.
    pub setups: HashMap<ProjectId, WorktreeSetup>,
}

/// What a project's new worktrees need before an agent can work in them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeSetup {
    /// Files Git doesn't have, to copy from the project's folder: paths
    /// inside it, whose last part may hold a `*`.
    pub copy: Vec<String>,
    /// The command to run there first. Empty for none.
    pub command: String,
}

impl Default for WorktreeSetup {
    fn default() -> Self {
        Self {
            copy: vec![".env*".to_owned()],
            command: String::new(),
        }
    }
}

/// A Git worktree a project is worked on in, beside its main folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    /// The id of its checkout.
    pub id: i64,
    /// The project.
    pub project: ProjectId,
    /// Its folder.
    pub path: PathBuf,
    /// The branch it was made from.
    pub base_branch: Option<String>,
    /// The commit it was made from.
    pub base_commit: Option<String>,
    /// The branch that was checked out there last, as far as openAE knows.
    pub branch: Option<String>,
    /// Whether openAE made it, and so may delete it.
    pub ours: bool,
    /// The user wants it gone as soon as no program uses its folder: what they
    /// were told would be lost, as JSON.
    pub removal: Option<String>,
    /// When it was made, Unix milliseconds.
    pub created_at: i64,
    /// When it was removed. Its chats can still be read.
    pub removed_at: Option<i64>,
}

impl SessionStore {
    /// Reads every project, for the start of openAE.
    pub fn projects(&self) -> Result<SavedProjects, SessionError> {
        let connection = self.connection.lock();
        let mut found = SavedProjects::default();
        let mut query = connection.prepare(
            "SELECT p.id, p.name, c.path, c.id AS checkout_id, p.color, p.icon_path, p.pinned,
                    p.added_at, p.opened_at, p.removed_at
             FROM projects p JOIN checkouts c ON c.project_id = p.id AND c.is_main = 1
             WHERE p.deleting = 0
             ORDER BY p.position, p.added_at",
        )?;
        for project in query.query_map([], project_from_row)? {
            let project = project?;
            if project.removed_at.is_some() {
                found.registry.removed.push(project);
            } else {
                found.registry.projects.push(project);
            }
        }
        found.views = read_json(&connection, "SELECT project_id, view FROM project_views")?
            .map(|(id, view)| (ProjectId(id), view))
            .collect();
        found.layouts = read_json(
            &connection,
            "SELECT checkout_id, layout FROM checkout_layouts",
        )?
        .collect();
        found.worktrees = connection
            .prepare(&format!(
                "SELECT {WORKTREE} FROM checkouts WHERE is_main = 0 ORDER BY id"
            ))?
            .query_map([], worktree_from_row)?
            .collect::<Result<_, _>>()?;
        found.setups = connection
            .prepare("SELECT project_id, copy, command FROM worktree_setups")?
            .query_map([], |row| {
                let copy: String = row.get(1)?;
                Ok((
                    ProjectId(row.get(0)?),
                    WorktreeSetup {
                        copy: serde_json::from_str(&copy).unwrap_or_default(),
                        command: row.get(2)?,
                    },
                ))
            })?
            .collect::<Result<_, _>>()?;
        found.registry.last_window = connection
            .query_row("SELECT bounds FROM last_window", [], |row| {
                row.get::<_, String>(0)
            })
            .optional()?
            .and_then(|bounds| serde_json::from_str(&bounds).ok());
        Ok(found)
    }

    /// Stores each of `projects` with its place in the list, new or not.
    pub fn save_projects(&self, projects: &[(i64, Project)]) -> Result<(), SessionError> {
        let mut connection = self.connection.lock();
        let transaction = connection.transaction()?;
        for (position, project) in projects {
            let icon = match &project.icon {
                ProjectIcon::Auto => None,
                ProjectIcon::Custom(path) => Some(path.to_string_lossy()),
            };
            transaction
                .prepare_cached(
                    "INSERT INTO projects
                    (id, name, color, icon_path, pinned, position, added_at, opened_at, removed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (id) DO UPDATE SET
                    name = excluded.name, color = excluded.color, icon_path = excluded.icon_path,
                    pinned = excluded.pinned, position = excluded.position,
                    opened_at = excluded.opened_at, removed_at = excluded.removed_at",
                )?
                .execute(params![
                    project.id.as_str(),
                    project.name,
                    project.color,
                    icon,
                    project.pinned,
                    position,
                    project.added_at,
                    project.opened_at,
                    project.removed_at,
                ])?;
            transaction
                .prepare_cached(
                    "INSERT INTO checkouts (id, project_id, path, path_key, is_main, created_at)
                 VALUES (?1, ?2, ?3, ?4, 1, ?5)
                 ON CONFLICT (id) DO UPDATE SET path = excluded.path, path_key = excluded.path_key",
                )?
                .execute(params![
                    project.main_checkout,
                    project.id.as_str(),
                    project.path.to_string_lossy(),
                    path_key(&project.path),
                    project.added_at,
                ])?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Stores what the windows of `project` look like, unless it is gone.
    pub fn save_view(&self, project: &ProjectId, view: &ProjectView) -> Result<(), SessionError> {
        self.connection
            .lock()
            .prepare_cached(
                "INSERT INTO project_views (project_id, view)
                 SELECT id, ?2 FROM projects WHERE id = ?1
                 ON CONFLICT (project_id) DO UPDATE SET view = excluded.view",
            )?
            .execute(params![project.as_str(), to_json(view)?])?;
        Ok(())
    }

    /// Stores the tabs of `checkout`, unless it is gone.
    pub fn save_layout(&self, checkout: i64, layout: &CheckoutLayout) -> Result<(), SessionError> {
        self.connection
            .lock()
            .prepare_cached(
                "INSERT INTO checkout_layouts (checkout_id, layout)
                 SELECT id, ?2 FROM checkouts WHERE id = ?1
                 ON CONFLICT (checkout_id) DO UPDATE SET layout = excluded.layout",
            )?
            .execute(params![checkout, to_json(layout)?])?;
        Ok(())
    }

    /// Stores what new worktrees of `project` need, unless it is gone.
    pub fn save_worktree_setup(
        &self,
        project: &ProjectId,
        setup: &WorktreeSetup,
    ) -> Result<(), SessionError> {
        self.connection
            .lock()
            .prepare_cached(
                "INSERT INTO worktree_setups (project_id, copy, command)
                 SELECT id, ?2, ?3 FROM projects WHERE id = ?1
                 ON CONFLICT (project_id) DO UPDATE SET
                    copy = excluded.copy, command = excluded.command",
            )?
            .execute(params![
                project.as_str(),
                to_json(&setup.copy)?,
                setup.command
            ])?;
        Ok(())
    }

    /// Stores where the window is.
    pub fn save_last_window(&self, bounds: &WindowBoundsState) -> Result<(), SessionError> {
        self.connection
            .lock()
            .prepare_cached("INSERT OR REPLACE INTO last_window (one, bounds) VALUES (1, ?1)")?
            .execute(params![to_json(bounds)?])?;
        Ok(())
    }

    /// Adds a worktree to its project. Its folder must not be one openAE
    /// already works in.
    pub fn add_worktree(&self, worktree: &Worktree) -> Result<(), SessionError> {
        self.connection.lock().execute(
            "INSERT INTO checkouts
                (id, project_id, path, path_key, is_main, base_branch, base_commit, ours,
                 created_at, removed_at, branch, removal)
             VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                worktree.id,
                worktree.project.as_str(),
                worktree.path.to_string_lossy(),
                path_key(&worktree.path),
                worktree.base_branch,
                worktree.base_commit,
                worktree.ours,
                worktree.created_at,
                worktree.removed_at,
                worktree.branch,
                worktree.removal,
            ],
        )?;
        Ok(())
    }

    /// Remembers which branch is checked out in a worktree.
    pub fn set_worktree_branch(&self, checkout: i64, branch: &str) -> Result<(), SessionError> {
        self.connection.lock().execute(
            "UPDATE checkouts SET branch = ?2 WHERE id = ?1 AND is_main = 0",
            params![checkout, branch],
        )?;
        Ok(())
    }

    /// Remembers that a worktree goes once its folder is free, with the JSON
    /// of what the user was told would be lost, or that it stays after all.
    pub fn set_worktree_removal(
        &self,
        checkout: i64,
        shown: Option<&str>,
    ) -> Result<(), SessionError> {
        self.connection.lock().execute(
            "UPDATE checkouts SET removal = ?2 WHERE id = ?1 AND is_main = 0",
            params![checkout, shown],
        )?;
        Ok(())
    }

    /// Marks a worktree as gone. Its chats stay, and its folder may be used
    /// again. `false` when there is no such worktree.
    pub fn remove_worktree(&self, checkout: i64, now: i64) -> Result<bool, SessionError> {
        let changed = self.connection.lock().execute(
            "UPDATE checkouts SET removed_at = ?2, removal = NULL
             WHERE id = ?1 AND is_main = 0 AND removed_at IS NULL",
            params![checkout, now],
        )?;
        Ok(changed > 0)
    }

    /// The folders `project` is worked on in, by their checkout: its main
    /// folder first, then the worktrees that are still there.
    pub fn folders(&self, project: &ProjectId) -> Result<Vec<(i64, PathBuf)>, SessionError> {
        let connection = self.connection.lock();
        let mut query = connection.prepare_cached(
            "SELECT id, path FROM checkouts WHERE project_id = ?1 AND removed_at IS NULL
             ORDER BY is_main DESC, id",
        )?;
        let found = query.query_map(params![project.as_str()], |row| {
            Ok((row.get(0)?, PathBuf::from(row.get::<_, String>(1)?)))
        })?;
        Ok(found.collect::<Result<_, _>>()?)
    }

    /// The worktrees of `project`, those that are gone too, oldest first.
    pub fn worktrees(&self, project: &ProjectId) -> Result<Vec<Worktree>, SessionError> {
        let connection = self.connection.lock();
        let mut query = connection.prepare_cached(&format!(
            "SELECT {WORKTREE} FROM checkouts WHERE project_id = ?1 AND is_main = 0 ORDER BY id"
        ))?;
        let found = query.query_map(params![project.as_str()], worktree_from_row)?;
        Ok(found.collect::<Result<_, _>>()?)
    }
}

/// What [`worktree_from_row`] reads.
const WORKTREE: &str =
    "id, project_id, path, base_branch, base_commit, branch, ours, removal, created_at, removed_at";

fn worktree_from_row(row: &Row<'_>) -> rusqlite::Result<Worktree> {
    Ok(Worktree {
        id: row.get("id")?,
        project: ProjectId(row.get("project_id")?),
        path: PathBuf::from(row.get::<_, String>("path")?),
        base_branch: row.get("base_branch")?,
        base_commit: row.get("base_commit")?,
        branch: row.get("branch")?,
        ours: row.get("ours")?,
        removal: row.get("removal")?,
        created_at: row.get("created_at")?,
        removed_at: row.get("removed_at")?,
    })
}

fn project_from_row(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: ProjectId(row.get("id")?),
        name: row.get("name")?,
        path: PathBuf::from(row.get::<_, String>("path")?),
        main_checkout: row.get("checkout_id")?,
        color: row.get("color")?,
        icon: row
            .get::<_, Option<String>>("icon_path")?
            .map_or(ProjectIcon::Auto, |path| ProjectIcon::Custom(path.into())),
        pinned: row.get("pinned")?,
        added_at: row.get("added_at")?,
        opened_at: row.get("opened_at")?,
        removed_at: row.get("removed_at")?,
    })
}

fn to_json(value: &impl Serialize) -> Result<String, SessionError> {
    Ok(serde_json::to_string(value).map_err(std::io::Error::from)?)
}

/// The rows of `query`, an id and JSON each. A row that can't be read as `T`
/// is left out: a layout is not worth failing to start over.
fn read_json<I: rusqlite::types::FromSql, T: DeserializeOwned>(
    connection: &Connection,
    query: &str,
) -> Result<impl Iterator<Item = (I, T)>, SessionError> {
    let rows = connection
        .prepare(query)?
        .query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?
        .collect::<Result<Vec<(I, String)>, _>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, json)| Some((id, serde_json::from_str(&json).ok()?))))
}
