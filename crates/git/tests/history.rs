//! The log, commit detail and compare against real repos that the `git` CLI
//! builds in temp folders. Every commit gets its own timestamp, so "newest
//! first" has one right answer.

mod common;

use std::path::Path;

use assert_fs::TempDir;
use common::{commit_as, commit_at, git, info, new_repo, run, write};
use git::{
    Change, CommitSummary, DecorationKind, LogFilter, LogQuery, LogStart, compare, read_commit,
    read_log,
};

fn commit(dir: &Path, message: &str, t: u32) -> String {
    commit_at(dir, message, t)
}

fn ids(commits: &[CommitSummary]) -> Vec<String> {
    commits.iter().map(|c| c.id.hex()).collect()
}

fn subjects(commits: &[CommitSummary]) -> Vec<&str> {
    commits.iter().map(|c| c.subject.as_str()).collect()
}

fn log(dir: &Path, start: LogStart, filter: LogFilter) -> Vec<CommitSummary> {
    let query = LogQuery {
        start,
        filter,
        ..LogQuery::default()
    };
    read_log(&info(dir), &query).expect("log reads").commits
}

#[test]
fn pages_of_ten_through_twenty_five_commits() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    for n in 0..25 {
        write(root, "count.txt", format!("{n}\n"));
        commit(root, &format!("commit {n}"), n);
    }
    let expected: Vec<String> = git(root, &["log", "--format=%H"])
        .lines()
        .map(str::to_owned)
        .collect();
    let info = info(root);

    let mut query = LogQuery {
        limit: 10,
        ..LogQuery::default()
    };
    let mut seen = Vec::new();
    let mut sizes = Vec::new();
    loop {
        let page = read_log(&info, &query).unwrap();
        sizes.push(page.commits.len());
        seen.extend(ids(&page.commits));
        match query.next(&page) {
            Some(next) => query = next,
            None => break,
        }
    }
    assert_eq!(sizes, [10, 10, 5]);
    assert_eq!(seen, expected);
}

/// Every page of `query`, walked with the cursor (`resume`) or by skipping.
fn all_pages(info: &git::RepoInfo, mut query: LogQuery, resume: bool) -> Vec<Vec<String>> {
    let mut pages = Vec::new();
    loop {
        let page = read_log(info, &query).expect("read a page of the log");
        pages.push(ids(&page.commits));
        match query.next(&page) {
            Some(mut next) => {
                if !resume {
                    next.resume = None;
                }
                query = next;
            }
            None => break,
        }
    }
    pages
}

#[test]
fn resumed_pages_match_one_full_read_through_merges_and_filters() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    // Two branches growing side by side, merged twice: the walk's frontier
    // holds both lines between pages.
    let mut t = 0;
    let mut step = |root: &Path, file: &str, message: &str| {
        write(root, file, format!("{message}\n"));
        commit(root, message, t);
        t += 1;
    };
    step(root, "base.txt", "base");
    git(root, &["checkout", "-b", "side"]);
    for n in 0..7 {
        step(root, "side.txt", &format!("side {n}"));
    }
    git(root, &["checkout", "-"]);
    for n in 0..7 {
        step(root, "main.txt", &format!("main {n}"));
        if n == 3 {
            git(root, &["merge", "--no-edit", "--no-ff", "side"]);
        }
    }
    git(root, &["checkout", "side"]);
    for n in 7..11 {
        step(root, "side.txt", &format!("side {n}"));
    }
    git(root, &["checkout", "-"]);
    git(root, &["merge", "--no-edit", "--no-ff", "side"]);
    let info = info(root);

    for (start, filter) in [
        (LogStart::Head, LogFilter::default()),
        (LogStart::AllRefs, LogFilter::default()),
        (
            LogStart::Head,
            LogFilter {
                query: Some("side".into()),
                ..LogFilter::default()
            },
        ),
    ] {
        let whole = LogQuery {
            start,
            filter: filter.clone(),
            limit: 1000,
            ..LogQuery::default()
        };
        let expected: Vec<String> = all_pages(&info, whole, true).concat();
        let paged = LogQuery {
            start,
            filter,
            limit: 3,
            ..LogQuery::default()
        };
        let resumed = all_pages(&info, paged.clone(), true);
        let skipped = all_pages(&info, paged, false);
        assert!(resumed.iter().all(|page| page.len() <= 3));
        assert_eq!(resumed.concat(), expected, "{start:?}");
        assert_eq!(skipped, resumed, "{start:?}");
    }
}

