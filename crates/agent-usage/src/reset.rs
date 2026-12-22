//! Reset timestamps: Unix seconds/milliseconds and ISO 8601 text, as
//! [`SystemTime`](std::time::SystemTime)s without pulling in a date crate.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A Unix epoch number: seconds, or milliseconds when it is too large to be
/// seconds (anything past the year 5138).
pub(crate) fn from_epoch_number(value: f64) -> Option<SystemTime> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let secs = if value > 100_000_000_000.0 {
        value / 1000.0
    } else {
        value
    };
    from_unix_secs(secs)
}

/// Unix seconds as a `SystemTime`.
pub(crate) fn from_unix_secs(secs: f64) -> Option<SystemTime> {
    if !secs.is_finite() || secs < 0.0 {
        return None;
    }
    Some(UNIX_EPOCH + Duration::from_secs_f64(secs))
}

/// Parses an ISO 8601 timestamp such as `2026-12-22T12:00:00+00:00` or
/// `2026-12-22T12:00:00.123Z`.
pub(crate) fn parse_iso8601(text: &str) -> Option<SystemTime> {
    let text = text.trim();
    let (date, rest) = split_at_any(text, ['T', ' '])?;
    let (time, offset) = split_offset(rest)?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (clock, fraction) = match split_at_any(time, ['.', ',']) {
        Some((clock, fraction)) => (clock, Some(fraction)),
        None => (time, None),
    };
    let mut time_parts = clock.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second_text = time_parts.next().unwrap_or("0");
    let second: i64 = second_text.parse().ok()?;
    if time_parts.next().is_some()
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    let millis = fraction
        .and_then(|frac| {
            let digits: String = frac
                .chars()
                .take_while(char::is_ascii_digit)
                .take(3)
                .collect();
            if digits.is_empty() {
                None
            } else {
                format!("{digits:0<3}").parse::<u64>().ok()
            }
        })
        .unwrap_or(0);
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    if secs < 0 {
        return None;
    }
    Some(UNIX_EPOCH + Duration::from_secs(secs as u64) + Duration::from_millis(millis))
}

fn split_at_any(text: &str, needles: [char; 2]) -> Option<(&str, &str)> {
    let index = text.find(needles)?;
    Some((&text[..index], &text[index + 1..]))
}

/// Splits `HH:MM:SS+HH:MM` into the clock and the offset in seconds east of
/// UTC. A missing offset is UTC.
fn split_offset(time: &str) -> Option<(&str, i64)> {
    let Some(index) = time.rfind(['+', '-', 'Z', 'z']) else {
        return Some((time, 0));
    };
    let (clock, suffix) = (&time[..index], &time[index..]);
    if suffix == "Z" || suffix == "z" {
        return Some((clock, 0));
    }
    let sign = if suffix.starts_with('-') { -1 } else { 1 };
    let digits = &suffix[1..];
    let (hours, minutes) = if let Some((h, m)) = digits.split_once(':') {
        (h, m)
    } else if digits.len() == 4 {
        (&digits[..2], &digits[2..])
    } else if digits.len() == 2 {
        (digits, "0")
    } else {
        return None;
    };
    let hours: i64 = hours.parse().ok()?;
    let minutes: i64 = minutes.parse().ok()?;
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some((clock, sign * (hours * 3600 + minutes * 60)))
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::{from_epoch_number, parse_iso8601};

    #[test]
    fn parses_utc_and_offset_timestamps() {
        assert_eq!(parse_iso8601("1970-01-01T00:00:00Z"), Some(UNIX_EPOCH));
        assert_eq!(
            parse_iso8601("2024-01-01T00:00:00+00:00"),
            Some(UNIX_EPOCH + Duration::from_secs(1_704_067_200))
        );
        // An offset moves the instant: 02:00 at +02:00 is midnight UTC.
        assert_eq!(
            parse_iso8601("2024-01-01T02:00:00+02:00"),
            Some(UNIX_EPOCH + Duration::from_secs(1_704_067_200))
        );
        assert_eq!(
            parse_iso8601("2024-01-01T00:00:00.250Z"),
            Some(UNIX_EPOCH + Duration::from_secs(1_704_067_200) + Duration::from_millis(250))
        );
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse_iso8601(""), None);
        assert_eq!(parse_iso8601("tomorrow"), None);
        assert_eq!(parse_iso8601("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_iso8601("2026-01-01T25:00:00Z"), None);
    }

    #[test]
    fn epoch_numbers_accept_seconds_and_milliseconds() {
        assert_eq!(
            from_epoch_number(1_704_067_200.0),
            Some(UNIX_EPOCH + Duration::from_secs(1_704_067_200))
        );
        assert_eq!(
            from_epoch_number(1_704_067_200_000.0),
            Some(UNIX_EPOCH + Duration::from_secs(1_704_067_200))
        );
        assert_eq!(from_epoch_number(-1.0), None);
    }
}
