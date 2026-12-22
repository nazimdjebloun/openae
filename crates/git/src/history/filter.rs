//! Which commits a [`LogFilter`] keeps: message text, author or committer,
//! and commits that change a path.
//!
//! [`LogFilter`]: super::LogFilter

use gix::bstr::ByteSlice;

use super::entry_at;
use crate::LogFilter;

/// A [`LogFilter`] with its text lowered once.
pub(super) struct Matcher {
    pub(super) query: Option<String>,
    pub(super) author: Option<String>,
    pub(super) path: Option<String>,
}

impl Matcher {
    pub(super) fn new(filter: &LogFilter) -> Self {
        let lower = |s: &Option<String>| {
            s.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase)
        };
        Self {
            query: lower(&filter.query),
            author: lower(&filter.author),
            path: filter
                .path
                .as_deref()
                .map(|p| p.trim_matches('/').to_owned())
                .filter(|p| !p.is_empty()),
        }
    }

    pub(super) fn matches(
        &self,
        repo: &gix::Repository,
        commit: &gix::Commit<'_>,
    ) -> Result<bool, String> {
        if let Some(author) = &self.author {
            let sig = commit.author().map_err(|err| err.to_string())?;
            if !person_matches(&sig, author) {
                return Ok(false);
            }
        }
        if let Some(query) = &self.query {
            let sig = commit.author().map_err(|err| err.to_string())?;
            let message = commit.message_raw_sloppy().to_str_lossy().to_lowercase();
            let id_hit = commit.id.to_string().starts_with(query.as_str());
            if !(id_hit || message.contains(query.as_str()) || person_matches(&sig, query)) {
                return Ok(false);
            }
        }
        if let Some(path) = &self.path {
            return touches(repo, commit, path);
        }
        Ok(true)
    }
}

fn person_matches(sig: &gix::actor::SignatureRef<'_>, lowered: &str) -> bool {
    sig.name.to_str_lossy().to_lowercase().contains(lowered)
        || sig.email.to_str_lossy().to_lowercase().contains(lowered)
}

/// `path` differs from every parent (for a root commit: exists).
fn touches(repo: &gix::Repository, commit: &gix::Commit<'_>, path: &str) -> Result<bool, String> {
    let here = entry_at(commit, path)?;
    let mut parents = commit.parent_ids().peekable();
    if parents.peek().is_none() {
        return Ok(here.is_some());
    }
    for parent in parents {
        let parent = repo
            .find_commit(parent.detach())
            .map_err(|err| err.to_string())?;
        if entry_at(&parent, path)? == here {
            return Ok(false);
        }
    }
    Ok(true)
}