#[test]
fn labels_for_branches_remote_branches_tags_and_detached_head() {
    let parent = TempDir::new().unwrap();
    let source = parent.path().join("source");
    new_repo(&source);
    write(&source, "a.txt", "a\n");
    commit(&source, "first", 1);
    git(parent.path(), &["clone", "-q", "source", "clone"]);
    let clone = parent.path().join("clone");
    write(&clone, "a.txt", "b\n");
    let second = commit(&clone, "second", 2);
    git(&clone, &["branch", "feature"]);
    git(&clone, &["tag", "v1"]);

    let commits = log(&clone, LogStart::Head, LogFilter::default());
    let labels = |c: &CommitSummary| {
        c.decorations
            .iter()
            .map(|d| (d.kind, d.name.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        labels(&commits[0]),
        [
            (DecorationKind::Branch { is_head: true }, "main".to_owned()),
            (
                DecorationKind::Branch { is_head: false },
                "feature".to_owned()
            ),
            (DecorationKind::Tag, "v1".to_owned()),
        ]
    );
    assert_eq!(
        labels(&commits[1]),
        [(DecorationKind::RemoteBranch, "origin/main".to_owned())]
    );

    git(&clone, &["checkout", "-q", "--detach", "HEAD~1"]);
    let commits = log(&clone, LogStart::AllRefs, LogFilter::default());
    assert_eq!(commits[0].id.hex(), second);
    assert_eq!(
        commits[0].decorations[0].kind,
        DecorationKind::Branch { is_head: false }
    );
    assert_eq!(commits[1].decorations[0].kind, DecorationKind::Head);
    assert_eq!(commits[1].decorations[0].name, "HEAD");
}

#[test]
fn all_refs_finds_commits_only_another_branch_has() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    commit(root, "base", 1);
    git(root, &["checkout", "-q", "-b", "side"]);
    commit(root, "only on side", 2);
    git(root, &["checkout", "-q", "main"]);

    assert_eq!(
        subjects(&log(root, LogStart::Head, LogFilter::default())),
        ["base"]
    );
    assert_eq!(
        subjects(&log(root, LogStart::AllRefs, LogFilter::default())),
        ["only on side", "base"]
    );
}

#[test]
fn filters_by_query_author_and_short_id() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    commit_as(root, "Add login form", 1, "Alice Smith");
    let fix = commit_as(root, "Fix crash on startup", 2, "Bob Jones");
    commit_as(root, "Login: remember me", 3, "Alice Smith");

    let by = |filter: LogFilter| {
        subjects(&log(root, LogStart::Head, filter))
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
    };
    let query = |q: &str| LogFilter {
        query: Some(q.into()),
        ..LogFilter::default()
    };
    assert_eq!(
        by(query("LOGIN")),
        ["Login: remember me", "Add login form"],
        "message, any case"
    );
    assert_eq!(
        by(query("bob")),
        ["Fix crash on startup"],
        "author through the query"
    );
    assert_eq!(by(query(&fix[..7])), ["Fix crash on startup"], "a short id");
    let author = LogFilter {
        author: Some("alice".into()),
        ..LogFilter::default()
    };
    assert_eq!(by(author), ["Login: remember me", "Add login form"]);
    let both = LogFilter {
        query: Some("login".into()),
        author: Some("bob".into()),
        path: None,
    };
    assert!(by(both).is_empty(), "every set field must match");
}

#[test]
fn the_path_filter_follows_git_log_and_skips_a_merge_that_only_brought_it_in() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    write(root, "src/a.rs", "fn a() {}\n");
    write(root, "b.txt", "1\n");
    commit(root, "add a", 1);
    write(root, "b.txt", "2\n");
    commit(root, "edit b", 2);
    git(root, &["checkout", "-q", "-b", "side"]);
    write(root, "src/a.rs", "fn a() { side() }\n");
    commit(root, "edit a on side", 3);
    git(root, &["checkout", "-q", "main"]);
    write(root, "b.txt", "3\n");
    commit(root, "edit b again", 4);
    git(root, &["merge", "-q", "--no-ff", "--no-edit", "side"]);

    let on_path = |path: &str| {
        let filter = LogFilter {
            path: Some(path.into()),
            ..LogFilter::default()
        };
        subjects(&log(root, LogStart::Head, filter))
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(on_path("src/a.rs"), ["edit a on side", "add a"]);
    assert_eq!(
        on_path("src"),
        ["edit a on side", "add a"],
        "a folder works too"
    );
    assert_eq!(on_path("b.txt"), ["edit b again", "edit b", "add a"]);
    assert!(on_path("missing.txt").is_empty());
}

