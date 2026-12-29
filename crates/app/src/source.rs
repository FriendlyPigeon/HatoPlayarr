//! Where a batch of songs comes from, for playing, queueing or adding to a playlist: songs at
//! hand, or an album, artist or playlist to fetch first.

use std::collections::HashSet;
use std::sync::Arc;

use music_core::{
    AlbumId, ArtistId, ArtistRef, LibraryProvider, Playlist, PlaylistDetail, PlaylistId,
    RandomSongsQuery, Song, SongId,
};

use crate::services::describe;

/// How many of an artist's songs "play artist" fetches.
pub const ARTIST_SONGS: u32 = 300;
/// More songs than an artist has.
const ALL_SONGS: u32 = 10_000;
/// How many of a genre's songs "shuffle" fetches: as many as Navidrome gives at once.
const GENRE_SONGS: u32 = 500;
/// How many of an artist's songs their radio picks its first one from.
const RADIO_SEEDS: u32 = 50;

#[derive(Debug, Clone)]
pub enum SongSource {
    Songs(Vec<Song>),
    Album(AlbumId),
    Artist(ArtistId),
    Playlist(PlaylistId),
    /// Random songs of a genre.
    Genre(String),
}

impl SongSource {
    pub async fn resolve(self, library: Arc<dyn LibraryProvider>) -> Result<Vec<Song>, String> {
        let songs = match self {
            SongSource::Songs(songs) => return Ok(songs),
            SongSource::Album(id) => library.album(&id).await.map(|detail| detail.songs),
            SongSource::Artist(id) => artist_songs(library.as_ref(), &id, ARTIST_SONGS).await,
            SongSource::Playlist(id) => library.playlist(&id).await.map(|detail| detail.songs),
            SongSource::Genre(genre) => {
                let query = RandomSongsQuery {
                    genre: Some(genre),
                    limit: GENRE_SONGS,
                    ..RandomSongsQuery::default()
                };
                library.random_songs(&query).await
            }
        };
        songs.map_err(|e| describe(&e))
    }

    /// [`Self::resolve`] for keeping them: all of an artist's songs, not just enough to play.
    async fn resolve_all(self, library: Arc<dyn LibraryProvider>) -> Result<Vec<Song>, String> {
        match self {
            SongSource::Artist(id) => artist_songs(library.as_ref(), &id, ALL_SONGS)
                .await
                .map_err(|e| describe(&e)),
            other => other.resolve(library).await,
        }
    }
}

/// An artist's songs in discography order: oldest album first, then disc and track.
pub async fn artist_songs(
    library: &dyn LibraryProvider,
    artist: &ArtistId,
    limit: u32,
) -> music_core::Result<Vec<Song>> {
    let mut songs = library.artist_songs(artist, limit).await?;
    songs.sort_by(|a, b| {
        (a.year, &a.album, a.disc, a.track).cmp(&(b.year, &b.album, b.disc, b.track))
    });
    Ok(songs)
}

/// A song for an artist's radio to start with: any, but rather one of their own than one they're
/// only a guest on.
pub async fn radio_seed(
    library: Arc<dyn LibraryProvider>,
    artist: ArtistId,
) -> Result<Option<Song>, String> {
    let songs = library
        .artist_songs(&artist, RADIO_SEEDS)
        .await
        .map_err(|e| describe(&e))?;
    Ok(pick_seed(songs, &artist))
}

/// The songs come in random order.
fn pick_seed(mut songs: Vec<Song>, artist: &ArtistId) -> Option<Song> {
    let by_them = |credits: &[ArtistRef]| {
        let first = credits.first();
        first.is_some_and(|credit| credit.id.as_ref() == Some(artist))
    };
    let own = songs
        .iter()
        .position(|song| by_them(&song.album_artists) && by_them(&song.artists))
        .or_else(|| songs.iter().position(|song| by_them(&song.artists)))
        .unwrap_or(0);
    (!songs.is_empty()).then(|| songs.swap_remove(own))
}

/// What adding to a playlist did.
#[derive(Debug, Clone)]
pub struct Added {
    pub playlist: PlaylistId,
    pub name: String,
    pub added: Vec<SongId>,
    /// Songs that were in the playlist already, so weren't added again.
    pub already: usize,
}

