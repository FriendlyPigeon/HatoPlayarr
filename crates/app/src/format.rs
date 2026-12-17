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

/// `47 min`, `1 h 12 min`.
pub fn long(duration: Duration) -> String {
    let mins = (duration.as_secs() + 30) / 60;
    if mins >= 60 {
        format!("{} h {} min", mins / 60, mins % 60)
    } else {
        format!("{mins} min")
    }
}

/// `1 song`, `12 songs`.
pub fn count(n: impl Into<u64>, singular: &str, plural: &str) -> String {
    let n = n.into();
    format!("{n} {}", if n == 1 { singular } else { plural })
}

#[cfg(test)]
mod tests {
    use super::*;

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
