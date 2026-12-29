//! An in-memory [`LibraryProvider`] for tests and offline UI work.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use url::Url;

use crate::error::{ProviderError, Result};
use crate::ids::{AlbumId, ArtistId, CoverArtId, Mbid, PlaylistId, SongId};
use crate::library::{
    AlbumQuery, LibraryCapabilities, LibraryProvider, RandomSongsQuery, SearchLimits, SongQuery,
};
use crate::media::{MediaSource, StreamOptions};
use crate::model::{
    Album, AlbumDetail, Artist, ArtistRef, Page, Playlist, PlaylistDetail, SearchResults, Song,
};

#[derive(Default)]
pub struct MemoryLibrary {
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub songs: Vec<Song>,
    /// What `similar_songs` returns for a seed song.
    pub similar: HashMap<SongId, Vec<SongId>>,
    scrobbles: Mutex<Vec<(SongId, bool)>>,
    /// Their IDs are their names.
    playlists: Mutex<HashMap<PlaylistId, Vec<Song>>>,
    /// Rotates "random" results so repeated calls differ, deterministically.
    rotation: AtomicUsize,
}

impl MemoryLibrary {
    /// A deterministic library: `artists` artists × `albums` albums × `songs` songs each.
    ///
    /// IDs look like `ar1`, `al1.2`, `so1.2.3`; artist MBIDs like `mbid-ar1`; artist `a` gets
    /// genre `genres[a % genres.len()]`.
    pub fn generate(artists: usize, albums: usize, songs: usize, genres: &[&str]) -> Self {
        let mut library = Self::default();
        for a in 1..=artists {
            let genre = genres
                .get((a - 1) % genres.len().max(1))
                .map(|g| (*g).to_owned());
            let artist_ref = ArtistRef {
                id: Some(ArtistId(format!("ar{a}"))),
                name: format!("Artist {a}"),
                mbid: Some(Mbid(format!("mbid-ar{a}"))),
            };
            library.artists.push(Artist {
                id: ArtistId(format!("ar{a}")),
                name: artist_ref.name.clone(),
                album_count: Some(albums as u32),
                cover_art: None,
                image_url: None,
                starred: false,
                mbid: artist_ref.mbid.clone(),
            });
            for b in 1..=albums {
                let album_id = AlbumId(format!("al{a}.{b}"));
                library.albums.push(Album {
                    id: album_id.clone(),
                    name: format!("Album {a}.{b}"),
                    artists: vec![artist_ref.clone()],
                    year: Some(2000 + b as i32),
                    genres: genre.clone().into_iter().collect(),
                    song_count: Some(songs as u32),
                    duration: Some(Duration::from_secs(180 * songs as u64)),
                    cover_art: Some(CoverArtId(album_id.0.clone())),
                    starred: false,
                    rating: None,
                    play_count: None,
                    release_types: vec!["album".into()],
                    mbid: Some(Mbid(format!("mbid-rg{a}.{b}"))),
                    release_mbid: None,
                });
                for s in 1..=songs {
                    library.songs.push(Song {
                        id: SongId(format!("so{a}.{b}.{s}")),
                        title: format!("Song {a}.{b}.{s}"),
                        album: Some(format!("Album {a}.{b}")),
                        album_id: Some(album_id.clone()),
                        artists: vec![artist_ref.clone()],
                        album_artists: vec![artist_ref.clone()],
                        duration: Some(Duration::from_secs(180)),
                        track: Some(s as u32),
                        disc: Some(1),
                        year: Some(2000 + b as i32),
                        genres: genre.clone().into_iter().collect(),
                        cover_art: Some(CoverArtId(album_id.0.clone())),
                        replay_gain: None,
                        bitrate_kbps: Some(320),
                        suffix: Some("mp3".into()),
                        starred: false,
                        rating: None,
                        play_count: None,
                        mbid: None,
                    });
                }
            }
        }
        library
    }