#[test]
fn a_wide_commits_line_counts_match_git_numstat() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    // Enough files to be counted on several threads.
    let text = |n: usize, edit: usize| -> String {
        (0..40)
            .map(|line| {
                if line % (edit + 2) == 0 {
                    format!("line {line} of {n}, edited\n")
                } else {
                    format!("line {line} of {n}\n")
                }
            })
            .collect()
    };
    for n in 0..150 {
        write(root, &format!("d{}/f{n}.txt", n % 7), text(n, 1000));
    }
    commit(root, "base", 1);
    for n in 0..150 {
        let path = format!("d{}/f{n}.txt", n % 7);
        match n % 5 {
            0 => std::fs::remove_file(root.join(&path)).unwrap(),
            1 => write(root, &format!("new/g{n}.txt"), text(n, n % 4)),
            _ => write(root, &path, text(n, n % 6)),
        }
    }
    commit(root, "wide", 2);

    let head = info(root).head.commit().unwrap();
    let detail = read_commit(&info(root), head).unwrap();
    let ours: Vec<String> = detail
        .diff
        .files
        .iter()
        .map(|f| format!("{}\t{}\t{}", f.additions, f.deletions, f.path))
        .collect();
    let numstat = git(
        root,
        &["show", "--numstat", "--format=", "--no-renames", "HEAD"],
    );
    let mut theirs: Vec<String> = numstat.lines().map(str::to_owned).collect();
    theirs.sort_by(|a, b| a.rsplit('\t').next().cmp(&b.rsplit('\t').next()));
    assert!(ours.len() > 100, "{} files", ours.len());
    assert_eq!(ours, theirs);
}

#[test]
fn a_root_commit_shows_everything_added() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    write(root, "a.txt", "1\n2\n3\n");
    write(root, "dir/b.txt", "x\n");
    let first = commit(root, "first\n\nWith a body.", 1);

    let head = info(root).head.commit().unwrap();
    assert_eq!(head.hex(), first);
    let detail = read_commit(&info(root), head).unwrap();
    assert_eq!(detail.message, "first\n\nWith a body.");
    assert_eq!(detail.summary.subject, "first");
    assert!(detail.summary.parents.is_empty());
    let files: Vec<_> = detail
        .diff
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.change, f.additions))
        .collect();
    assert_eq!(
        files,
        [("a.txt", Change::Added, 3), ("dir/b.txt", Change::Added, 1)]
    );
    assert_eq!(detail.diff.stats.additions, 4);
}

#[test]
fn a_merge_commit_shows_its_first_parent_diff() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    write(root, "a.txt", "a\n");
    write(root, "b.txt", "b\n");
    commit(root, "base", 1);
    git(root, &["checkout", "-q", "-b", "side"]);
    write(root, "a.txt", "a from side\n");
    commit(root, "side", 2);
    git(root, &["checkout", "-q", "main"]);
    write(root, "b.txt", "b on main\n");
    commit(root, "main", 3);
    run(
        root,
        &["merge", "-q", "--no-ff", "--no-edit", "side"],
        false,
    );

    let info = info(root);
    let merge = info.head.commit().unwrap();
    let detail = read_commit(&info, merge).unwrap();
    assert!(detail.summary.is_merge());
    let files: Vec<_> = detail
        .diff
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.change))
        .collect();
    assert_eq!(
        files,
        [("a.txt", Change::Modified)],
        "what the merge brought into main"
    );
}

#[test]
fn compare_counts_every_kind_of_change() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    new_repo(root);
    write(root, "edit.txt", "1\n2\n3\n");
    write(root, "gone.txt", "bye\nbye\n");
    write(
        root,
        "old-name.txt",
        "a file long enough\nto be recognised\nas the same file\nafter a move\n",
    );
    write(root, "image.bin", [0u8, 1, 2, 3]);
    let before = commit(root, "before", 1);
    write(root, "edit.txt", "1\ntwo\n3\n4\n");
    std::fs::remove_file(root.join("gone.txt")).unwrap();
    std::fs::rename(root.join("old-name.txt"), root.join("new-name.txt")).unwrap();
    write(root, "image.bin", [0u8, 9, 9]);
    write(root, "fresh.txt", "new\n");
    let after = commit(root, "after", 2);

    let info = info(root);
    let log = read_log(&info, &LogQuery::default()).unwrap();
    let to = log.commits[0].id;
    let from = log.commits[1].id;
    assert_eq!((to.hex(), from.hex()), (after, before));

    let diff = compare(&info, from, to).unwrap();
    let files: Vec<_> = diff
        .files
        .iter()
        .map(|f| {
            (
                f.path.as_str(),
                f.original_path.as_deref(),
                f.change,
                f.additions,
                f.deletions,
                f.binary,
            )
        })
        .collect();
    assert_eq!(
        files,
        [
            ("edit.txt", None, Change::Modified, 2, 1, false),
            ("fresh.txt", None, Change::Added, 1, 0, false),
            ("gone.txt", None, Change::Deleted, 0, 2, false),
            ("image.bin", None, Change::Modified, 0, 0, true),
            (
                "new-name.txt",
                Some("old-name.txt"),
                Change::Renamed,
                0,
                0,
                false
            ),
        ]
    );
    let stats = diff.stats;
    assert_eq!(
        (stats.files, stats.additions, stats.deletions, stats.renames),
        (5, 3, 3, 1)
    );
}
