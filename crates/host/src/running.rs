//! One openAE per data folder, and what a second one says to it.
//!
//! The one that runs holds a lock in the folder `running` for as long as it
//! lives. The system drops it when the process ends, however it ends. Another
//! openAE that is started meanwhile leaves its wish there as a file, and the
//! one that runs answers with a file of its own. No port is opened for it.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// The folder for all of it, in the data folder.
const FOLDER: &str = "running";
const WISH: &str = "ask";
const ANSWER: &str = "answer";

/// How often a waiting openAE looks for an answer.
const LOOK_AGAIN: Duration = Duration::from_millis(30);

/// How old a wish may be. Whoever left an older one is gone, or no longer
/// waits for it.
const STALE: Duration = Duration::from_secs(10);

/// The right to be the openAE that runs on a data folder. Dropping it gives
/// the right away.
#[derive(Debug)]
pub struct Seat {
    _lock: File,
    folder: PathBuf,
}

impl Seat {
    /// Takes the seat of the data folder `data`, unless another openAE has it.
    ///
    /// # Errors
    ///
    /// When the folder can't be written, or its disk knows no locks.
    pub fn take(data: &Path) -> io::Result<Option<Self>> {
        let folder = data.join(FOLDER);
        fs::create_dir_all(&folder)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(folder.join("lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(error),
        }
        let seat = Self {
            _lock: lock,
            folder,
        };
        seat.clean();
        Ok(Some(seat))
    }

    /// Where wishes arrive, to be watched.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Takes the wishes that have arrived.
    pub fn wishes(&self) -> Vec<Asked> {
        self.files(WISH)
            .into_iter()
            .filter_map(|file| {
                let fresh = !is_stale(&file);
                let words = fs::read_to_string(&file).ok()?;
                // One that can't be taken away would be met again and again.
                fs::remove_file(&file).ok()?;
                let wish = Wish::read(&words).filter(|_| fresh)?;
                Some(Asked {
                    wish,
                    answer: file.with_extension(ANSWER),
                })
            })
            .collect()
    }

    /// Deletes what openAEs that are gone left behind.
    fn clean(&self) {
        for file in self.files("") {
            if is_stale(&file) {
                let _ = fs::remove_file(file);
            }
        }
    }

    /// The files that end in `kind`, or all but the lock when that is empty.
    fn files(&self, kind: &str) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(&self.folder) else {
            return Vec::new();
        };
        entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|file| {
                file.extension()
                    .is_some_and(|found| kind.is_empty() || found == kind)
            })
            .collect()
    }
}

fn is_stale(file: &Path) -> bool {
    fs::metadata(file)
        .and_then(|about| about.modified())
        // One from the future is from just now, on a clock that was set back.
        .is_ok_and(|written| written.elapsed().is_ok_and(|age| age > STALE))
}

/// What an openAE that was just started wants of the one that runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wish {
    /// To open `folder`, if any. The one that runs does it when it is the
    /// same `build`.
    Open {
        /// What [`build`] says about the one that asks.
        build: String,
        /// The folder it was started with.
        folder: Option<PathBuf>,
    },
    /// The same, whichever build runs: the user chose that one.
    Show {
        /// The folder to open.
        folder: Option<PathBuf>,
    },
    /// The one that runs is to save and end. The user agreed to it.
    Close,
}

impl Wish {
    fn write(&self) -> String {
        // The folder is last: its name may hold anything.
        let folder = |folder: &Option<PathBuf>| {
            folder
                .as_deref()
                .and_then(Path::to_str)
                .unwrap_or_default()
                .to_owned()
        };
        match self {
            Self::Open {
                build,
                folder: path,
            } => format!("open\n{build}\n{}", folder(path)),
            Self::Show { folder: path } => format!("show\n{}", folder(path)),
            Self::Close => "close\n".to_owned(),
        }
    }

    fn read(words: &str) -> Option<Self> {
        let folder = |path: &str| (!path.is_empty()).then(|| PathBuf::from(path));
        let (kind, rest) = words.split_once('\n')?;
        match kind {
            "open" => {
                let (build, path) = rest.split_once('\n')?;
                Some(Self::Open {
                    build: build.to_owned(),
                    folder: folder(path),
                })
            }
            "show" => Some(Self::Show {
                folder: folder(rest),
            }),
            "close" => Some(Self::Close),
            _ => None,
        }
    }
}