    pub fn song_by_id(&self, id: &str) -> Song {
        self.songs
            .iter()
            .find(|s| s.id.as_str() == id)
            .cloned()
            .unwrap_or_else(|| panic!("no song {id}"))
    }

    /// Recorded `(song, submission)` scrobble calls.
    pub fn scrobbles(&self) -> Vec<(SongId, bool)> {
        self.scrobbles.lock().unwrap().clone()
    }

    fn change_playlist(&self, id: &PlaylistId, change: impl FnOnce(&mut Vec<Song>)) -> Result<()> {
        let mut playlists = self.playlists.lock().unwrap();
        change(playlists.get_mut(id).ok_or(ProviderError::NotFound)?);
        Ok(())
    }

    fn rotated<T: Clone>(&self, items: Vec<T>, limit: u32) -> Vec<T> {
        if items.is_empty() {
            return items;
        }
        let shift = self.rotation.fetch_add(7, Ordering::Relaxed) % items.len();
        let mut items = items;
        items.rotate_left(shift);
        items.truncate(limit as usize);
        items
    }
}

#[async_trait]
impl LibraryProvider for MemoryLibrary {
    fn name(&self) -> &str {
        "Memory"
    }

    fn capabilities(&self) -> LibraryCapabilities {
        LibraryCapabilities {
            similar_songs: true,
            reorder_playlists: true,
            ..LibraryCapabilities::default()
        }
    }

    async fn ping(&self) -> Result<()> {
        Ok(())
    }

    async fn artists(&self) -> Result<Vec<Artist>> {
        Ok(self.artists.clone())
    }

    async fn artist(&self, id: &ArtistId) -> Result<Artist> {
        self.artists
            .iter()
            .find(|a| &a.id == id)
            .cloned()
            .ok_or(ProviderError::NotFound)
    }

    async fn artist_albums(&self, id: &ArtistId) -> Result<Vec<Album>> {
        Ok(self
            .albums
            .iter()
            .filter(|a| a.artists.iter().any(|r| r.id.as_ref() == Some(id)))
            .cloned()
            .collect())
    }

    async fn albums(&self, query: &AlbumQuery) -> Result<Page<Album>> {
        let items = self
            .albums
            .iter()
            .skip(query.offset as usize)
            .take(query.limit as usize)
            .cloned()
            .collect();
        Ok(Page::new(items, Some(self.albums.len() as u32)))
    }

    async fn album(&self, id: &AlbumId) -> Result<AlbumDetail> {
        let album = self
            .albums
            .iter()
            .find(|a| &a.id == id)
            .cloned()
            .ok_or(ProviderError::NotFound)?;
        let songs = self
            .songs
            .iter()
            .filter(|s| s.album_id.as_ref() == Some(id))
            .cloned()
            .collect();
        Ok(AlbumDetail { album, songs })
    }

    async fn song(&self, id: &SongId) -> Result<Song> {
        self.songs
            .iter()
            .find(|s| &s.id == id)
            .cloned()
            .ok_or(ProviderError::NotFound)
    }

    async fn songs(&self, query: &SongQuery) -> Result<Page<Song>> {
        let items = self
            .songs
            .iter()
            .skip(query.offset as usize)
            .take(query.limit as usize)
            .cloned()
            .collect();
        Ok(Page::new(items, Some(self.songs.len() as u32)))
    }

    async fn random_songs(&self, query: &RandomSongsQuery) -> Result<Vec<Song>> {
        let matching = self
            .songs
            .iter()
            .filter(|s| query.genre.as_ref().is_none_or(|g| s.genres.contains(g)))
            .cloned()
            .collect();
        Ok(self.rotated(matching, query.limit))
    }

    async fn similar_songs(&self, song: &SongId, limit: u32) -> Result<Vec<Song>> {
        let ids = self.similar.get(song).cloned().unwrap_or_default();
        Ok(self
            .songs
            .iter()
            .filter(|s| ids.contains(&s.id))
            .take(limit as usize)
            .cloned()
            .collect())
    }

