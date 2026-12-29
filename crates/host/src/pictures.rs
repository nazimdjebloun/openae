//! The pictures agents looked at, and those pasted into a message.
//!
//! Each is a file in one folder, named after what is in it, so the same
//! picture is kept once. The text of a message names those it shows with marks
//! of their own at its end:
//!
//! ```text
//! C:\shots\before.png
//! [image: C:\Users\…\openAE\images\0f3a….png]
//! ```
//!
//! A pasted one is among the files its message lists, by its path:
//!
//! ```text
//! - C:\Users\…\openAE\images\0f3a….png (Image, 44kb)
//! ```
//!
//! A picture stays as long as a message shows it, or one that wasn't sent yet
//! has it. The database knows which those are.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

const MARK_START: &str = "[image: ";
const MARK_END: &str = "]";

/// The endings a kept picture can have.
const ENDINGS: [&str; 6] = ["png", "jpg", "gif", "webp", "bmp", "svg"];

/// A picture this new may belong to a message that is yet to be stored.
const JUST_KEPT: Duration = Duration::from_secs(60);
/// One this old belongs to none that is on its way, however long its turn
/// took.
const LONG_KEPT: Duration = Duration::from_secs(24 * 60 * 60);

static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// Keeps pictures in `folder` from now on. Before that, none are kept. Later
/// calls are ignored.
pub fn keep_in(folder: PathBuf) {
    let _ = FOLDER.set(folder);
}

/// Where [`keep`] puts the picture `name`. `None` when there is no folder for
/// them.
pub fn place(name: &str) -> Option<PathBuf> {
    Some(FOLDER.get()?.join(name))
}

/// Whether the file at `path` is a picture openAE keeps. Its name says nothing
/// to the user.
pub fn is_kept(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    path.parent() == FOLDER.get().map(PathBuf::as_path)
        && name.is_some_and(|name| kept_name(name).is_some())
}

/// Keeps `bytes` under `name`, unless they are there already, and says where.
/// `None` when there is no folder for them.
///
/// # Errors
///
/// When the file can't be written.
pub fn keep(name: &str, bytes: impl FnOnce() -> Option<Vec<u8>>) -> io::Result<Option<PathBuf>> {
    let Some(folder) = FOLDER.get() else {
        return Ok(None);
    };
    let path = folder.join(name);
    if let Ok(file) = File::options().append(true).open(&path) {
        // Says that it is wanted again.
        let _ = file.set_modified(SystemTime::now());
        return Ok(Some(path));
    }
    let Some(bytes) = bytes() else {
        return Ok(None);
    };
    fs::create_dir_all(folder)?;
    // Under another name until it is whole: something may be looking for it.
    let part = path.with_extension("part");
    fs::write(&part, bytes)?;
    fs::rename(&part, &path)?;
    Ok(Some(path))
}

/// `words` followed by a mark for each picture.
pub fn with_marks(words: &str, images: &[PathBuf]) -> String {
    let mut out = words.to_owned();
    for image in images {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(MARK_START);
        out.push_str(&image.to_string_lossy());
        out.push_str(MARK_END);
    }
    out
}

/// A text's own words, and the pictures marked after them. One openAE kept is
/// looked for where it keeps them now, for that folder may have moved.
pub fn split_marks(text: &str) -> (&str, Vec<PathBuf>) {
    let (words, paths) = marks(text);
    let folder = FOLDER.get();
    let images = paths
        .into_iter()
        .map(|path| match (folder, kept_name(path)) {
            (Some(folder), Some(name)) => folder.join(name),
            _ => PathBuf::from(path),
        })
        .collect();
    (words, images)
}

/// The names of the kept pictures marked at the end of `text`.
pub fn kept_in(text: &str) -> Vec<&str> {
    marks(text).1.into_iter().filter_map(kept_name).collect()
}

/// The names of the kept pictures among the files a message of the user's
/// lists.
pub fn attached_in(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| line.strip_prefix("- "))
        .map(|line| line.rsplit_once(" (").map_or(line, |(path, _)| path))
        .filter_map(kept_name)
        .collect()
}

fn marks(text: &str) -> (&str, Vec<&str>) {
    let mut words = text;
    let mut paths = Vec::new();
    loop {
        let (before, last) = match words.rfind('\n') {
            Some(at) => (&words[..at], &words[at + 1..]),
            None => ("", words),
        };
        let Some(path) = last
            .strip_prefix(MARK_START)
            .and_then(|rest| rest.strip_suffix(MARK_END))
        else {
            break;
        };
        paths.push(path);
        words = before;
    }
    paths.reverse();
    (words, paths)
}

