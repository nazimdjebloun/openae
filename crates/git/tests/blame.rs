//! Blame and file history against real repos that the `git` CLI builds in
//! temp folders.

mod common;

use std::path::Path;

use assert_fs::TempDir;
use common::{commit_at, git, info, new_repo, write};
use git::{
    Blame, BlameTarget, Change, CommitId, FileHistoryEntry, read_blame, read_file_history,
    read_head_blame, read_log,
};

/// Each line's commit as a full hex id, or `-` when not committed.
fn per_line(blame: &Blame) -> Vec<String> {
    let mut lines = Vec::new();
    for hunk in &blame.hunks {
        for _ in 0..hunk.len {
            lines.push(hunk.commit.map_or_else(|| "-".to_owned(), |c| c.hex()));
        }
    }
    assert_eq!(lines.len(), blame.line_count, "hunks cover every line once");
    lines
}

/// The `CommitId` of a hex id, found through the log.
fn commit_id(dir: &Path, hex: &str) -> CommitId {
    let log = read_log(&info(dir), &Default::default()).expect("log reads");
    log.commits
        .iter()
        .map(|c| c.id)
        .find(|id| id.hex() == hex)
        .expect("the commit is in the log")
}

#[test]
fn each_line_names_the_commit_that_last_changed_it() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    write(root, "f.txt", "a\nb\nc\n");
    let c1 = commit_at(root, "first", 1);
    write(root, "f.txt", "a\nB\nc\n");
    let c2 = commit_at(root, "change b", 2);
    write(root, "f.txt", "a\nB\nc\nd\n");
    let c3 = commit_at(root, "add d", 3);

    let blame = read_blame(&info(root), "f.txt", BlameTarget::Head).unwrap();
    assert_eq!(per_line(&blame), [c1.as_str(), &c2, &c1, &c3]);
    let line1 = blame.at(1).unwrap();
    assert_eq!(
        blame.commit_of(line1).map(|c| c.subject.as_str()),
        Some("change b")
    );
    assert_eq!(blame.commits.len(), 3);

    // The same file as the second commit left it.
    let older = read_blame(
        &info(root),
        "f.txt",
        BlameTarget::Commit(commit_id(root, &c2)),
    )
    .unwrap();
    assert_eq!(per_line(&older), [c1.as_str(), &c2, &c1]);
}

#[test]
fn blame_follows_a_rename_and_names_the_old_path() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    write(root, "old.txt", "one\ntwo\nthree\nfour\n");
    let c1 = commit_at(root, "add", 1);
    git(root, &["mv", "old.txt", "new.txt"]);
    commit_at(root, "rename", 2);
    write(root, "new.txt", "one\ntwo\nthree\nFOUR\n");
    let c3 = commit_at(root, "edit", 3);

    let blame = read_blame(&info(root), "new.txt", BlameTarget::Head).unwrap();
    assert_eq!(per_line(&blame), [c1.as_str(), &c1, &c1, &c3]);
    assert_eq!(blame.hunks[0].original_path.as_deref(), Some("old.txt"));
    assert_eq!(blame.hunks.last().unwrap().original_path, None);
}

#[test]
fn working_copy_blame_marks_new_and_edited_lines_as_uncommitted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    write(root, "f.txt", "a\nb\nc\n");
    let c1 = commit_at(root, "first", 1);
    write(root, "f.txt", "a\ninserted\nb\nc changed\n");

    let blame = read_blame(&info(root), "f.txt", BlameTarget::WorkingCopy).unwrap();
    assert_eq!(per_line(&blame), [c1.as_str(), "-", c1.as_str(), "-"]);
    // `b` moved down a line on disk but is line 1 in the commit.
    let b = blame.at(2).unwrap();
    assert_eq!((b.start, b.original_start), (2, 1));
}

#[test]
fn working_copy_blame_ignores_crlf_line_endings() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    write(root, "f.txt", "a\nb\nc\n");
    let c1 = commit_at(root, "first", 1);
    write(root, "f.txt", "a\r\nb\r\nnew\r\nc\r\n");

    let blame = read_blame(&info(root), "f.txt", BlameTarget::WorkingCopy).unwrap();
    assert_eq!(per_line(&blame), [c1.as_str(), &c1, "-", &c1]);
}

#[test]
fn an_untracked_file_is_all_uncommitted() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    write(root, "other.txt", "x\n");
    commit_at(root, "first", 1);
    write(root, "fresh.txt", "1\n2\n3\n");

    let blame = read_blame(&info(root), "fresh.txt", BlameTarget::WorkingCopy).unwrap();
    assert_eq!(per_line(&blame), ["-", "-", "-"]);
    assert!(blame.commits.is_empty());
}

#[test]
fn head_blame_maps_onto_any_text_of_the_file() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    write(root, "f.txt", "a\nb\nc\n");
    let c1 = commit_at(root, "first", 1);
    write(root, "f.txt", "a\nb\nc changed\n");
    let c2 = commit_at(root, "second", 2);

    let head = read_head_blame(&info(root), "f.txt")
        .unwrap()
        .expect("f.txt is in HEAD");
    assert_eq!(per_line(&head.blame), [c1.as_str(), &c1, &c2]);
    // An inserted and an edited line; the file on disk plays no part.
    let edited = head.onto(b"a\nnew\nb edited\nc changed\n");
    assert_eq!(per_line(&edited), [c1.as_str(), "-", "-", &c2]);
    assert_eq!(edited.commits.len(), 2);
    // CRLF text matches LF lines.
    let crlf = head.onto(b"a\r\nb\r\nc changed\r\n");
    assert_eq!(per_line(&crlf), [c1.as_str(), &c1, &c2]);
    // A line gone from the text drops its commit from the summaries.
    assert_eq!(head.onto(b"c changed\n").commits.len(), 1);
}

