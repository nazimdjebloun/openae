//! The status as `git status` reads it, for big work trees.
//!
//! gix asks the system about every tracked file, one by one. Git lists whole
//! folders where that is quicker (Windows), and asks a file monitor when the
//! user has one set up, so in a big work tree it is well worth the process.
//! In a small one it isn't.

use std::io::Read as _;
use std::path::Path;

use gix::bstr::ByteSlice;
use gix::index::entry::Mode;

use super::{BlobId, Change, Conflict, FileEntry, Files, WorktreeStatus, modified};
use crate::cli::run_git_bytes;
use crate::error::GitError;

/// With this many files in the index, git is quicker.
const BIG: u32 = 20_000;

/// Whether the index at `index` lists enough files for git to be quicker.
/// Its header has the number: nothing else is read.
pub(super) fn is_big(index: &Path) -> bool {
    let mut header = [0; 12];
    let read = std::fs::File::open(index).and_then(|mut file| file.read_exact(&mut header));
    let [b'D', b'I', b'R', b'C', _, _, _, _, count @ ..] = header else {
        return false;
    };
    read.is_ok() && u32::from_be_bytes(count) >= BIG
}

/// The status of the work tree at `workdir`. Leaves the index alone: this
/// runs next to an agent's own git.
pub(super) fn read(workdir: &Path) -> Result<WorktreeStatus, GitError> {
    let args = [
        "--no-optional-locks",
        "status",
        "--porcelain=v2",
        "-z",
        "--untracked-files=all",
    ];
    let out = run_git_bytes(workdir, &args, None)?;
    parse(&out).ok_or_else(|| GitError::Read {
        path: workdir.to_path_buf(),
        what: "status",
        message: "git's answer makes no sense".into(),
    })
}

/// Reads `git status --porcelain=v2 -z`; None when something in it isn't as
/// documented.
fn parse(out: &[u8]) -> Option<WorktreeStatus> {
    let mut files = Files::default();
    let mut records = out.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        let Some((kind, rest)) = record.split_first() else {
            continue;
        };
        let rest = rest.strip_prefix(b" ")?;
        match kind {
            b'1' => {
                let (fields, path) = fields::<7>(rest)?;
                changed(files.entry(path.as_bstr()), &fields)?;
            }
            b'2' => {
                let (fields, path) = fields::<8>(rest)?;
                let from = records.next()?.to_str_lossy().into_owned();
                let entry = files.entry(path.as_bstr());
                changed(entry, fields.first_chunk()?)?;
                entry.original_path = Some(from);
            }
            b'u' => {
                let (fields, path) = fields::<9>(rest)?;
                let entry = files.entry(path.as_bstr());
                entry.conflict = Some(conflict(fields[0])?);
                entry.submodule = fields[1].starts_with('S');
            }
            b'?' => {
                // A repo of its own has a slash after it.
                let path = rest.strip_suffix(b"/").unwrap_or(rest);
                files.entry(path.as_bstr()).untracked = true;
            }
            b'!' | b'#' => {}
            _ => return None,
        }
    }
    Some(files.finish())
}

/// The first `N` fields, each with a space after it, and the path they are
/// about.
fn fields<const N: usize>(mut record: &[u8]) -> Option<([&str; N], &[u8])> {
    let mut fields = [""; N];
    for field in &mut fields {
        let (value, rest) = record.split_once_str(" ")?;
        *field = value.to_str().ok()?;
        record = rest;
    }
    Some((fields, record))
}

/// `<XY> <sub> <mH> <mI> <mW> <hH> <hI>`: both sides, what kind of submodule,
/// the modes in `HEAD`, the index and the work tree, and the blobs in the
/// first two.
fn changed(entry: &mut FileEntry, fields: &[&str; 7]) -> Option<()> {
    let [sides, submodule, in_head, in_index, on_disk, _, blob] = *fields;
    let mode = |octal| Some(Mode::from_bits_retain(u32::from_str_radix(octal, 8).ok()?));
    let (in_head, in_index, on_disk) = (mode(in_head)?, mode(in_index)?, mode(on_disk)?);
    let mut sides = sides.chars();
    let (staged, unstaged) = (change(sides.next()?)?, change(sides.next()?)?);
    let mode_change = |kind, before, after| match kind {
        Some(Change::Modified) => modified(before, after).1,
        Some(Change::Renamed | Change::Copied) => before != after,
        _ => false,
    };
    entry.staged = staged;
    entry.staged_mode_change = mode_change(staged, in_head, in_index);
    entry.unstaged = unstaged;
    entry.unstaged_mode_change = mode_change(unstaged, in_index, on_disk);
    entry.submodule = submodule.starts_with('S');
    // Nothing is in the index of a file deleted there, or only announced
    // with `git add -N`.
    let blob = gix::ObjectId::from_hex(blob.as_bytes()).ok()?;
    if staged != Some(Change::Deleted) && unstaged != Some(Change::Added) {
        entry.index_blob = Some(BlobId(blob));
    }
    Some(())
}

/// One letter of a status; the outer None is for one that isn't known.
fn change(letter: char) -> Option<Option<Change>> {
    Some(Some(match letter {
        '.' => return Some(None),
        'M' => Change::Modified,
        'T' => Change::TypeChanged,
        'A' => Change::Added,
        'D' => Change::Deleted,
        'R' => Change::Renamed,
        'C' => Change::Copied,
        _ => return None,
    }))
}

fn conflict(sides: &str) -> Option<Conflict> {
    Some(match sides {
        "UU" => Conflict::BothModified,
        "AA" => Conflict::BothAdded,
        "DD" => Conflict::BothDeleted,
        "AU" => Conflict::AddedByUs,
        "UA" => Conflict::AddedByThem,
        "DU" => Conflict::DeletedByUs,
        "UD" => Conflict::DeletedByThem,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{is_big, parse};

    #[test]
    fn what_makes_no_sense_is_not_taken_for_a_clean_tree() {
        assert!(parse(b"").is_some_and(|status| status.is_clean()));
        assert!(parse(b"1 M. N... 100644\0").is_none());
        assert!(parse(b"x something\0").is_none());
        assert!(parse(b"fatal: no\0").is_none());
    }

    #[test]
    fn the_index_header_says_how_big_the_work_tree_is() {
        let dir = assert_fs::TempDir::new().expect("temp dir");
        let index = dir.path().join("index");
        assert!(!is_big(&index));
        std::fs::write(&index, b"DIRC\0\0\0\x02\0\0\0\x02rest").expect("write");
        assert!(!is_big(&index));
        std::fs::write(&index, b"DIRC\0\0\0\x02\0\x01\x86\xa0rest").expect("write");
        assert!(is_big(&index));
    }
}
