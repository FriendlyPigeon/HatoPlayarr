//! Human-readable durations and counts.

use std::time::Duration;

/// `3:07`, or `1:02:03` past an hour.
pub fn clock(duration: Duration) -> String {
    let secs = duration.as_secs();
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `47 min`, `1 h 12 min`, `2 h`.
pub fn long(duration: Duration) -> String {
    let mins = (duration.as_secs() + 30) / 60;
    match (mins / 60, mins % 60) {
        (0, mins) => format!("{mins} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, mins) => format!("{hours} h {mins} min"),
    }
}

/// What's left of a countdown, rounded up: `1 min`, `1 h 12 min`.
pub fn left(duration: Duration) -> String {
    let minutes = duration.as_secs().div_ceil(60).max(1);
    long(Duration::from_secs(minutes * 60))
}

/// `1 song`, `12 songs`.
pub fn count(n: impl Into<u64>, singular: &str, plural: &str) -> String {
    let n = n.into();
    format!("{n} {}", if n == 1 { singular } else { plural })
}

/// How long ago: `40 min`, `30 hours`, `420 days`.
pub fn age(age: Duration) -> String {
    let minutes = age.as_secs() / 60;
    match minutes {
        0..60 => format!("{} min", minutes.max(1)),
        60..2880 => count(minutes / 60, "hour", "hours"),
        _ => count(minutes / 1440, "day", "days"),
    }
}

/// `412 MB`, `1.3 GB`: in the units download clients and indexers use.
pub fn size(bytes: u64) -> String {
    const MB: f64 = 1e6;
    let bytes = bytes as f64;
    if bytes >= 1e3 * MB {
        format!("{:.1} GB", bytes / 1e3 / MB)
    } else {
        format!("{:.0} MB", (bytes / MB).max(1.0))
    }
}

/// `25 Dec`, or `25 Dec 2025` in another year than `today`'s. Both as `YYYY-MM-DD`; anything else
/// stays as it is.
pub fn day(date: &str, today: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let parts = || {
        let mut parts = date.split('-');
        let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
        let month = MONTHS.get(month.parse::<usize>().ok()?.checked_sub(1)?)?;
        Some((year, *month, day.parse::<u8>().ok()?))
    };
    match parts() {
        Some((year, month, day)) if today.starts_with(year) => format!("{day} {month}"),
        Some((year, month, day)) => format!("{day} {month} {year}"),
        None => date.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdowns_round_up() {
        let seconds = |n| left(Duration::from_secs(n));
        assert_eq!(seconds(0), "1 min");
        assert_eq!(seconds(60), "1 min");
        assert_eq!(seconds(61), "2 min");
        assert_eq!(seconds(120 * 60 - 1), "2 h");
    }

    #[test]
    fn ages() {
        let minutes = |n: u64| age(Duration::from_secs(n * 60));
        assert_eq!(minutes(0), "1 min");
        assert_eq!(minutes(59), "59 min");
        assert_eq!(minutes(60), "1 hour");
        assert_eq!(minutes(47 * 60), "47 hours");
        assert_eq!(minutes(48 * 60), "2 days");
        assert_eq!(minutes(420 * 24 * 60), "420 days");
    }

    #[test]
    fn sizes() {
        assert_eq!(size(412_300_000), "412 MB");
        assert_eq!(size(1_340_000_000), "1.3 GB");
        assert_eq!(size(20_000), "1 MB");
    }

    #[test]
    fn days() {
        assert_eq!(day("2026-12-05", "2026-12-27"), "5 Dec");
        assert_eq!(day("2027-01-17", "2026-12-27"), "17 Jan 2027");
        assert_eq!(day("2027-13-17", "2026-12-27"), "2027-13-17");
        assert_eq!(day("soon", "2026-12-27"), "soon");
    }

    #[test]
    fn clocks() {
        assert_eq!(clock(Duration::from_secs(0)), "0:00");
        assert_eq!(clock(Duration::from_secs(187)), "3:07");
        assert_eq!(clock(Duration::from_secs(3723)), "1:02:03");
        assert_eq!(long(Duration::from_secs(47 * 60 + 10)), "47 min");
        assert_eq!(long(Duration::from_secs(72 * 60)), "1 h 12 min");
        assert_eq!(count(1u32, "song", "songs"), "1 song");
    }
}