#[test]
fn a_file_not_in_head_has_no_head_blame() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    assert_eq!(
        read_head_blame(&info(root), "f.txt").unwrap(),
        None,
        "no commits yet"
    );
    write(root, "f.txt", "a\n");
    commit_at(root, "first", 1);
    write(root, "fresh.txt", "x\n");
    assert_eq!(read_head_blame(&info(root), "fresh.txt").unwrap(), None);
}

fn history(dir: &Path, path: &str) -> Vec<FileHistoryEntry> {
    read_file_history(&info(dir), path, 0, 100, None)
        .expect("history reads")
        .entries
}

fn summary(entries: &[FileHistoryEntry]) -> Vec<(&str, &str, Change, Option<&str>)> {
    entries
        .iter()
        .map(|e| {
            (
                e.commit.subject.as_str(),
                e.path.as_str(),
                e.change,
                e.original_path.as_deref(),
            )
        })
        .collect()
}

#[test]
fn file_history_follows_a_rename() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    renamed_file_repo(root);

    assert_eq!(
        summary(&history(root, "new.txt")),
        [
            ("edit new", "new.txt", Change::Modified, None),
            ("rename", "new.txt", Change::Renamed, Some("old.txt")),
            ("edit old", "old.txt", Change::Modified, None),
            ("add", "old.txt", Change::Added, None),
        ]
    );
}

#[test]
fn resumed_file_history_pages_match_one_full_read_through_a_rename_and_a_merge() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    renamed_file_repo(root);
    // A side branch that edits the file too, merged back.
    git(root, &["checkout", "-q", "-b", "side", "HEAD~2"]);
    write(
        root,
        "new.txt",
        "a long enough file\nto keep its identity\nacross the move\nedited\nside\n",
    );
    commit_at(root, "side edit", 6);
    git(root, &["checkout", "-q", "-"]);
    git(root, &["merge", "-q", "--no-edit", "-s", "ours", "side"]);
    let info = info(root);
    let full = read_file_history(&info, "new.txt", 0, 100, None).unwrap();

    for limit in 1..=3 {
        let mut resumed = Vec::new();
        let mut resume = None;
        loop {
            let page = read_file_history(&info, "new.txt", 0, limit, resume.as_ref()).unwrap();
            assert!(page.entries.len() <= limit);
            resumed.extend(page.entries);
            assert_eq!(page.has_more, page.next.is_some(), "limit {limit}");
            match page.next {
                Some(next) => resume = Some(next),
                None => break,
            }
        }
        assert_eq!(resumed, full.entries, "limit {limit}");
    }
}

/// `old.txt` added and edited, renamed to `new.txt`, an unrelated commit,
/// then `new.txt` edited.
fn renamed_file_repo(root: &Path) {
    new_repo(root);
    write(
        root,
        "old.txt",
        "a long enough file\nto keep its identity\nacross the move\n",
    );
    commit_at(root, "add", 1);
    write(
        root,
        "old.txt",
        "a long enough file\nto keep its identity\nacross the move\nedited\n",
    );
    commit_at(root, "edit old", 2);
    git(root, &["mv", "old.txt", "new.txt"]);
    commit_at(root, "rename", 3);
    write(root, "unrelated.txt", "x\n");
    commit_at(root, "unrelated", 4);
    write(
        root,
        "new.txt",
        "a long enough file\nto keep its identity\nacross the move\nedited\nagain\n",
    );
    commit_at(root, "edit new", 5);
}

#[test]
fn a_deleted_files_history_ends_in_the_delete() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    write(root, "gone.txt", "1\n");
    write(root, "keep.txt", "k\n");
    commit_at(root, "add", 1);
    write(root, "gone.txt", "2\n");
    commit_at(root, "edit", 2);
    std::fs::remove_file(root.join("gone.txt")).unwrap();
    commit_at(root, "delete", 3);

    assert_eq!(
        summary(&history(root, "gone.txt")),
        [
            ("delete", "gone.txt", Change::Deleted, None),
            ("edit", "gone.txt", Change::Modified, None),
            ("add", "gone.txt", Change::Added, None),
        ]
    );
}

#[test]
fn file_history_pages() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    for n in 0..5 {
        write(root, "f.txt", format!("{n}\n"));
        write(root, "noise.txt", format!("{n}\n"));
        commit_at(root, &format!("edit {n}"), n);
    }
    let info = info(root);
    let first = read_file_history(&info, "f.txt", 0, 2, None).unwrap();
    let second = read_file_history(&info, "f.txt", 2, 2, None).unwrap();
    let third = read_file_history(&info, "f.txt", 4, 2, None).unwrap();
    let subjects = |page: &git::FileHistoryPage| {
        page.entries
            .iter()
            .map(|e| e.commit.subject.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (subjects(&first), first.has_more),
        (vec!["edit 4".to_owned(), "edit 3".to_owned()], true)
    );
    assert_eq!(
        (subjects(&second), second.has_more),
        (vec!["edit 2".to_owned(), "edit 1".to_owned()], true)
    );
    assert_eq!(
        (subjects(&third), third.has_more),
        (vec!["edit 0".to_owned()], false)
    );
}
