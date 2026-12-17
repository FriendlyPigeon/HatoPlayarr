//! Library entities: what the [`LibraryProvider`](crate::LibraryProvider) returns.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::ids::{AlbumId, ArtistId, CoverArtId, Mbid, PlaylistId, SongId};

/// A reference to an artist as credited on a song or album.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArtistRef {
    /// `None` when the artist is credited but not browsable in the library.
    pub id: Option<ArtistId>,
    pub name: String,
    pub mbid: Option<Mbid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ReplayGain {
    pub track_gain_db: Option<f32>,
    pub album_gain_db: Option<f32>,
    pub track_peak: Option<f32>,
    pub album_peak: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Song {
    pub id: SongId,
    pub title: String,
    pub album: Option<String>,
    pub album_id: Option<AlbumId>,
    pub artists: Vec<ArtistRef>,
    pub album_artists: Vec<ArtistRef>,
    pub duration: Option<Duration>,
    pub track: Option<u32>,
    pub disc: Option<u32>,
    pub year: Option<i32>,
    pub genres: Vec<String>,
    pub cover_art: Option<CoverArtId>,
    pub replay_gain: Option<ReplayGain>,
    pub bitrate_kbps: Option<u32>,
    pub suffix: Option<String>,
    pub starred: bool,
    pub rating: Option<u8>,
    pub play_count: Option<u64>,
    /// Recording MBID.
    pub mbid: Option<Mbid>,
}

impl Song {
    /// Display string for the song's artists, e.g. "Artist A, Artist B".
    pub fn artist_line(&self) -> String {
        join_names(&self.artists)
    }

    /// The first album artist, falling back to the first track artist.
    pub fn primary_album_artist(&self) -> Option<&ArtistRef> {
        self.album_artists.first().or_else(|| self.artists.first())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Album {
    pub id: AlbumId,
    pub name: String,
    pub artists: Vec<ArtistRef>,
    pub year: Option<i32>,
    pub genres: Vec<String>,
    pub song_count: Option<u32>,
    pub duration: Option<Duration>,
    pub cover_art: Option<CoverArtId>,
    pub starred: bool,
    pub rating: Option<u8>,
    pub play_count: Option<u64>,
    /// Release types such as "album", "ep", "single", "compilation", lowercase.
    pub release_types: Vec<String>,
    /// Release-group MBID: the key used to match against acquisition providers.
    pub mbid: Option<Mbid>,
    /// Release (specific edition) MBID, when known.
    pub release_mbid: Option<Mbid>,
}

impl Album {
    pub fn artist_line(&self) -> String {
        join_names(&self.artists)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlbumDetail {
    pub album: Album,
    pub songs: Vec<Song>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Artist {
    pub id: ArtistId,
    pub name: String,
    pub album_count: Option<u32>,
    pub cover_art: Option<CoverArtId>,
    /// External image URL (e.g. from Last.fm/Spotify via the server), if any.
    pub image_url: Option<String>,
    pub starred: bool,
    pub mbid: Option<Mbid>,
}

/// Extra artist metadata, usually fetched from external agents by the server.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ArtistInfo {
    pub biography: Option<String>,
    pub image_url: Option<String>,
    pub mbid: Option<Mbid>,
    /// Similar artists that are in the library.
    pub similar: Vec<Artist>,
    pub external_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Genre {
    pub name: String,
    pub song_count: Option<u32>,
    pub album_count: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: PlaylistId,
    pub name: String,
    pub comment: Option<String>,
    pub owner: Option<String>,
    pub public: bool,
    pub song_count: u32,
    pub duration: Option<Duration>,
    pub cover_art: Option<CoverArtId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaylistDetail {
    pub playlist: Playlist,
    pub songs: Vec<Song>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricLine {
    /// Start time for synced lyrics; `None` for plain lyrics.
    pub start: Option<Duration>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lyrics {
    pub synced: bool,
    pub lines: Vec<LyricLine>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchResults {
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub songs: Vec<Song>,
}

/// One page of a list. `total` is `None` when the provider can't count.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: Option<u32>,
}

impl<T> Page<T> {
    pub fn new(items: Vec<T>, total: Option<u32>) -> Self {
        Self { items, total }
    }
}

/// A saved play queue (for resuming on another device or after restart).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedQueue {
    pub songs: Vec<Song>,
    pub current: Option<SongId>,
    pub position: Duration,
}

fn join_names(artists: &[ArtistRef]) -> String {
    artists
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
