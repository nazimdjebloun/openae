//! Reading the hosts' timestamps without a date library.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// An RFC 3339 UTC timestamp such as `2024-05-01T12:30:00Z` (what GitHub
/// sends), as a time. Offsets other than `Z` and fractions of a second are
/// accepted; `None` if it doesn't read.
pub fn parse_time(text: &str) -> Option<SystemTime> {
    let (date, time) = text.split_once('T')?;
    let mut date = date.split('-');
    let year: i64 = date.next()?.parse().ok()?;
    let month: i64 = date.next()?.parse().ok()?;
    let day: i64 = date.next()?.parse().ok()?;
    // Split off the zone: `Z`, `+hh:mm` or `-hh:mm`.
    let (clock, offset) = if let Some(clock) = time.strip_suffix('Z') {
        (clock, 0)
    } else if let Some(at) = time.rfind(['+', '-']) {
        let (clock, zone) = time.split_at(at);
        let sign = if zone.starts_with('-') { -1 } else { 1 };
        let (hours, minutes) = zone[1..].split_once(':')?;
        let minutes: i64 = hours.parse::<i64>().ok()? * 60 + minutes.parse::<i64>().ok()?;
        (clock, sign * minutes * 60)
    } else {
        (time, 0)
    };
    let clock = clock.split('.').next()?;
    let mut clock = clock.split(':');
    let hour: i64 = clock.next()?.parse().ok()?;
    let minute: i64 = clock.next()?.parse().ok()?;
    let second: i64 = clock.next().unwrap_or("0").parse().ok()?;
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second - offset;
    let seconds = u64::try_from(seconds).ok()?;
    Some(UNIX_EPOCH + Duration::from_secs(seconds))
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's
/// algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: u64) -> Option<SystemTime> {
        Some(UNIX_EPOCH + Duration::from_secs(seconds))
    }

    #[test]
    fn utc_timestamps_parse_to_the_expected_instant() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), at(0));
        assert_eq!(parse_time("2026-01-02T03:04:05Z"), at(1_767_323_045));
        // Fractions are accepted and dropped.
        assert_eq!(parse_time("2026-01-02T03:04:05.987654Z"), at(1_767_323_045));
        // Seconds may be omitted.
        assert_eq!(parse_time("2026-01-02T03:04Z"), at(1_767_323_040));
    }

    #[test]
    fn numeric_offsets_are_applied() {
        assert_eq!(parse_time("1970-01-01T01:00:00+01:00"), at(0));
        assert_eq!(parse_time("1969-12-31T23:00:00-01:00"), at(0));
        assert_eq!(parse_time("2026-01-02T04:04:05+01:00"), at(1_767_323_045));
        assert_eq!(parse_time("2026-01-02T02:04:05-01:00"), at(1_767_323_045));
    }

    #[test]
    fn unreadable_or_pre_epoch_timestamps_are_none() {
        for bad in [
            "",
            "not a time",
            "2026-01-02",
            "2026-01-02 03:04:05Z",
            "2026-01-02T03:04:05+0100",
            "2026-01-02T03:04:05+plenty",
            "1969-12-31T23:59:59Z",
        ] {
            assert_eq!(parse_time(bad), None, "{bad:?}");
        }
    }
}
