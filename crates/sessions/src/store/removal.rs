//! Deleting for good: chats, the projects they are in, the pictures nothing
//! shows anymore, and the room all that took.

use projects::ProjectId;
use rusqlite::{Connection, OptionalExtension as _, params};

use super::rows::all;
use super::{SessionError, SessionStore};

/// Pages the file may hold in reserve. What is written next takes them.
const SPARE_PAGES: i64 = 1024;
/// How many of the others are given back at a time.
const PAGES_AT_ONCE: i64 = 256;

impl SessionStore {
    /// Permanently removes an openAE conversation, its rows and the pictures
    /// only it shows. This never deletes anything on a provider: native
    /// sessions remain there and may reappear through discovery.
    pub fn purge_conversation(&self, id: &str) -> Result<bool, SessionError> {
        let (deleted, pictures) = delete_chat(&mut self.connection.lock(), id)?;
        for name in pictures {
            host::pictures::delete(&name);
        }
        Ok(deleted)
    }

    /// How many chats `project` has, those in the trash too.
    pub fn count_chats(&self, project: &ProjectId) -> Result<usize, SessionError> {
        let count: i64 = self.connection.lock().query_row(
            "SELECT COUNT(*) FROM chats WHERE project_id = ?1",
            params![project.as_str()],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or_default())
    }

    /// Gives up a project and its chats. It is gone from now on, and its
    /// folder can be a new project; [`Self::clear_away`] deletes the rest.
    pub fn give_up_project(&self, project: &ProjectId) -> Result<(), SessionError> {
        let mut connection = self.connection.lock();
        let tx = connection.transaction()?;
        tx.execute(
            "UPDATE projects SET deleting = 1 WHERE id = ?1",
            params![project.as_str()],
        )?;
        tx.execute(
            "UPDATE checkouts SET path_key = 'gone:' || id WHERE project_id = ?1",
            params![project.as_str()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes the next piece of what was given up, or makes the file a bit
    /// smaller. Returns whether there is more to do. In pieces, so that others
    /// needn't wait for all of it.
    pub fn clear_away(&self) -> Result<bool, SessionError> {
        let next: Option<(String, Option<String>)> = self
            .connection
            .lock()
            .prepare_cached(
                "SELECT p.id, (SELECT id FROM chats WHERE project_id = p.id LIMIT 1)
                 FROM projects p WHERE p.deleting = 1 LIMIT 1",
            )?
            .query_row([], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        match next {
            Some((_, Some(chat))) => self.purge_conversation(&chat),
            Some((project, None)) => {
                let connection = self.connection.lock();
                let gone =
                    connection.execute("DELETE FROM projects WHERE id = ?1", params![project])?;
                Ok(gone > 0)
            }
            None => {
                let connection = self.connection.lock();
                let more = shrink(&connection)?;
                if !more {
                    // Until then the file and its log still hold what is gone.
                    connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
                }
                Ok(more)
            }
        }
    }

    /// Deletes those of `pictures` that no message shows, nor one that wasn't
    /// sent yet has.
    pub fn delete_unused_pictures(&self, pictures: &[String]) -> Result<(), SessionError> {
        for name in pictures {
            let used: bool = self
                .connection
                .lock()
                .prepare_cached(
                    "SELECT EXISTS (SELECT 1 FROM message_files WHERE name = ?1)
                         OR EXISTS (SELECT 1 FROM drafts
                                    WHERE instr(files, ?1) > 0 OR instr(text, ?1) > 0)",
                )?
                .query_row(params![name], |row| row.get(0))?;
            if !used {
                host::pictures::delete(name);
            }
        }
        Ok(())
    }
}

/// Deletes a chat. Returns whether there was one, and the pictures that only
/// it had.
fn delete_chat(connection: &mut Connection, id: &str) -> Result<(bool, Vec<String>), SessionError> {
    let tx = connection.transaction()?;
    // Children are removed before their parent explicitly. SQLite does not
    // always chain two cascades, and a picture may be shared by both.
    let children: Vec<String> = all(tx
        .prepare_cached("SELECT child_chat_id FROM delegations WHERE parent_chat_id = ?1")?
        .query_map(params![id], |row| row.get(0))?)?;
    let mut doomed = children.clone();
    doomed.push(id.to_owned());
    let marks = vec!["?"; doomed.len()].join(", ");
    let pictures = all(tx
        .prepare_cached(&format!(
            "SELECT DISTINCT f.name
             FROM messages m JOIN message_files f ON f.message_id = m.id
             WHERE m.chat_id IN ({marks})
               AND NOT EXISTS (
                 SELECT 1 FROM message_files other JOIN messages o ON o.id = other.message_id
                 WHERE other.name = f.name AND o.chat_id NOT IN ({marks}))
             AND NOT EXISTS (
                 SELECT 1 FROM drafts d WHERE d.chat_id NOT IN ({marks})
                 AND (instr(d.files, f.name) > 0 OR instr(d.text, f.name) > 0))"
        ))?
        .query_map(
            rusqlite::params_from_iter(doomed.iter().chain(&doomed).chain(&doomed)),
            |row| row.get(0),
        )?)?;
    for child in &children {
        tx.execute("DELETE FROM chats WHERE id = ?1", params![child])?;
    }
    let deleted = tx.execute("DELETE FROM chats WHERE id = ?1", params![id])?;
    tx.commit()?;
    Ok((deleted > 0, pictures))
}

/// Gives some of the room that nothing needs back to the disk. Returns whether
/// there is more of it.
fn shrink(connection: &Connection) -> Result<bool, SessionError> {
    let free = || connection.pragma_query_value(None, "freelist_count", |row| row.get::<_, i64>(0));
    let before = free()?;
    if before <= SPARE_PAGES {
        return Ok(false);
    }
    // It frees one page a step.
    let mut vacuum = connection.prepare(&format!("PRAGMA incremental_vacuum({PAGES_AT_ONCE})"))?;
    let mut steps = vacuum.query([])?;
    while steps.next()?.is_some() {}
    let after = free()?;
    Ok(after < before && after > SPARE_PAGES)
}