impl Added {
    pub fn summary(&self) -> String {
        let name = &self.name;
        match (self.added.len(), self.already) {
            (0, 0) => format!("Nothing to add to {name}"),
            (0, _) => format!("Already in {name}"),
            (added, 0) => format!("Added {} to {name}", count(added)),
            (added, already) => {
                format!("Added {} to {name} ({already} already there)", count(added))
            }
        }
    }
}

fn count(n: usize) -> String {
    crate::format::count(n as u64, "song", "songs")
}

/// Add songs to a playlist, skipping any it already has (and repeats among them).
pub async fn add_to_playlist(
    library: Arc<dyn LibraryProvider>,
    playlist: PlaylistId,
    source: SongSource,
) -> Result<Added, String> {
    let songs = source.resolve_all(library.clone()).await?;
    let current = library
        .playlist(&playlist)
        .await
        .map_err(|e| describe(&e))?;
    let (new, already) = new_songs(&current.songs, &songs);
    if !new.is_empty() {
        library
            .add_to_playlist(&playlist, &new)
            .await
            .map_err(|e| describe(&e))?;
    }
    Ok(Added {
        playlist,
        name: current.playlist.name,
        added: new,
        already,
    })
}

/// Take what was added out of the playlist again, wherever it is by now.
pub async fn undo_add(library: Arc<dyn LibraryProvider>, added: Added) -> Result<Removed, String> {
    let current = library
        .playlist(&added.playlist)
        .await
        .map_err(|e| describe(&e))?;
    let songs = positions_of(&current.songs, &added.added)
        .into_iter()
        .map(|at| (at, current.songs[at].id.clone()))
        .collect();
    remove(library, current.playlist, songs).await
}

/// Songs taken out of a playlist and where they were, from top to bottom.
#[derive(Debug, Clone)]
pub struct Removed {
    pub playlist: PlaylistId,
    pub name: String,
    pub songs: Vec<(usize, SongId)>,
}

impl Removed {
    pub fn summary(&self) -> String {
        format!("Removed {} from {}", count(self.songs.len()), self.name)
    }

    pub fn undone(&self) -> String {
        format!("Put {} back in {}", count(self.songs.len()), self.name)
    }
}

/// Take songs out of a playlist, given where they are in it, from top to bottom.
pub async fn remove_from_playlist(
    library: Arc<dyn LibraryProvider>,
    playlist: PlaylistId,
    songs: Vec<(usize, SongId)>,
) -> Result<Removed, String> {
    let current = still_there(library.as_ref(), &playlist, &songs).await?;
    remove(library, current.playlist, songs).await
}

async fn remove(
    library: Arc<dyn LibraryProvider>,
    playlist: Playlist,
    songs: Vec<(usize, SongId)>,
) -> Result<Removed, String> {
    let positions: Vec<usize> = songs.iter().map(|(at, _)| *at).collect();
    library
        .remove_from_playlist(&playlist.id, &positions)
        .await
        .map_err(|e| describe(&e))?;
    Ok(Removed {
        playlist: playlist.id,
        name: playlist.name,
        songs,
    })
}

/// Put songs back that were taken out of a playlist, where they were if the server can do that.
pub async fn put_back(
    library: Arc<dyn LibraryProvider>,
    removed: Removed,
) -> Result<Removed, String> {
    let playlist = &removed.playlist;
    let current = library.playlist(playlist).await;
    let end = current.map_err(|e| describe(&e))?.songs.len();
    let ids: Vec<SongId> = removed.songs.iter().map(|(_, id)| id.clone()).collect();
    library
        .add_to_playlist(playlist, &ids)
        .await
        .map_err(|e| describe(&e))?;
    if library.capabilities().reorder_playlists {
        for (done, (at, _)) in removed.songs.iter().enumerate() {
            // Those before it are in their places already, the others wait at the end.
            let from = end + done;
            if *at < from {
                library
                    .move_in_playlist(playlist, from, *at)
                    .await
                    .map_err(|e| describe(&e))?;
            }
        }
    }
    Ok(removed)
}