    async fn artist_songs(&self, artist: &ArtistId, limit: u32) -> Result<Vec<Song>> {
        let matching = self
            .songs
            .iter()
            .filter(|s| {
                s.album_artists
                    .iter()
                    .any(|a| a.id.as_ref() == Some(artist))
            })
            .cloned()
            .collect();
        Ok(self.rotated(matching, limit))
    }

    async fn find_albums(&self, title_or_mbid: &str) -> Result<Vec<Album>> {
        let found = self
            .search(title_or_mbid, SearchLimits::default())
            .await?
            .albums;
        Ok(if found.is_empty() {
            self.albums
                .iter()
                .filter(|a| a.mbid.as_ref().is_some_and(|m| m.as_str() == title_or_mbid))
                .cloned()
                .collect()
        } else {
            found
        })
    }

    async fn search(&self, term: &str, limits: SearchLimits) -> Result<SearchResults> {
        let term = term.to_lowercase();
        let hit = |name: &str| name.to_lowercase().contains(&term);
        Ok(SearchResults {
            artists: self
                .artists
                .iter()
                .filter(|a| hit(&a.name))
                .take(limits.artists as usize)
                .cloned()
                .collect(),
            albums: self
                .albums
                .iter()
                .filter(|a| hit(&a.name))
                .take(limits.albums as usize)
                .cloned()
                .collect(),
            songs: self
                .songs
                .iter()
                .filter(|s| hit(&s.title))
                .take(limits.songs as usize)
                .cloned()
                .collect(),
        })
    }

    async fn playlist(&self, id: &PlaylistId) -> Result<PlaylistDetail> {
        let playlists = self.playlists.lock().unwrap();
        let songs = playlists.get(id).ok_or(ProviderError::NotFound)?.clone();
        Ok(PlaylistDetail {
            playlist: Playlist {
                id: id.clone(),
                name: id.to_string(),
                comment: None,
                owner: None,
                public: false,
                song_count: songs.len() as u32,
                duration: None,
                cover_art: None,
                editable: true,
            },
            songs,
        })
    }

    async fn create_playlist(&self, name: &str, songs: &[SongId]) -> Result<Playlist> {
        let id = PlaylistId(name.to_owned());
        self.playlists
            .lock()
            .unwrap()
            .insert(id.clone(), Vec::new());
        self.add_to_playlist(&id, songs).await?;
        Ok(self.playlist(&id).await?.playlist)
    }

    async fn add_to_playlist(&self, id: &PlaylistId, songs: &[SongId]) -> Result<()> {
        let songs = songs.iter().map(|song| self.song_by_id(song.as_str()));
        self.change_playlist(id, |playlist| playlist.extend(songs))
    }

    async fn remove_from_playlist(&self, id: &PlaylistId, positions: &[usize]) -> Result<()> {
        self.change_playlist(id, |playlist| {
            let mut at = 0..;
            playlist.retain(|_| !positions.contains(&at.next().unwrap_or_default()));
        })
    }

    async fn move_in_playlist(&self, id: &PlaylistId, from: usize, to: usize) -> Result<()> {
        self.change_playlist(id, |playlist| {
            let song = playlist.remove(from);
            playlist.insert(to, song);
        })
    }

    async fn scrobble(&self, song: &SongId, submission: bool) -> Result<()> {
        self.scrobbles
            .lock()
            .unwrap()
            .push((song.clone(), submission));
        Ok(())
    }

    fn stream_source(&self, song: &Song, _options: &StreamOptions) -> Result<MediaSource> {
        let url = Url::parse(&format!("memory://song/{}", song.id))
            .map_err(|e| ProviderError::Other(e.to_string()))?;
        Ok(MediaSource {
            url,
            headers: Vec::new(),
            duration_hint: song.duration,
            gain_db: None,
        })
    }

    fn cover_art_url(&self, id: &CoverArtId, _size: Option<u32>) -> Result<Url> {
        Url::parse(&format!("memory://cover/{id}")).map_err(|e| ProviderError::Other(e.to_string()))
    }
}
