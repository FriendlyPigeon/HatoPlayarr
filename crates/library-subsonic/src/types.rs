//! Wire types for the OpenSubsonic API (JSON). Lenient: every field is optional or defaulted,
//! because servers differ in what they include.

use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IdName {
    pub id: Option<String>,
    pub name: String,
    pub music_brainz_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ItemGenre {
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ArtistId3 {
    pub id: String,
    pub name: String,
    pub cover_art: Option<String>,
    pub artist_image_url: Option<String>,
    pub album_count: Option<u32>,
    pub starred: Option<String>,
    pub music_brainz_id: Option<String>,
    /// Only present on `getArtist`.
    pub album: Vec<AlbumId3>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ArtistIndex {
    pub name: String,
    pub artist: Vec<ArtistId3>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ArtistsId3 {
    pub index: Vec<ArtistIndex>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlbumId3 {
    pub id: String,
    pub name: String,
    pub artist: Option<String>,
    pub artist_id: Option<String>,
    pub cover_art: Option<String>,
    pub song_count: Option<u32>,
    /// Seconds.
    pub duration: Option<u64>,
    pub play_count: Option<u64>,
    pub starred: Option<String>,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub user_rating: Option<u8>,
    /// Release MBID (not release group).
    pub music_brainz_id: Option<String>,
    pub genres: Vec<ItemGenre>,
    pub artists: Vec<IdName>,
    pub release_types: Vec<String>,
    pub is_compilation: Option<bool>,
    /// Only present on `getAlbum`.
    pub song: Vec<Child>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WireReplayGain {
    pub track_gain: Option<f32>,
    pub album_gain: Option<f32>,
    pub track_peak: Option<f32>,
    pub album_peak: Option<f32>,
}

/// A song (`Child` in the spec).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Child {
    pub id: String,
    pub title: String,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub artist: Option<String>,
    pub artist_id: Option<String>,
    pub track: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub cover_art: Option<String>,
    /// Seconds.
    pub duration: Option<u64>,
    pub bit_rate: Option<u32>,
    pub suffix: Option<String>,
    pub play_count: Option<u64>,
    pub starred: Option<String>,
    pub user_rating: Option<u8>,
    /// Recording MBID.
    pub music_brainz_id: Option<String>,
    pub genres: Vec<ItemGenre>,
    pub replay_gain: Option<WireReplayGain>,
    pub artists: Vec<IdName>,
    pub album_artists: Vec<IdName>,
    pub display_album_artist: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AlbumList2 {
    pub album: Vec<AlbumId3>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SongList {
    pub song: Vec<Child>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ArtistInfo2 {
    pub biography: Option<String>,
    pub music_brainz_id: Option<String>,
    pub last_fm_url: Option<String>,
    pub small_image_url: Option<String>,
    pub medium_image_url: Option<String>,
    pub large_image_url: Option<String>,
    pub similar_artist: Vec<ArtistId3>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SearchResult3 {
    pub artist: Vec<ArtistId3>,
    pub album: Vec<AlbumId3>,
    pub song: Vec<Child>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WireGenre {
    pub value: String,
    pub song_count: Option<u32>,
    pub album_count: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Genres {
    pub genre: Vec<WireGenre>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WirePlaylist {
    pub id: String,
    pub name: String,
    pub comment: Option<String>,
    pub owner: Option<String>,
    pub public: Option<bool>,
    pub song_count: Option<u32>,
    /// Seconds.
    pub duration: Option<u64>,
    pub cover_art: Option<String>,
    /// Set on playlists the server generates (Navidrome smart playlists).
    pub readonly: Option<bool>,
    /// Only present on `getPlaylist`.
    pub entry: Vec<Child>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Playlists {
    pub playlist: Vec<WirePlaylist>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ScanStatus {
    pub scanning: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Starred2 {
    pub artist: Vec<ArtistId3>,
    pub album: Vec<AlbumId3>,
    pub song: Vec<Child>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct LyricLineWire {
    /// Milliseconds, only for synced lyrics.
    pub start: Option<u64>,
    pub value: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct StructuredLyrics {
    pub synced: bool,
    /// Milliseconds to add to every line.
    pub offset: Option<i64>,
    pub line: Vec<LyricLineWire>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LyricsList {
    pub structured_lyrics: Vec<StructuredLyrics>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PlayQueue {
    pub entry: Vec<Child>,
    pub current: Option<String>,
    /// Milliseconds.
    pub position: Option<u64>,
}
