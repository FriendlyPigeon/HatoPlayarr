//! How loud songs are, and how much louder or quieter to play them so they sound alike.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use audio_engine::Loudness;
use music_core::{AlbumId, SongId};
use serde::{Deserialize, Serialize};

/// Every song should end up this loud: what streaming services aim for, too.
const TARGET_LUFS: f32 = -14.0;
/// Quiet songs are only raised until their loudest moment gets here (dB below full scale), so
/// they never distort.
const CEILING_DB: f32 = -1.0;
/// Nearly silent recordings are mostly noise.
const MOST_RAISED_DB: f32 = 12.0;
/// The meter's result for silence.
const SILENCE_LUFS: f32 = -70.0;
/// For songs that aren't measured yet, when no others are either.
const USUAL_GAIN_DB: f32 = -6.0;

/// How many dB to raise (or lower, if negative) something this loud.
pub(crate) fn gain_db(loudness: Loudness) -> f32 {
    if loudness.lufs <= SILENCE_LUFS {
        return 0.0;
    }
    let wanted = TARGET_LUFS - loudness.lufs;
    if wanted <= 0.0 {
        return wanted;
    }
    let room = (CEILING_DB - 20.0 * loudness.peak.max(1e-6).log10()).max(0.0);
    wanted.min(room).min(MOST_RAISED_DB)
}

/// The loudness of songs played one after the other.
fn together(songs: impl IntoIterator<Item = (Loudness, Option<Duration>)>) -> Option<Loudness> {
    let (mut energy, mut seconds, mut peak) = (0.0, 0.0, 0.0f32);
    for (loudness, duration) in songs {
        // Silence doesn't make the rest any quieter.
        if loudness.lufs <= SILENCE_LUFS {
            continue;
        }
        let length = duration.map_or(180.0, |d| d.as_secs_f64().max(1.0));
        energy += length * 10f64.powf(f64::from(loudness.lufs) / 10.0);
        seconds += length;
        peak = peak.max(loudness.peak);
    }
    (seconds > 0.0).then(|| Loudness {
        lufs: (10.0 * (energy / seconds).log10()) as f32,
        peak,
    })
}

/// What has been measured of one server's library.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Levels {
    songs: HashMap<SongId, Loudness>,
    /// Only albums of which every song is measured.
    albums: HashMap<AlbumId, Loudness>,
}

/// How far measuring the whole library has come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MeasuringProgress {
    /// Songs that are measured or couldn't be.
    pub done: usize,
    /// 0 until the library's songs are listed.
    pub total: usize,
}

/// [`Levels`] shared between the player, which fills them in, and the app, which keeps them.
#[derive(Debug, Clone, Default)]
pub struct LevelStore(Arc<Mutex<Inner>>);

#[derive(Debug, Default)]
struct Inner {
    levels: Levels,
    unsaved: bool,
    progress: Option<MeasuringProgress>,
}

impl LevelStore {
    pub fn new(levels: Levels) -> Self {
        Self(Arc::new(Mutex::new(Inner {
            levels,
            ..Inner::default()
        })))
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().expect("levels lock poisoned")
    }

    /// Everything measured, if there's something new since the last call.
    pub fn take_unsaved(&self) -> Option<Levels> {
        let mut inner = self.lock();
        std::mem::take(&mut inner.unsaved).then(|| inner.levels.clone())
    }

    /// The number of measured songs.
    pub fn measured(&self) -> usize {
        self.lock().levels.songs.len()
    }

    /// `None` unless the whole library is being measured.
    pub fn progress(&self) -> Option<MeasuringProgress> {
        self.lock().progress
    }

    pub(crate) fn set_progress(&self, progress: Option<MeasuringProgress>) {
        self.lock().progress = progress;
    }

    pub(crate) fn has_song(&self, song: &SongId) -> bool {
        self.lock().levels.songs.contains_key(song)
    }

    pub(crate) fn has_album(&self, album: &AlbumId) -> bool {
        self.lock().levels.albums.contains_key(album)
    }

    pub(crate) fn add_song(&self, song: SongId, loudness: Loudness) {
        let mut inner = self.lock();
        inner.levels.songs.insert(song, loudness);
        inner.unsaved = true;
    }