/// What the openAE that runs says to a [`Wish`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// It came to the front, and opens the folder.
    Shown,
    /// It is another build, so the user has to choose.
    OtherBuild {
        /// What closing it ends, in words for the user. Empty for nothing.
        ends: String,
    },
    /// It is ending, and soon gone.
    Ending,
}

impl Answer {
    fn write(&self) -> String {
        match self {
            Self::Shown => "shown\n".to_owned(),
            Self::OtherBuild { ends } => format!("other\n{ends}"),
            Self::Ending => "ending\n".to_owned(),
        }
    }

    fn read(words: &str) -> Option<Self> {
        let (kind, rest) = words.split_once('\n')?;
        match kind {
            "shown" => Some(Self::Shown),
            "other" => Some(Self::OtherBuild {
                ends: rest.to_owned(),
            }),
            "ending" => Some(Self::Ending),
            _ => None,
        }
    }
}

/// A wish that waits for its answer.
#[derive(Debug)]
pub struct Asked {
    /// What is wanted.
    pub wish: Wish,
    answer: PathBuf,
}

impl Asked {
    /// Gives the answer.
    ///
    /// # Errors
    ///
    /// When it can't be written.
    pub fn answer(&self, answer: &Answer) -> io::Result<()> {
        put(&self.answer, &answer.write())
    }
}

/// What came of asking.
#[derive(Debug)]
pub enum Reply {
    /// Nobody runs anymore: the seat is the asker's.
    Free(Seat),
    /// The one that runs answered.
    Answer(Answer),
    /// It runs, but said nothing in time.
    Silence,
}

/// Asks the openAE that runs on `data` for `wish`, and waits up to `patience`
/// for what it says.
///
/// # Errors
///
/// When the wish can't be written.
pub fn ask(data: &Path, wish: &Wish, patience: Duration) -> io::Result<Reply> {
    static ASKED: AtomicU32 = AtomicU32::new(0);
    let name = format!(
        "{}-{}",
        std::process::id(),
        ASKED.fetch_add(1, Ordering::Relaxed)
    );
    let file = data.join(FOLDER).join(name).with_extension(WISH);
    let answer = file.with_extension(ANSWER);
    // A process of the same number may have left one.
    let _ = fs::remove_file(&answer);
    put(&file, &wish.write())?;
    let until = Instant::now() + patience;
    let reply = loop {
        if let Ok(words) = fs::read_to_string(&answer)
            && let Some(answer) = Answer::read(&words)
        {
            break Ok(Reply::Answer(answer));
        }
        match Seat::take(data) {
            Ok(Some(seat)) => break Ok(Reply::Free(seat)),
            Ok(None) => {}
            Err(error) => break Err(error),
        }
        if Instant::now() >= until {
            break Ok(Reply::Silence);
        }
        std::thread::sleep(LOOK_AGAIN);
    };
    // Nothing is to happen on a wish nobody waits for.
    let _ = fs::remove_file(&file);
    let _ = fs::remove_file(&answer);
    reply
}

/// Waits up to `patience` for the openAE that runs on `data` to be gone.
///
/// # Errors
///
/// When the folder can't be written.
pub fn wait(data: &Path, patience: Duration) -> io::Result<Option<Seat>> {
    let until = Instant::now() + patience;
    loop {
        let seat = Seat::take(data)?;
        if seat.is_some() || Instant::now() >= until {
            return Ok(seat);
        }
        std::thread::sleep(LOOK_AGAIN);
    }
}

/// Which build this program is: when its file was made, and how long it is. A
/// copy of the file is the same build. Ask as openAE starts, since the file
/// can be replaced while it runs.
///
/// # Errors
///
/// When the program's file can't be looked at.
pub fn build() -> io::Result<String> {
    let about = fs::metadata(std::env::current_exe()?)?;
    let made = about
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Ok(format!("{}-{}", made.as_nanos(), about.len()))
}

