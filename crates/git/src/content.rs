//! A file as git stores it: in the `HEAD` commit, in the index, or in any
//! commit, as text or, for pictures, as its bytes. The diff tab compares
//! these with each other and with the file on disk.

use std::io;
use std::path::{Path, PathBuf};

use crate::git_status::repo_base;
use files_core::file_content::{self, LoadError};
use gix::bstr::ByteSlice;
use gix::index::entry::Stage;

use crate::repo::CommitId;

/// Which stored version of a file to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileVersion {
    /// The `HEAD` commit's version.
    Head,
    /// The index's version: what the next commit takes. A conflicted path
    /// gives stage 2 ("ours"), as `git show :path` would refuse to.
    Index,
    /// The version in one commit.
    Commit(CommitId),
}

/// The text of `path` (on disk, absolute) at `version` in the repo that
/// holds it, decoded like a file on disk.
///
/// `Ok(None)` when that version has no such file: no repo, no commit yet, an
/// untracked file, a staged deletion, a commit without the path, or a
/// submodule or symlink entry. A
/// binary or oversized blob is an error, as it is for a file tab. Blocking.
pub fn read_file_text(
    path: &Path,
    version: FileVersion,
    max_bytes: u64,
) -> Result<Option<String>, LoadError> {
    let Some((_, bytes)) = read_blob(path, version, max_bytes)? else {
        return Ok(None);
    };
    file_content::decode_text(bytes).map(|decoded| Some(decoded.text))
}

/// Like [`read_file_text`], for a file that isn't text: its bytes. Of a file
/// Git LFS keeps, the file itself rather than the pointer git stores, or
/// [`LoadError::NotDownloaded`] when it isn't here. Blocking.
pub fn read_file_bytes(
    path: &Path,
    version: FileVersion,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, LoadError> {
    let Some((repo, bytes)) = read_blob(path, version, max_bytes)? else {
        return Ok(None);
    };
    let Some(id) = lfs_id(&bytes) else {
        return Ok(Some(bytes));
    };
    let objects = repo.common_dir().join("lfs").join("objects");
    let object = objects.join(&id[..2]).join(&id[2..4]).join(id);
    match file_content::load_bytes(&object, max_bytes) {
        Err(LoadError::Deleted) => Err(LoadError::NotDownloaded),
        read => read.map(Some),
    }
}

/// The id of the file a Git LFS pointer stands for, if `bytes` is one.
fn lfs_id(bytes: &[u8]) -> Option<&str> {
    // Pointers are smaller than this by definition.
    if bytes.len() >= 1024 || !bytes.starts_with(b"version https://git-lfs.github.com/spec/") {
        return None;
    }
    let id = std::str::from_utf8(bytes)
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("oid sha256:"))?
        .trim_end();
    // It names a file: nothing but an id may.
    (id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(id)
}

/// The blob of `path` at `version`, and the repo it is in. `None` as in
/// [`read_file_text`].
fn read_blob(
    path: &Path,
    version: FileVersion,
    max_bytes: u64,
) -> Result<Option<(gix::Repository, Vec<u8>)>, LoadError> {
    let Some(dir) = path.parent() else {
        return Ok(None);
    };
    let repo = match gix::discover(dir) {
        Ok(repo) => repo,
        Err(err) if err.is_not_found() => return Ok(None),
        Err(err) => return Err(io_error(err)),
    };
    let Some(workdir) = repo.workdir() else {
        return Ok(None);
    };
    let base = repo_base(workdir, dir);
    let Some(relative) = path.strip_prefix(&base).ok().map(PathBuf::from) else {
        return Ok(None);
    };
    let id = match version {
        FileVersion::Head => {
            if repo.head().map_err(io_error)?.is_unborn() {
                return Ok(None);
            }
            let tree = repo.head_tree().map_err(io_error)?;
            match tree.lookup_entry_by_path(&relative).map_err(io_error)? {
                Some(entry) if entry.mode().is_blob() => entry.object_id(),
                _ => return Ok(None),
            }
        }
        FileVersion::Commit(commit) => {
            let commit = repo.find_commit(commit.0).map_err(io_error)?;
            let tree = commit.tree().map_err(io_error)?;
            match tree.lookup_entry_by_path(&relative).map_err(io_error)? {
                Some(entry) if entry.mode().is_blob() => entry.object_id(),
                _ => return Ok(None),
            }
        }
        FileVersion::Index => {
            let index = repo.index_or_empty().map_err(io_error)?;
            let key: String = relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            let key = key.as_bytes().as_bstr();
            let entry = index
                .entry_by_path_and_stage(key, Stage::Unconflicted)
                .or_else(|| index.entry_by_path_and_stage(key, Stage::Ours));
            match entry {
                Some(entry)
                    if matches!(
                        entry.mode,
                        gix::index::entry::Mode::FILE | gix::index::entry::Mode::FILE_EXECUTABLE
                    ) && !entry
                        .flags
                        .contains(gix::index::entry::Flags::INTENT_TO_ADD) =>
                {
                    entry.id
                }
                _ => return Ok(None),
            }
        }
    };
    let bytes = repo.find_header(id).map_err(io_error)?.size();
    if bytes > max_bytes {
        return Err(LoadError::TooLarge { bytes });
    }
    let bytes = repo.find_blob(id).map_err(io_error)?.take_data();
    Ok(Some((repo, bytes)))
}

fn io_error(err: impl std::fmt::Display) -> LoadError {
    LoadError::Io(io::Error::other(err.to_string()))
}