    /// Level an album as a whole if all `songs`, which should be the entire album, are measured.
    pub(crate) fn complete_album<'a>(
        &self,
        album: &AlbumId,
        songs: impl IntoIterator<Item = &'a (SongId, Option<Duration>)>,
    ) {
        let mut inner = self.lock();
        let measured: Option<Vec<_>> = songs
            .into_iter()
            .map(|(id, duration)| Some((*inner.levels.songs.get(id)?, *duration)))
            .collect();
        if let Some(loudness) = measured.and_then(together) {
            inner.levels.albums.insert(album.clone(), loudness);
            inner.unsaved = true;
        }
    }

    pub(crate) fn song_gain(&self, song: &SongId) -> Option<f32> {
        self.lock().levels.songs.get(song).copied().map(gain_db)
    }

    pub(crate) fn album_gain(&self, album: &AlbumId) -> Option<f32> {
        self.lock().levels.albums.get(album).copied().map(gain_db)
    }

    /// The most likely gain for a song that isn't measured. Never raises it: it may be loud.
    pub(crate) fn usual_gain(&self) -> f32 {
        let inner = self.lock();
        let mut gains: Vec<f32> = inner.levels.songs.values().copied().map(gain_db).collect();
        if gains.is_empty() {
            return USUAL_GAIN_DB;
        }
        let middle = gains.len() / 2;
        gains
            .select_nth_unstable_by(middle, f32::total_cmp)
            .1
            .min(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loudness(lufs: f32, peak: f32) -> Loudness {
        Loudness { lufs, peak }
    }

    fn id(name: &str) -> SongId {
        SongId(name.into())
    }

    #[test]
    fn songs_end_up_equally_loud_without_distorting() {
        assert_eq!(gain_db(loudness(-8.5, 1.1)), -5.5);
        assert_eq!(gain_db(loudness(-14.0, 1.0)), 0.0);
        // Room for the whole 6 dB, for some of it, and for nothing.
        assert_eq!(gain_db(loudness(-20.0, 0.1)), 6.0);
        assert!((gain_db(loudness(-20.0, 0.5)) - 5.02).abs() < 0.01);
        assert_eq!(gain_db(loudness(-20.0, 1.0)), 0.0);
        // Hardly anything to hear.
        assert_eq!(gain_db(loudness(-55.0, 0.001)), 12.0);
        assert_eq!(gain_db(loudness(-70.0, 0.0)), 0.0);
    }

    #[test]
    fn an_album_is_as_loud_as_its_songs_together() {
        let minutes = |m: u64| Some(Duration::from_secs(60 * m));
        let store = LevelStore::default();
        let album = AlbumId("album".into());
        let songs = [
            (id("loud"), minutes(5)),
            (id("quiet"), minutes(5)),
            (id("silent"), minutes(20)),
        ];
        store.add_song(id("loud"), loudness(-8.0, 0.9));
        store.add_song(id("quiet"), loudness(-28.0, 1.0));
        store.complete_album(&album, &songs);
        assert_eq!(store.album_gain(&album), None, "one song is missing");

        store.add_song(id("silent"), loudness(-70.0, 0.0));
        store.complete_album(&album, &songs);
        // Half the time at -8, half at next to nothing: 3 dB below the loud song.
        let gain = store.album_gain(&album).unwrap();
        assert!((gain + 3.0).abs() < 0.1, "{gain}");

        store.complete_album(&AlbumId("empty".into()), &[]);
        assert!(!store.has_album(&AlbumId("empty".into())));
    }

    #[test]
    fn unmeasured_songs_are_played_like_most_others() {
        let store = LevelStore::default();
        assert_eq!(store.usual_gain(), USUAL_GAIN_DB);
        for (name, lufs) in [("a", -10.0), ("b", -9.0), ("c", -2.0)] {
            store.add_song(id(name), loudness(lufs, 1.0));
        }
        assert_eq!(store.usual_gain(), -5.0);

        let quiet = LevelStore::default();
        quiet.add_song(id("quiet"), loudness(-24.0, 0.1));
        assert_eq!(quiet.usual_gain(), 0.0);
    }

    #[test]
    fn only_news_is_saved() {
        let store = LevelStore::default();
        assert_eq!(store.take_unsaved(), None);
        store.add_song(id("a"), loudness(-10.0, 1.0));
        let saved = store.take_unsaved().unwrap();
        assert_eq!(store.take_unsaved(), None);

        let json = serde_json::to_string(&saved).unwrap();
        let loaded = LevelStore::new(serde_json::from_str(&json).unwrap());
        assert_eq!(loaded.measured(), 1);
        assert_eq!(loaded.song_gain(&id("a")), Some(-4.0));
        assert_eq!(loaded.take_unsaved(), None);
    }
}