/// Move songs within a playlist, one after the other; `songs` says which and where they are.
pub async fn move_in_playlist(
    library: Arc<dyn LibraryProvider>,
    playlist: PlaylistId,
    songs: Vec<(usize, SongId)>,
    moves: Vec<(usize, usize)>,
) -> Result<(), String> {
    still_there(library.as_ref(), &playlist, &songs).await?;
    for (from, to) in moves {
        library
            .move_in_playlist(&playlist, from, to)
            .await
            .map_err(|e| describe(&e))?;
    }
    Ok(())
}

/// The playlist as it is now, if these songs are still in these places. Otherwise it was changed
/// somewhere else, and going by the places would hit other songs.
async fn still_there(
    library: &dyn LibraryProvider,
    playlist: &PlaylistId,
    songs: &[(usize, SongId)],
) -> Result<PlaylistDetail, String> {
    let current = library.playlist(playlist).await.map_err(|e| describe(&e))?;
    let there = |(at, id): &(usize, SongId)| current.songs.get(*at).map(|s| &s.id) == Some(id);
    if songs.iter().all(there) {
        Ok(current)
    } else {
        Err("it was changed somewhere else. The list is up to date now".to_owned())
    }
}

/// Where these songs are, each once: the last place, should one be there twice by now.
fn positions_of(songs: &[Song], wanted: &[SongId]) -> Vec<usize> {
    let mut wanted: HashSet<&SongId> = wanted.iter().collect();
    let mut positions: Vec<usize> = (0..songs.len())
        .rev()
        .filter(|&i| wanted.remove(&songs[i].id))
        .collect();
    positions.reverse();
    positions
}

/// Create a playlist, with songs if there are any.
pub async fn create_playlist(
    library: Arc<dyn LibraryProvider>,
    name: String,
    source: Option<SongSource>,
) -> Result<Playlist, String> {
    let songs = match source {
        Some(source) => source.resolve_all(library.clone()).await?,
        None => Vec::new(),
    };
    let (ids, _) = new_songs(&[], &songs);
    library
        .create_playlist(&name, &ids)
        .await
        .map_err(|e| describe(&e))
}

