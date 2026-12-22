//! Times history on a real repo: the first page, a deep page, a path filter,
//! a text search, a commit's detail, and (given a path) blame and file
//! history. Run with a release build:
//!
//! `cargo run --release --example log_timing --manifest-path crates/git/Cargo.toml -- <repo folder> [path]`

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Instant;

use git::{
    BlameTarget, LogFilter, LogQuery, open, read_blame, read_commit, read_file_history, read_log,
};

fn main() {
    let mut args = std::env::args().skip(1);
    let folder = args.next().expect("a repo folder");
    let path = args.next();
    let info = open(folder.as_ref()).unwrap().expect("a repo");

    let time = |label: &str, query: LogQuery| {
        let start = Instant::now();
        let page = read_log(&info, &query).unwrap();
        println!(
            "{label:<28} {:>4} commits in {:>7.1} ms",
            page.commits.len(),
            start.elapsed().as_secs_f64() * 1e3
        );
        page
    };

    let first = time("first page (200)", LogQuery::default());
    time(
        "page at skip 10_000",
        LogQuery {
            skip: 10_000,
            ..LogQuery::default()
        },
    );
    time(
        "search \"number 123\"",
        LogQuery {
            filter: LogFilter {
                query: Some("number 123".into()),
                ..LogFilter::default()
            },
            ..LogQuery::default()
        },
    );
    if let Some(path) = path {
        time(
            "path filter, first page",
            LogQuery {
                filter: LogFilter {
                    path: Some(path),
                    ..LogFilter::default()
                },
                ..LogQuery::default()
            },
        );
    }
    let start = Instant::now();
    read_commit(&info, first.commits[0].id).unwrap();
    println!(
        "{:<28} {:>7.1} ms",
        "commit detail",
        start.elapsed().as_secs_f64() * 1e3
    );

    if let Some(path) = std::env::args().nth(2) {
        let start = Instant::now();
        let blame = read_blame(&info, &path, BlameTarget::Head).unwrap();
        println!(
            "{:<28} {:>7.1} ms ({} hunks)",
            "blame at HEAD",
            start.elapsed().as_secs_f64() * 1e3,
            blame.hunks.len()
        );
        let start = Instant::now();
        let page = read_file_history(&info, &path, 0, 200, None).unwrap();
        println!(
            "{:<28} {:>7.1} ms ({} commits)",
            "file history, first page",
            start.elapsed().as_secs_f64() * 1e3,
            page.entries.len()
        );
    }
}
