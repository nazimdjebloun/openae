//! openAE's log file.
//!
//! A release build has no console, so a failure that is only printed is
//! lost. Everything worth knowing afterwards goes through here: one line per
//! entry, in `openae.log` beside openAE's other files, with the previous file kept
//! once it grows past [`MAX_BYTES`]. Entries hold what failed and why; they
//! never hold prompts, replies, file contents or tokens.

use std::fmt::Display;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;

/// How large the log grows before it is set aside.
const MAX_BYTES: u64 = 1024 * 1024;

struct Sink {
    path: PathBuf,
    file: Option<File>,
    written: u64,
}

static SINK: OnceLock<Mutex<Sink>> = OnceLock::new();

/// Starts logging to `openae.log` in `dir`. Later calls are ignored; before the
/// first one, entries only go to stderr.
pub fn init(dir: &Path) {
    let path = dir.join("openae.log");
    let _ = SINK.get_or_init(|| {
        let _ = std::fs::create_dir_all(dir);
        let written = std::fs::metadata(&path).map_or(0, |meta| meta.len());
        Mutex::new(Sink {
            file: open(&path),
            path,
            written,
        })
    });
}

fn open(path: &Path) -> Option<File> {
    OpenOptions::new().create(true).append(true).open(path).ok()
}

/// Something went wrong and the user may notice.
pub fn error(area: &str, message: impl Display) {
    write("ERROR", area, &message.to_string());
}

/// Something went wrong and openAE carried on.
pub fn warn(area: &str, message: impl Display) {
    write("WARN", area, &message.to_string());
}

/// A milestone that helps read the entries around it.
pub fn info(area: &str, message: impl Display) {
    write("INFO", area, &message.to_string());
}

fn write(level: &str, area: &str, message: &str) {
    // One entry is one line, whatever the error text holds.
    let message = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = format!("{} {level} {area}: {message}\n", timestamp());
    if cfg!(debug_assertions) {
        eprint!("{line}");
    }
    let Some(sink) = SINK.get() else {
        return;
    };
    let mut sink = sink.lock();
    if sink.written > MAX_BYTES {
        sink.file = None;
        let _ = std::fs::rename(&sink.path, sink.path.with_extension("log.1"));
        sink.file = open(&sink.path);
        sink.written = 0;
    }
    if let Some(file) = &mut sink.file
        && file.write_all(line.as_bytes()).is_ok()
    {
        sink.written += line.len() as u64;
    }
}

/// `2026-12-21T21:14:34Z`.
fn timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    let (year, month, day) = civil(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// The date `days` after 1970-01-01.
fn civil(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Keeps a failure that is not worth stopping for from vanishing.
pub trait LogErr<T> {
    /// The value, or `None` with the error logged as `area: doing what: why`.
    fn log_err(self, area: &str, doing: &str) -> Option<T>;
}

impl<T, E: Display> LogErr<T> for Result<T, E> {
    fn log_err(self, area: &str, doing: &str) -> Option<T> {
        match self {
            Ok(value) => Some(value),
            Err(err) => {
                warn(area, format_args!("couldn't {doing}: {err}"));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::civil;

    #[test]
    fn days_become_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(civil(20_808), (2026, 12, 21));
    }
}
