//! What's playing, as shown to others (on Discord) when that's turned on.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use music_core::{
    AlbumId, LibraryProvider, Mbid, NowPlaying, PlayingAlbum, Presence, PresenceStatus,
};
use player::{PlaybackStatus, PlayerSnapshot};

/// An album's IDs, which songs don't carry themselves. They lead to a public picture of the
/// cover: the library's own picture addresses contain the login.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AlbumIds {
    release: Option<Mbid>,
    release_group: Option<Mbid>,
}

#[derive(Debug, Clone)]
pub enum Event {
    AlbumFound(AlbumId, AlbumIds),
}

#[derive(Default)]
pub struct State {
    /// `None` while turned off.
    pub service: Option<Arc<dyn Presence>>,
    /// Albums that were looked up, without IDs until the answer is there.
    pub albums: HashMap<AlbumId, AlbumIds>,
}

impl State {
    pub fn status(&self) -> Option<PresenceStatus> {
        self.service.as_ref().map(|service| service.status())
    }

    /// Show what's playing now. Returns an album to [`look_up`] first, if its IDs aren't known.
    pub fn update(
        &mut self,
        snapshot: &PlayerSnapshot,
        position: Duration,
        duration: Option<Duration>,
    ) -> Option<AlbumId> {
        let service = self.service.as_ref()?;
        let playing = now_playing(snapshot, position, duration, &self.albums);
        let album = playing
            .is_some()
            .then(|| snapshot.current_song()?.album_id.clone())
            .flatten()
            .filter(|album| !self.albums.contains_key(album));
        service.show(playing);
        if let Some(album) = &album {
            self.albums.insert(album.clone(), AlbumIds::default());
        }
        album
    }
}

/// Albums that can't be looked up are left without IDs, and found by their names instead.
pub async fn look_up(library: Arc<dyn LibraryProvider>, id: AlbumId) -> Event {
    let ids = match library.album(&id).await {
        Ok(detail) => AlbumIds {
            release: detail.album.release_mbid,
            release_group: detail.album.mbid,
        },
        Err(error) => {
            tracing::debug!(%error, "couldn't look up the playing album");
            AlbumIds::default()
        }
    };
    Event::AlbumFound(id, ids)
}

/// `None` unless a song is really playing: not paused, and not an album still on its way.
fn now_playing(
    snapshot: &PlayerSnapshot,
    position: Duration,
    duration: Option<Duration>,
    albums: &HashMap<AlbumId, AlbumIds>,
) -> Option<NowPlaying> {
    if snapshot.status != PlaybackStatus::Playing {
        return None;
    }
    let song = snapshot.current_song()?;
    let ids = song
        .album_id
        .as_ref()
        .and_then(|id| albums.get(id))
        .cloned()
        .unwrap_or_default();
    let album = song.album.clone().map(|title| PlayingAlbum {
        title,
        artist: song
            .primary_album_artist()
            .map(|artist| artist.name.clone())
            .unwrap_or_default(),
        release: ids.release,
        release_group: ids.release_group,
    });
    Some(NowPlaying {
        title: song.title.clone(),
        artist: song.artist_line(),
        album,
        started: SystemTime::now()
            .checked_sub(position)
            .unwrap_or_else(SystemTime::now),
        duration: song.duration.or(duration),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use music_core::memory::MemoryLibrary;
    use player::Queue;

    use super::*;

    #[derive(Default)]
    struct Shown(Mutex<Vec<Option<NowPlaying>>>);

    impl Presence for Shown {
        fn show(&self, playing: Option<NowPlaying>) {
            self.0.lock().unwrap().push(playing);
        }

        fn status(&self) -> PresenceStatus {
            PresenceStatus::Connected
        }
    }

    #[test]
    fn shows_only_what_plays_and_looks_albums_up_once() {
        let songs = MemoryLibrary::generate(1, 1, 2, &["Rock"]).songs;
        let song = songs[0].clone();
        let mut queue = Queue::new();
        queue.replace(songs, 0);
        let mut snapshot = PlayerSnapshot {
            queue: Arc::new(queue),
            status: PlaybackStatus::Playing,
            ..PlayerSnapshot::default()
        };
        let position = Duration::from_secs(30);

        let mut state = State::default();
        assert_eq!(state.update(&snapshot, position, None), None);
        assert!(state.albums.is_empty(), "turned off, nothing is looked up");

        let shown = Arc::new(Shown::default());
        state.service = Some(shown.clone());
        assert_eq!(state.update(&snapshot, position, None), song.album_id);
        assert_eq!(state.update(&snapshot, position, None), None);
        let ids = AlbumIds {
            release: Some("release".into()),
            release_group: Some("group".into()),
        };
        state.albums.insert(song.album_id.clone().unwrap(), ids);
        state.update(&snapshot, position, None);
        snapshot.status = PlaybackStatus::Paused;
        state.update(&snapshot, position, None);

        let shown = shown.0.lock().unwrap();
        let [Some(first), Some(_), Some(found), None] = shown.as_slice() else {
            panic!("{shown:?}");
        };
        assert_eq!(first.title, song.title);
        assert_eq!(first.artist, song.artist_line());
        let played = first.started.elapsed().unwrap();
        assert!(played >= position && played < position + Duration::from_secs(5));
        let (first, found) = (first.album.as_ref(), found.album.as_ref());
        assert_eq!(first.unwrap().release, None);
        assert_eq!(first.map(|album| &album.title), song.album.as_ref());
        assert_eq!(found.unwrap().release, Some("release".into()));
        assert_eq!(found.unwrap().release_group, Some("group".into()));
    }
}
