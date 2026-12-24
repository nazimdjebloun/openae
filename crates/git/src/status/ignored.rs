//! Leaving out changes on disk that git ignores, such as a build's output.
//!
//! Finding that out per path is cheap; asking for the status of every path a
//! build wrote is not, in a big work tree.

use std::path::Path;

use gix::bstr::ByteSlice;
use gix::index::entry::Mode;
use gix::worktree::stack::state::ignore::Source;

use super::WorktreeStatus;
use crate::error::GitError;
use crate::repo::read_error;

/// What [`split_ignored`] made of the paths that changed.
#[derive(Debug, Default)]
pub(crate) struct Split {
    /// Those git may have something to say about.
    pub(crate) kept: Vec<String>,
    /// The top folders of the others: ignored, and holding nothing tracked.
    pub(crate) ignored: Vec<String>,
}

/// Takes the ignored paths out of `paths` (repo-relative with `/`). One that
/// is tracked anyway stays, as does one `prev` still lists: it was not
/// ignored then.
pub(crate) fn split_ignored(
    repo: &gix::Repository,
    prev: &WorktreeStatus,
    paths: Vec<String>,
) -> Result<Split, GitError> {
    let Some(workdir) = repo.workdir() else {
        return Ok(Split {
            kept: paths,
            ..Split::default()
        });
    };
    let read_error = read_error(repo, "ignored files");
    let index = repo
        .index_or_empty()
        .map_err(|err| read_error(err.to_string()))?;
    let mut rules = repo
        .excludes(&index, None, Source::WorktreeThenIdMappingIfNotSkipped)
        .map_err(|err| read_error(err.to_string()))?;
    let mut split = Split::default();
    'paths: for path in paths {
        if split.ignored.iter().any(|folder| is_inside(&path, folder)) {
            continue;
        }
        let ends = path.match_indices('/').map(|(at, _)| at);
        for end in ends.chain([path.len()]) {
            let part = &path[..end];
            let name = part.as_bytes().as_bstr();
            // A file, or a submodule with everything in it.
            if index.entry_index_by_path(name).is_ok() {
                break;
            }
            if part.is_empty() || index.path_is_directory(name) {
                continue;
            }
            let folder = end < path.len() || workdir.join(Path::new(part)).is_dir();
            let mode = if folder { Mode::DIR } else { Mode::FILE };
            let ignored = rules
                .at_path(part, Some(mode))
                .map_err(|err| read_error(err.to_string()))?
                .is_excluded();
            if ignored && !lists(prev, part) {
                if folder {
                    split.ignored.push(part.to_owned());
                }
                continue 'paths;
            }
            if ignored {
                break;
            }
        }
        split.kept.push(path);
    }
    Ok(split)
}

/// Whether `path` is `folder` or in it.
fn is_inside(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Whether `status` has an entry for `path` or something in it.
fn lists(status: &WorktreeStatus, path: &str) -> bool {
    let inside = format!("{path}/");
    let first = status
        .files
        .partition_point(|entry| entry.path.as_str() < inside.as_str());
    status.get(path).is_some()
        || status
            .files
            .get(first)
            .is_some_and(|entry| entry.path.starts_with(&inside))
}
