use super::scoped::collapse;
use super::*;

fn strings(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn collapse_drops_repeats_and_paths_inside_listed_folders() {
    assert_eq!(
        collapse(strings(&["a/b", "a-b", "a", "a/b/c", "z", "z"]), 10),
        strings(&["a", "a-b", "z"])
    );
    assert!(collapse(Vec::new(), 10).is_empty());
    assert_eq!(collapse(strings(&["", "a"]), 10), strings(&[""]));
}

#[test]
fn collapse_moves_the_deepest_paths_up_first() {
    let many: Vec<String> = (0..10).map(|i| format!("target/debug/f{i}")).collect();
    let mut paths = many;
    paths.push("README.md".into());
    assert_eq!(collapse(paths, 4), strings(&["README.md", "target/debug"]));
    // Too many at the top level: everything.
    let top: Vec<String> = (0..5).map(|i| format!("f{i}")).collect();
    assert_eq!(collapse(top, 4), strings(&[""]));
}

fn entry(path: &str, f: impl FnOnce(&mut FileEntry)) -> FileEntry {
    let mut entry = FileEntry {
        path: path.into(),
        ..FileEntry::default()
    };
    f(&mut entry);
    entry
}

#[test]
fn groups_pick_their_files_and_one_file_can_be_in_two() {
    let status = WorktreeStatus {
        files: vec![
            entry("a.rs", |e| e.staged = Some(Change::Modified)),
            entry("b.rs", |e| {
                e.staged = Some(Change::Added);
                e.unstaged = Some(Change::Modified);
            }),
            entry("c.rs", |e| e.untracked = true),
            entry("d.rs", |e| e.conflict = Some(Conflict::BothModified)),
        ],
    };
    let paths =
        |it: &mut dyn Iterator<Item = &FileEntry>| it.map(|f| f.path.clone()).collect::<Vec<_>>();
    assert_eq!(paths(&mut status.staged()), ["a.rs", "b.rs"]);
    assert_eq!(paths(&mut status.unstaged()), ["b.rs"]);
    assert_eq!(paths(&mut status.untracked()), ["c.rs"]);
    assert_eq!(paths(&mut status.conflicts()), ["d.rs"]);
    assert!(!status.is_clean());
    assert_eq!(status.get("c.rs").map(|f| f.untracked), Some(true));
    assert_eq!(status.get("zzz"), None);
}

#[test]
fn mode_changes_and_type_changes() {
    assert_eq!(modified(Mode::FILE, Mode::FILE), (Change::Modified, false));
    assert_eq!(
        modified(Mode::FILE, Mode::FILE_EXECUTABLE),
        (Change::Modified, true)
    );
    assert_eq!(
        modified(Mode::FILE, Mode::SYMLINK),
        (Change::TypeChanged, false)
    );
}

#[test]
fn path_in_joins_with_the_platform_separator() {
    let file = entry("src/deep/x.rs", |_| {});
    assert_eq!(
        file.path_in(Path::new("root")),
        Path::new("root").join("src").join("deep").join("x.rs")
    );
}

/// Big work trees are read by git, the rest by gix; both must say the same.
#[test]
fn git_and_gix_agree() {
    let dir = assert_fs::TempDir::new().expect("temp dir");
    let root = dir.path();
    let git = |args: &[&str]| {
        let who = ["-c", "user.name=openAE", "-c", "user.email=o@example.com"];
        let quiet = ["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"];
        let args = [&who[..], &quiet[..], args].concat();
        crate::cli::run_git(root, &args, None)
    };
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
        std::fs::write(path, text).expect("write");
    };
    git(&["init", "-q", "-b", "main"]).expect("init");
    for name in ["both", "edited", "gone", "gone on disk", "script", "kept"] {
        write(&format!("src/{name}"), &format!("{name}\n"));
    }
    write(
        "src/old name",
        "a file that moves\nwith a few lines\nin it\n",
    );
    write("clash", "one\n");
    write(".gitignore", "out/\n");
    git(&["add", "-A"]).expect("add");
    git(&["commit", "-q", "-m", "first"]).expect("commit");
    git(&["checkout", "-q", "-b", "other"]).expect("branch");
    write("clash", "theirs\n");
    git(&["commit", "-q", "-am", "theirs"]).expect("commit");
    git(&["checkout", "-q", "main"]).expect("back");
    write("clash", "ours\n");
    git(&["commit", "-q", "-am", "ours"]).expect("commit");
    git(&["merge", "-q", "other"]).expect_err("stops on the conflict");

    write("src/both", "staged\n");
    git(&["add", "src/both"]).expect("add");
    write("src/both", "and edited\n");
    write("src/edited", "more\n");
    git(&["rm", "-q", "src/gone"]).expect("rm");
    git(&["rm", "-q", "--cached", "src/kept"]).expect("rm from the index");
    std::fs::remove_file(root.join("src/gone on disk")).expect("remove");
    git(&["mv", "src/old name", "src/ñew name"]).expect("mv");
    git(&["update-index", "--chmod=+x", "src/script"]).expect("chmod");
    write("announced", "soon\n");
    git(&["add", "-N", "announced"]).expect("add -N");
    write("new/deep/file", "new\n");
    write("out/ignored", "x\n");
    write("nested/file", "in a repo of its own\n");
    git(&["init", "-q", "nested"]).expect("init nested");

    let info = crate::open(root).expect("opens").expect("a repo");
    let repo = crate::repo::open_gix(&info).expect("opens");
    let by_gix = super::read_with_gix(&repo).expect("gix reads");
    let by_git = super::porcelain::read(root).expect("git reads");
    assert!(by_gix.files.len() >= 11, "{by_gix:#?}");
    assert_eq!(by_git, by_gix);
}