/// The name of the kept picture at `path`; `None` when it is a file of someone
/// else's. Only such a name is ever deleted.
fn kept_name(path: &str) -> Option<&str> {
    let name = path.rsplit(['/', '\\']).next()?;
    let (stem, ending) = name.split_once('.')?;
    let hashed = stem.len() > 16 && stem.bytes().all(|byte| byte.is_ascii_hexdigit());
    (hashed && ENDINGS.contains(&ending)).then_some(name)
}

/// The pictures that were kept long ago, by name. Those that no message shows
/// can go.
pub fn kept_long_ago() -> Vec<String> {
    let Some(entries) = FOLDER.get().and_then(|folder| fs::read_dir(folder).ok()) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            kept_name(&name)?;
            older_than(LONG_KEPT, &entry.path()).then_some(name)
        })
        .collect()
}

/// Deletes the kept picture `name`, which no message shows anymore.
pub fn delete(name: &str) {
    let (Some(folder), Some(name)) = (FOLDER.get(), kept_name(name)) else {
        return;
    };
    let path = folder.join(name);
    if !older_than(JUST_KEPT, &path) {
        return;
    }
    if let Err(error) = fs::remove_file(&path)
        && error.kind() != io::ErrorKind::NotFound
    {
        crate::log::warn("pictures", format_args!("couldn't delete one: {error}"));
    }
}

fn older_than(age: Duration, path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .is_ok_and(|kept| kept.elapsed().is_ok_and(|past| past >= age))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0";

    fn kept_file(name: &str) -> String {
        format!("{HASH}.{name}")
    }

    #[test]
    fn marks_are_appended_after_the_words() {
        let images = [
            PathBuf::from("/tmp/a.png"),
            PathBuf::from("C:\\shots\\b.jpg"),
        ];
        let text = with_marks("the words", &images);
        assert_eq!(
            text,
            "the words\n[image: /tmp/a.png]\n[image: C:\\shots\\b.jpg]"
        );
        let (words, paths) = split_marks(&text);
        assert_eq!(words, "the words");
        assert_eq!(paths, images);

        // No words means no leading newline.
        let just = with_marks("", &images[..1]);
        assert_eq!(just, "[image: /tmp/a.png]");
        assert_eq!(split_marks(&just), ("", vec![PathBuf::from("/tmp/a.png")]));
    }

    #[test]
    fn only_marks_at_the_end_are_split_off() {
        let text = "first line\nsecond line\n[image: /x/a.png]";
        assert_eq!(
            split_marks(text),
            ("first line\nsecond line", vec![PathBuf::from("/x/a.png")])
        );

        let middle = "words [image: /x/a.png] more words";
        assert_eq!(split_marks(middle), (middle, Vec::new()));
        assert_eq!(split_marks("plain"), ("plain", Vec::new()));
        assert_eq!(split_marks(""), ("", Vec::new()));
    }

    #[test]
    fn kept_names_need_a_long_hex_stem_and_a_known_ending() {
        let name = kept_file("png");
        assert_eq!(kept_name(&name).map(str::to_owned), Some(name.clone()));
        for ending in ["jpg", "gif", "webp", "bmp", "svg"] {
            assert!(kept_name(&kept_file(ending)).is_some(), "{ending}");
        }
        for bad in [
            "0123456789abcdef.png".to_owned(),  // 16 hex chars is too short
            "0123456789abcdefg.png".to_owned(), // not hex
            format!("{HASH}.JPG"),
            format!("{HASH}.txt"),
            format!("{HASH}.tar.png"),
            "no-extension".to_owned(),
            ".png".to_owned(),
        ] {
            assert_eq!(kept_name(&bad), None, "{bad}");
        }
        let upper = format!("some/dir/{}.png", HASH.to_uppercase());
        assert_eq!(
            kept_name(&upper).map(str::to_owned),
            Some(format!("{}.png", HASH.to_uppercase()))
        );
    }

    #[test]
    fn kept_in_lists_only_kept_pictures_marked_at_the_end() {
        let kept = kept_file("png");
        let text = format!("words\n[image: /x/{kept}]\n[image: /x/not-a-picture.txt]");
        assert_eq!(kept_in(&text), vec![kept.as_str()]);

        let unkept = "words\n[image: /x/not-a-picture.txt]";
        assert!(kept_in(unkept).is_empty());

        let traversal = format!("words\n[image: /x/../../{kept}]");
        assert_eq!(kept_in(&traversal), vec![kept.as_str()]);
    }

    #[test]
    fn attached_in_reads_file_lists_from_pasted_messages() {
        let one = format!("/tmp/{}.png", HASH);
        let two = format!("C:\\Users\\me\\{}.jpg", HASH);
        let text = format!(
            "Some words\n- {one} (Image, 44kb)\n- {two}\n- /etc/passwd\n- short.png (Image, 1kb)\nnot a list"
        );
        assert_eq!(
            attached_in(&text),
            vec![format!("{}.png", HASH), format!("{}.jpg", HASH)]
        );
        assert!(attached_in("plain words").is_empty());
    }
}
