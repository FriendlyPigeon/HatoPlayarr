//! The library slot: music you own and can stream.

use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::{ProviderError, Result};
use crate::ids::{AlbumId, ArtistId, CoverArtId, PlaylistId, SongId};
use crate::media::{MediaSource, StreamOptions};
use crate::model::{
    Album, AlbumDetail, Artist, ArtistInfo, Genre, Lyrics, Page, Playlist, PlaylistDetail,
    SavedQueue, SearchResults, Song,
};

/// What a library provider can do beyond the basics, so the UI can hide what's missing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryCapabilities {
    /// `similar_songs` returns results (may still be empty if the server has no agent).
    pub similar_songs: bool,
    pub top_songs: bool,
    pub lyrics: bool,
    pub ratings: bool,
    pub play_queue_sync: bool,
    /// The provider can trigger a library rescan (may still need admin rights).
    pub rescan: bool,
    /// Album lists report a total count.
    pub album_totals: bool,
    /// [`LibraryProvider::move_in_playlist`] works.
    pub reorder_playlists: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AlbumSort {
    /// Recently added to the library.
    RecentlyAdded,
    RecentlyPlayed,
    MostPlayed,
    Random,
    Name,
    Artist,
    Year,
    Starred,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AlbumQuery {
    pub sort: AlbumSort,
    pub descending: bool,
    pub genre: Option<String>,
    pub offset: u32,
    pub limit: u32,
}

impl AlbumQuery {
    pub fn new(sort: AlbumSort, offset: u32, limit: u32) -> Self {
        Self {
            sort,
            descending: false,
            genre: None,
            offset,
            limit,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SongSort {
    Title,
    Artist,
    Album,
    RecentlyAdded,
    MostPlayed,
    Year,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SongQuery {
    pub sort: SongSort,
    pub descending: bool,
    pub offset: u32,
    pub limit: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RandomSongsQuery {
    pub genre: Option<String>,
    pub from_year: Option<i32>,
    pub to_year: Option<i32>,
    pub limit: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SearchLimits {
    pub artists: u32,
    pub albums: u32,
    pub songs: u32,
}

impl Default for SearchLimits {
    fn default() -> Self {
        Self {
            artists: 10,
            albums: 10,
            songs: 20,
        }
    }
}

/// Something that can be starred or rated.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LibraryItemId {
    Artist(ArtistId),
    Album(AlbumId),
    Song(SongId),
}

/// A library backend (Navidrome, Jellyfin, ...).
///
/// Only browsing, playback and search are required. The rest have default implementations
/// that return [`ProviderError::Unsupported`]; check [`LibraryProvider::capabilities`] to avoid
/// showing dead UI.
#[async_trait]
pub trait LibraryProvider: Send + Sync + 'static {
    /// Short display name, e.g. "Navidrome".
    fn name(&self) -> &str;
    fn capabilities(&self) -> LibraryCapabilities;

    /// Check that the server is reachable and the credentials work.
    async fn ping(&self) -> Result<()>;

    async fn artists(&self) -> Result<Vec<Artist>>;
    async fn artist(&self, id: &ArtistId) -> Result<Artist>;
    /// All albums credited to the artist, with release-group MBIDs where the provider has them.
    async fn artist_albums(&self, id: &ArtistId) -> Result<Vec<Album>>;
    async fn albums(&self, query: &AlbumQuery) -> Result<Page<Album>>;
    async fn album(&self, id: &AlbumId) -> Result<AlbumDetail>;
    async fn song(&self, id: &SongId) -> Result<Song>;
    async fn random_songs(&self, query: &RandomSongsQuery) -> Result<Vec<Song>>;
    async fn search(&self, term: &str, limits: SearchLimits) -> Result<SearchResults>;
    /// Albums by title, or by release-group MBID where the server can look those up. Looser
    /// matches may be among them, so check. Unlike `search`, these have their MBIDs.
    async fn find_albums(&self, title_or_mbid: &str) -> Result<Vec<Album>>;

    fn stream_source(&self, song: &Song, options: &StreamOptions) -> Result<MediaSource>;
    fn cover_art_url(&self, id: &CoverArtId, size: Option<u32>) -> Result<Url>;

    async fn artist_info(&self, _id: &ArtistId) -> Result<ArtistInfo> {
        Ok(ArtistInfo::default())
    }
    async fn top_songs(&self, _artist: &Artist, _limit: u32) -> Result<Vec<Song>> {
        Err(ProviderError::Unsupported("top songs"))
    }
    async fn songs(&self, _query: &SongQuery) -> Result<Page<Song>> {
        Err(ProviderError::Unsupported("song list"))
    }
    /// Songs from the library similar to `song` (may be empty if the server has no agent).
    async fn similar_songs(&self, _song: &SongId, _limit: u32) -> Result<Vec<Song>> {
        Err(ProviderError::Unsupported("similar songs"))
    }
    /// Random songs by one artist.
    async fn artist_songs(&self, _artist: &ArtistId, _limit: u32) -> Result<Vec<Song>> {
        Err(ProviderError::Unsupported("artist songs"))
    }
    async fn genres(&self) -> Result<Vec<Genre>> {
        Err(ProviderError::Unsupported("genres"))
    }

    async fn playlists(&self) -> Result<Vec<Playlist>> {
        Err(ProviderError::Unsupported("playlists"))
    }
    async fn playlist(&self, _id: &PlaylistId) -> Result<PlaylistDetail> {
        Err(ProviderError::Unsupported("playlists"))
    }
    async fn create_playlist(&self, _name: &str, _songs: &[SongId]) -> Result<Playlist> {
        Err(ProviderError::Unsupported("playlists"))
    }
    async fn add_to_playlist(&self, _id: &PlaylistId, _songs: &[SongId]) -> Result<()> {
        Err(ProviderError::Unsupported("playlists"))
    }
    /// Take out the songs at these positions (0-based, as in [`PlaylistDetail::songs`]).
    async fn remove_from_playlist(&self, _id: &PlaylistId, _positions: &[usize]) -> Result<()> {
        Err(ProviderError::Unsupported("playlists"))
    }
    /// Move the song at `from` so it ends up at `to` (both 0-based; `to` counts the list
    /// with the song taken out, so moving to the end is `len - 1`).
    async fn move_in_playlist(&self, _id: &PlaylistId, _from: usize, _to: usize) -> Result<()> {
        Err(ProviderError::Unsupported("reordering playlists"))
    }
    async fn rename_playlist(&self, _id: &PlaylistId, _name: &str) -> Result<()> {
        Err(ProviderError::Unsupported("playlists"))
    }
    async fn delete_playlist(&self, _id: &PlaylistId) -> Result<()> {
        Err(ProviderError::Unsupported("playlists"))
    }

    async fn starred(&self) -> Result<SearchResults> {
        Err(ProviderError::Unsupported("favorites"))
    }
    async fn set_starred(&self, _item: &LibraryItemId, _starred: bool) -> Result<()> {
        Err(ProviderError::Unsupported("favorites"))
    }
    /// `rating` is 0 (clear) to 5.
    async fn set_rating(&self, _item: &LibraryItemId, _rating: u8) -> Result<()> {
        Err(ProviderError::Unsupported("ratings"))
    }
    /// `submission == false` reports "now playing"; `true` records a play.
    async fn scrobble(&self, _song: &SongId, _submission: bool) -> Result<()> {
        Ok(())
    }
    async fn lyrics(&self, _song: &Song) -> Result<Option<Lyrics>> {
        Ok(None)
    }

    async fn save_play_queue(
        &self,
        _songs: &[SongId],
        _current: Option<&SongId>,
        _position: Duration,
    ) -> Result<()> {
        Err(ProviderError::Unsupported("play queue sync"))
    }
    async fn load_play_queue(&self) -> Result<Option<SavedQueue>> {
        Ok(None)
    }
    /// Ask the server to rescan its folders (e.g. after new music was imported).
    async fn start_rescan(&self) -> Result<()> {
        Err(ProviderError::Unsupported("rescan"))
    }
    /// Whether the server is scanning its folders right now.
    async fn scanning(&self) -> Result<bool> {
        Ok(false)
    }
}
