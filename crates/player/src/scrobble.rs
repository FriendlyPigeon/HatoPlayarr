//! Decides when a play counts, from the positions the engine reports.
//!
//! Follows the Last.fm rule Navidrome forwards to: a play counts after half the track or four
//! minutes of actual listening, whichever comes first. Seeking doesn't count as listening.

use std::time::Duration;

use music_core::SongId;

const MAX_THRESHOLD: Duration = Duration::from_secs(240);
const UNKNOWN_DURATION_THRESHOLD: Duration = Duration::from_secs(30);
/// Position jumps larger than this are seeks, not listening.
const MAX_STEP: Duration = Duration::from_secs(2);

#[derive(Debug, Default)]
pub struct ScrobbleTracker {
    song: Option<SongId>,
    threshold: Duration,
    listened: Duration,
    last_position: Option<Duration>,
    submitted: bool,
}

impl ScrobbleTracker {
    /// A new track started.
    pub fn start(&mut self, song: SongId, duration: Option<Duration>) {
        *self = Self {
            song: Some(song),
            threshold: duration.map_or(UNKNOWN_DURATION_THRESHOLD, |d| (d / 2).min(MAX_THRESHOLD)),
            ..Self::default()
        };
    }

    /// The engine reported a position while playing. Returns the song once, when it counts.
    pub fn position(&mut self, position: Duration) -> Option<SongId> {
        if let Some(last) = self.last_position
            && position > last
            && position - last <= MAX_STEP
        {
            self.listened += position - last;
        }
        self.last_position = Some(position);

        if !self.submitted && self.song.is_some() && self.listened >= self.threshold {
            self.submitted = true;
            return self.song.clone();
        }
        None
    }

    /// The user seeked: the jump isn't listening time.
    pub fn seeked(&mut self, position: Duration) {
        self.last_position = Some(position);
    }

    /// Playback paused; the next position update starts a fresh step.
    pub fn paused(&mut self) {
        self.last_position = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    fn play(tracker: &mut ScrobbleTracker, from: u64, to: u64) -> Vec<SongId> {
        (from..=to)
            .filter_map(|s| tracker.position(secs(s)))
            .collect()
    }

    #[test]
    fn counts_after_half_the_track() {
        let mut tracker = ScrobbleTracker::default();
        tracker.start("a".into(), Some(secs(100)));
        assert!(play(&mut tracker, 0, 49).is_empty());
        assert_eq!(
            play(&mut tracker, 50, 100),
            vec![SongId::from("a")],
            "exactly once"
        );
    }

    #[test]
    fn long_tracks_count_after_four_minutes() {
        let mut tracker = ScrobbleTracker::default();
        tracker.start("a".into(), Some(secs(3600)));
        assert!(play(&mut tracker, 0, 239).is_empty());
        assert_eq!(play(&mut tracker, 240, 241).len(), 1);
    }

    #[test]
    fn seeking_ahead_does_not_count() {
        let mut tracker = ScrobbleTracker::default();
        tracker.start("a".into(), Some(secs(100)));
        play(&mut tracker, 0, 10);
        tracker.seeked(secs(90));
        assert!(play(&mut tracker, 90, 100).is_empty(), "only 20s listened");
        // An unannounced jump (e.g. from another client) is also ignored.
        tracker.start("b".into(), Some(secs(100)));
        tracker.position(secs(0));
        assert_eq!(tracker.position(secs(80)), None);
    }

    #[test]
    fn restart_resets() {
        let mut tracker = ScrobbleTracker::default();
        tracker.start("a".into(), Some(secs(10)));
        assert_eq!(play(&mut tracker, 0, 10).len(), 1);
        tracker.start("a".into(), Some(secs(10)));
        assert_eq!(play(&mut tracker, 0, 10).len(), 1, "repeat counts again");
    }
}