/// The songs to add, each once and in order, leaving out what the playlist has; and how many
/// different songs it had already.
pub fn new_songs(existing: &[Song], adding: &[Song]) -> (Vec<SongId>, usize) {
    let existing: HashSet<&SongId> = existing.iter().map(|song| &song.id).collect();
    let mut seen = HashSet::new();
    let mut new = Vec::new();
    let mut already = 0;
    for song in adding {
        if !seen.insert(&song.id) {
            continue;
        }
        if existing.contains(&song.id) {
            already += 1;
        } else {
            new.push(song.id.clone());
        }
    }
    (new, already)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(ids: &[&str]) -> Vec<Song> {
        let library = music_core::memory::MemoryLibrary::generate(1, 1, ids.len(), &["Rock"]);
        library
            .songs
            .into_iter()
            .zip(ids)
            .map(|(mut song, id)| {
                song.id = (*id).into();
                song
            })
            .collect()
    }

    #[test]
    fn skips_songs_already_there_and_repeats() {
        let (new, already) = new_songs(&songs(&["a", "b"]), &songs(&["b", "c", "c", "a", "d"]));
        let new: Vec<&str> = new.iter().map(|id| id.as_str()).collect();
        assert_eq!(new, vec!["c", "d"]);
        assert_eq!(already, 2);
    }

    #[test]
    fn undoing_finds_the_songs_where_they_are_now() {
        let now = songs(&["new", "old", "x", "new", "newer"]);
        let added = ["new".into(), "newer".into(), "removed since".into()];
        assert_eq!(positions_of(&now, &added), [3, 4]);
        assert_eq!(positions_of(&now, &[]), [0_usize; 0]);
    }

    /// A library with songs `so1.1.1` to `so1.1.8`, and a playlist with some of them by number.
    async fn library_with_playlist(songs: &str) -> Arc<dyn LibraryProvider> {
        let library = music_core::memory::MemoryLibrary::generate(1, 1, 8, &["Rock"]);
        let ids: Vec<SongId> = songs.chars().map(song).collect();
        library.create_playlist("Mix", &ids).await.unwrap();
        Arc::new(library)
    }

    fn song(number: char) -> SongId {
        format!("so1.1.{number}").as_str().into()
    }

    async fn in_playlist(library: &Arc<dyn LibraryProvider>) -> String {
        let detail = library.playlist(&"Mix".into()).await.unwrap();
        let ids = detail.songs.iter().map(|song| song.id.as_str());
        ids.map(|id| id.replace("so1.1.", "")).collect()
    }

    fn picked(songs: &[(usize, char)]) -> Vec<(usize, SongId)> {
        songs.iter().map(|(at, n)| (*at, song(*n))).collect()
    }

    #[tokio::test]
    async fn removed_songs_go_back_where_they_were() {
        let library = library_with_playlist("1234515").await;
        let songs = picked(&[(0, '1'), (3, '4'), (4, '5'), (6, '5')]);
        let removed = remove_from_playlist(library.clone(), "Mix".into(), songs)
            .await
            .unwrap();
        assert_eq!(removed.summary(), "Removed 4 songs from Mix");
        assert_eq!(in_playlist(&library).await, "231");
        // Something else was added meanwhile.
        let added = add_to_playlist(library.clone(), "Mix".into(), SongSource::Songs(vec![]));
        added.await.unwrap();
        library
            .add_to_playlist(&"Mix".into(), &[song('8')])
            .await
            .unwrap();
        let undone = put_back(library.clone(), removed).await.unwrap();
        assert_eq!(undone.undone(), "Put 4 songs back in Mix");
        assert_eq!(in_playlist(&library).await, "12345158");
    }

    #[tokio::test]
    async fn only_removes_songs_that_are_still_there() {
        let library = library_with_playlist("12345").await;
        let playlist = PlaylistId::from("Mix");
        library.remove_from_playlist(&playlist, &[0]).await.unwrap();
        let songs = picked(&[(1, '2'), (2, '3')]);
        remove_from_playlist(library.clone(), playlist.clone(), songs.clone())
            .await
            .unwrap_err();
        move_in_playlist(library.clone(), playlist, songs, vec![(1, 0), (2, 1)])
            .await
            .unwrap_err();
        assert_eq!(in_playlist(&library).await, "2345", "left alone");
    }

    #[tokio::test]
    async fn songs_move_together_in_a_playlist() {
        let library = library_with_playlist("123456").await;
        let songs = picked(&[(0, '1'), (2, '3'), (5, '6')]);
        let moves = crate::reorder::moves(&[0, 2, 5], 4);
        move_in_playlist(library.clone(), "Mix".into(), songs, moves)
            .await
            .unwrap();
        assert_eq!(in_playlist(&library).await, "241365");
    }

    #[test]
    fn an_artists_radio_starts_with_a_song_of_their_own() {
        let by = |name: &str| ArtistRef {
            id: Some(name.into()),
            name: name.into(),
            mbid: None,
        };
        let mut all = songs(&["guest", "lead", "own", "own too"]);
        let credits = [
            (vec!["X", "me"], "X"),
            (vec!["me", "X"], "Various Artists"),
            (vec!["me"], "me"),
            (vec!["me"], "me"),
        ];
        for (song, (artists, album_artist)) in all.iter_mut().zip(credits) {
            song.artists = artists.into_iter().map(by).collect();
            song.album_artists = vec![by(album_artist)];
        }
        let picked = |songs: &[Song]| pick_seed(songs.to_vec(), &"me".into()).map(|s| s.id);
        assert_eq!(picked(&all), Some("own".into()));
        assert_eq!(picked(&all[..2]), Some("lead".into()));
        assert_eq!(picked(&all[..1]), Some("guest".into()));
        assert_eq!(picked(&[]), None);
    }

    #[test]
    fn summaries() {
        let added = |added: usize, already| Added {
            playlist: "p".into(),
            name: "Road Trip".into(),
            added: (0..added).map(|i| i.to_string().into()).collect(),
            already,
        };
        assert_eq!(added(12, 0).summary(), "Added 12 songs to Road Trip");
        assert_eq!(
            added(1, 2).summary(),
            "Added 1 song to Road Trip (2 already there)"
        );
        assert_eq!(added(0, 3).summary(), "Already in Road Trip");
    }
}
