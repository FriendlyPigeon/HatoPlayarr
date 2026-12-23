//! Showing others what's playing ([`Presence`]).

use std::time::{Duration, SystemTime};

use crate::Mbid;

/// Reported starts of a song move about a little; only a bigger step is a seek or a stall.
const START_TOLERANCE: Duration = Duration::from_secs(2);

/// The album a song is on, with what's needed to find a public picture of it: addresses on the
/// library server must never be shared, since they carry the login.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlayingAlbum {
    pub title: String,
    pub artist: String,
    /// The specific edition.
    pub release: Option<Mbid>,
    pub release_group: Option<Mbid>,
}

/// A song that's playing right now, not paused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub album: Option<PlayingAlbum>,
    /// When the song would have started if it had played from its beginning without stopping.
    pub started: SystemTime,
    pub duration: Option<Duration>,
}

impl NowPlaying {
    /// Whether others would see no difference: the same song at the same place.
    pub fn looks_like(&self, other: &Self) -> bool {
        let apart = match self.started.duration_since(other.started) {
            Ok(later) => later,
            Err(earlier) => earlier.duration(),
        };
        apart < START_TOLERANCE
            && *self
                == Self {
                    started: self.started,
                    ..other.clone()
                }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PresenceStatus {
    /// Still looking for the first time.
    #[default]
    Connecting,
    Connected,
    /// The service's app isn't running on this computer, or doesn't let others connect.
    NotFound,
    /// It's there, but turned us away.
    Refused(String),
}

/// Shows others what's playing, such as on a chat profile.
pub trait Presence: Send + Sync + 'static {
    /// Show this, or nothing. Returns at once, and may be called as often as playback reports
    /// its position.
    fn show(&self, playing: Option<NowPlaying>);

    fn status(&self) -> PresenceStatus;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_steps_in_time_look_the_same() {
        let now = SystemTime::now();
        let song = |title: &str, offset_ms| NowPlaying {
            title: title.into(),
            artist: "Artist".into(),
            album: None,
            started: now + Duration::from_millis(offset_ms),
            duration: Some(Duration::from_secs(180)),
        };
        assert!(song("A", 0).looks_like(&song("A", 1500)));
        assert!(song("A", 1500).looks_like(&song("A", 0)));
        assert!(!song("A", 0).looks_like(&song("A", 2500)));
        assert!(!song("A", 2500).looks_like(&song("A", 0)));
        assert!(!song("A", 0).looks_like(&song("B", 0)));
    }
}