/// Writes `words` to `file` in one step, so nobody reads half of them.
fn put(file: &Path, words: &str) -> io::Result<()> {
    let mut whole = file.as_os_str().to_owned();
    whole.push(".part");
    let whole = PathBuf::from(whole);
    fs::write(&whole, words)?;
    fs::rename(whole, file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_fs::TempDir;

    fn data() -> TempDir {
        let dir = TempDir::new().expect("temp dir");
        fs::create_dir_all(dir.path().join(FOLDER)).expect("running folder");
        dir
    }

    #[test]
    fn wishes_round_trip_appended_when_the_folder_has_anything() {
        let folder = Some(PathBuf::from("/home/me/my\nproject"));
        let wishes = [
            Wish::Open {
                build: "123-456".to_owned(),
                folder: folder.clone(),
            },
            Wish::Open {
                build: "123-456".to_owned(),
                folder: None,
            },
            Wish::Show { folder },
            Wish::Show { folder: None },
            Wish::Close,
        ];
        for wish in wishes {
            assert_eq!(Wish::read(&wish.write()), Some(wish));
        }
    }

    #[test]
    fn malformed_wishes_are_refused() {
        for text in ["", "open", "open\n123", "bogus\n", "show", "close"] {
            assert_eq!(Wish::read(text), None, "{text:?}");
        }
    }

    #[test]
    fn answers_round_trip_and_keep_their_text() {
        let answers = [
            Answer::Shown,
            Answer::OtherBuild {
                ends: String::new(),
            },
            Answer::OtherBuild {
                ends: "two chats and an agent".to_owned(),
            },
            Answer::OtherBuild {
                ends: "first line\nsecond line".to_owned(),
            },
            Answer::Ending,
        ];
        for answer in answers {
            assert_eq!(Answer::read(&answer.write()), Some(answer));
        }
        for text in ["", "shown", "other", "ending", "bogus\n"] {
            assert_eq!(Answer::read(text), None, "{text:?}");
        }
    }

    #[test]
    fn only_one_seat_can_be_taken_until_it_is_dropped() {
        let dir = data();
        let one = Seat::take(dir.path()).expect("first").expect("free");
        assert!(Seat::take(dir.path()).expect("second").is_none());
        drop(one);
        assert!(Seat::take(dir.path()).expect("third").is_some());
    }

    #[test]
    fn wishes_arrive_removed_and_answerable() {
        let dir = data();
        let seat = Seat::take(dir.path()).expect("seat").expect("free");
        let file = seat.folder().join("123-1.ask");
        put(&file, &Wish::Close.write()).expect("write wish");
        let asked = seat.wishes();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].wish, Wish::Close);
        assert!(!file.exists());

        asked[0].answer(&Answer::Shown).expect("answer");
        let answer = seat.folder().join("123-1.answer");
        assert_eq!(fs::read_to_string(answer).expect("answer file"), "shown\n");
    }

    #[test]
    fn invalid_wish_files_are_removed() {
        let dir = data();
        let seat = Seat::take(dir.path()).expect("seat").expect("free");
        let file = seat.folder().join("123-2.ask");
        fs::write(&file, "not a wish").expect("write");
        assert!(seat.wishes().is_empty());
        assert!(!file.exists());
    }

    #[test]
    fn asking_when_nobody_runs_takes_the_free_seat() {
        let dir = data();
        let reply = ask(dir.path(), &Wish::Close, Duration::from_millis(200)).expect("ask");
        assert!(matches!(reply, Reply::Free(_)), "got {reply:?}");
    }

    #[test]
    fn asking_a_running_instance_waits_for_its_answer() {
        let dir = data();
        let seat = Seat::take(dir.path()).expect("seat").expect("free");
        let path = dir.path().to_path_buf();
        let asker = std::thread::spawn(move || {
            ask(&path, &Wish::Show { folder: None }, Duration::from_secs(2))
        });
        let until = Instant::now() + Duration::from_secs(2);
        let asked = loop {
            let mut wishes = seat.wishes();
            if let Some(asked) = wishes.pop() {
                break asked;
            }
            assert!(Instant::now() < until, "the wish never arrived");
            std::thread::sleep(Duration::from_millis(10));
        };
        asked.answer(&Answer::Shown).expect("answer");
        let reply = asker.join().expect("join").expect("ask");
        assert!(
            matches!(reply, Reply::Answer(Answer::Shown)),
            "got {reply:?}"
        );
    }

    #[test]
    fn waiting_returns_when_the_seat_is_free_or_time_runs_out() {
        let dir = data();
        assert!(
            wait(dir.path(), Duration::from_millis(50))
                .expect("wait")
                .is_some()
        );
        let seat = Seat::take(dir.path()).expect("seat").expect("free");
        assert!(
            wait(dir.path(), Duration::from_millis(50))
                .expect("wait")
                .is_none()
        );
        drop(seat);
    }

    #[test]
    fn the_build_stamp_is_stable_and_not_empty() {
        let one = build().expect("build");
        let two = build().expect("build");
        assert_eq!(one, two);
        assert!(one.contains('-'), "{one}");
        assert!(one.chars().all(|c| c.is_ascii_digit() || c == '-'), "{one}");
    }
}
