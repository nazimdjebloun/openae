//! Times as the UI words them: "3 days ago", and dates in the recorder's own
//! time zone, the way `git log` prints them.

use std::time::{SystemTime, UNIX_EPOCH};

/// Now, in Unix seconds.
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

/// Now, in Unix milliseconds.
pub fn unix_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// `seconds` ago, in words.
pub fn ago(seconds: i64) -> String {
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    const MONTH: i64 = 30 * DAY;
    const YEAR: i64 = 365 * DAY;
    let plural = |n: i64, unit: &str| {
        if n == 1 {
            format!("1 {unit} ago")
        } else {
            format!("{n} {unit}s ago")
        }
    };
    if seconds < MINUTE {
        "just now".into()
    } else if seconds < HOUR {
        plural(seconds / MINUTE, "minute")
    } else if seconds < DAY {
        plural(seconds / HOUR, "hour")
    } else if seconds < MONTH {
        plural(seconds / DAY, "day")
    } else if seconds < YEAR {
        plural(seconds / MONTH, "month")
    } else {
        plural(seconds / YEAR, "year")
    }
}

/// `seconds` ago in the session list's compact form: `Just now`, `5m`,
/// `1h`, `3d`, `1w`, `1m` (a month) and `1y`.
pub fn compact_ago(seconds: i64) -> String {
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    const WEEK: i64 = 7 * DAY;
    const MONTH: i64 = 30 * DAY;
    const YEAR: i64 = 365 * DAY;
    let seconds = seconds.max(0);
    if seconds < MINUTE {
        "Just now".to_owned()
    } else if seconds < HOUR {
        format!("{}m", seconds / MINUTE)
    } else if seconds < DAY {
        format!("{}h", seconds / HOUR)
    } else if seconds < WEEK {
        format!("{}d", seconds / DAY)
    } else if seconds < MONTH {
        format!("{}w", seconds / WEEK)
    } else if seconds < YEAR {
        format!("{}m", seconds / MONTH)
    } else {
        format!("{}y", seconds / YEAR)
    }
}

/// A running turn's elapsed time as a compact clock: `0:05`, `1:23`,
/// `1:02:03`.
pub fn elapsed(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let hours = seconds / 3600;
    let minutes = seconds % 3600 / 60;
    let secs = seconds % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    }
}

/// `2026-12-16 14:05 +0100`: the moment `seconds` (Unix, UTC) as a clock
/// `offset` seconds from UTC showed it.
pub fn date(seconds: i64, offset: i32) -> String {
    let local = seconds + i64::from(offset);
    let (days, time) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    let sign = if offset < 0 { '-' } else { '+' };
    let offset = offset.unsigned_abs() / 60;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} {sign}{:02}{:02}",
        time / 3600,
        time % 3600 / 60,
        offset / 60,
        offset % 60
    )
}

/// The calendar date `days` after 1970-01-01 (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::{ago, compact_ago, date, elapsed};

    #[test]
    fn compact_ago_uses_the_session_list_units() {
        assert_eq!(compact_ago(-5), "Just now");
        assert_eq!(compact_ago(59), "Just now");
        assert_eq!(compact_ago(60), "1m");
        assert_eq!(compact_ago(5 * 60), "5m");
        assert_eq!(compact_ago(59 * 60 + 59), "59m");
        assert_eq!(compact_ago(60 * 60), "1h");
        assert_eq!(compact_ago(24 * 3600), "1d");
        assert_eq!(compact_ago(3 * 24 * 3600), "3d");
        assert_eq!(compact_ago(7 * 24 * 3600), "1w");
        assert_eq!(compact_ago(30 * 24 * 3600), "1m");
        assert_eq!(compact_ago(365 * 24 * 3600), "1y");
        assert_eq!(compact_ago(800 * 24 * 3600), "2y");
    }

    #[test]
    fn elapsed_reads_as_a_clock() {
        assert_eq!(elapsed(-1), "0:00");
        assert_eq!(elapsed(0), "0:00");
        assert_eq!(elapsed(5), "0:05");
        assert_eq!(elapsed(65), "1:05");
        assert_eq!(elapsed(3600), "1:00:00");
        assert_eq!(elapsed(3723), "1:02:03");
    }

    #[test]
    fn ago_reads_like_words() {
        assert_eq!(ago(5), "just now");
        assert_eq!(ago(60), "1 minute ago");
        assert_eq!(ago(3 * 3600 + 5), "3 hours ago");
        assert_eq!(ago(2 * 86_400), "2 days ago");
        assert_eq!(ago(90 * 86_400), "3 months ago");
        assert_eq!(ago(800 * 86_400), "2 years ago");
    }

    #[test]
    fn dates_use_the_recorders_clock() {
        assert_eq!(date(0, 0), "1970-01-01 00:00 +0000");
        // 2023-11-14 22:13:20 UTC.
        assert_eq!(date(1_700_000_000, 0), "2023-11-14 22:13 +0000");
        assert_eq!(date(1_700_000_000, 3600), "2023-11-14 23:13 +0100");
        assert_eq!(
            date(1_700_000_000, -5 * 3600 - 1800),
            "2023-11-14 16:43 -0530"
        );
        // A leap day.
        assert_eq!(date(951_782_400, 0), "2000-02-29 00:00 +0000");
    }
}
