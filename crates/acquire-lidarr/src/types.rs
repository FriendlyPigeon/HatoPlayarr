//! Lidarr API v1 wire types. Lenient: every field defaults, so new or missing fields across
//! Lidarr versions don't break decoding.

use std::collections::HashMap;

use music_core::Mbid;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SystemStatus {
    pub app_name: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Image {
    pub cover_type: String,
    pub url: Option<String>,
    pub remote_url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ArtistStatistics {
    pub album_count: Option<u32>,
    pub track_file_count: Option<u32>,
    pub track_count: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Artist {
    /// Lidarr's ID; 0 or absent for lookup results that aren't added.
    pub id: Option<i64>,
    pub artist_name: String,
    pub foreign_artist_id: String,
    pub disambiguation: Option<String>,
    pub overview: Option<String>,
    pub monitored: bool,
    /// "all", "new" or "none"; absent before Lidarr had it.
    pub monitor_new_items: Option<String>,
    pub quality_profile_id: Option<i64>,
    pub metadata_profile_id: Option<i64>,
    pub images: Vec<Image>,
    pub statistics: Option<ArtistStatistics>,
}

impl Artist {
    pub fn mbid(&self) -> Option<Mbid> {
        (!self.foreign_artist_id.is_empty()).then(|| Mbid::new(self.foreign_artist_id.clone()))
    }

    pub fn tracked_id(&self) -> Option<i64> {
        self.id.filter(|id| *id > 0)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AlbumStatistics {
    pub track_file_count: u32,
    /// Tracks in the selected release.
    pub track_count: u32,
    pub total_track_count: u32,
}

/// Secondary types are plain strings in current Lidarr, objects in some older builds.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum SecondaryType {
    Name(String),
    Object { name: String },
}

impl SecondaryType {
    pub fn name(&self) -> &str {
        match self {
            SecondaryType::Name(name) | SecondaryType::Object { name } => name,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Album {
    pub id: Option<i64>,
    pub title: String,
    pub foreign_album_id: String,
    pub artist_id: Option<i64>,
    pub monitored: bool,
    pub album_type: Option<String>,
    pub secondary_types: Vec<SecondaryType>,
    pub release_date: Option<String>,
    /// When Lidarr last searched for it; absent if it never did.
    pub last_search_time: Option<String>,
    pub images: Vec<Image>,
    pub statistics: Option<AlbumStatistics>,
    pub artist: Option<Artist>,
}

impl Album {
    pub fn tracked_id(&self) -> Option<i64> {
        self.id.filter(|id| *id > 0)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AlbumPage {
    pub total_records: Option<u32>,
    pub records: Vec<Album>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Track {
    pub title: String,
    pub track_number: Option<String>,
    /// Which disc.
    pub medium_number: u32,
    pub absolute_track_number: u32,
    /// Milliseconds.
    pub duration: Option<u64>,
    pub has_file: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RootFolder {
    pub path: String,
    pub default_quality_profile_id: Option<i64>,
    pub default_metadata_profile_id: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QueuePage {
    pub records: Vec<QueueItem>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StatusMessage {
    pub title: Option<String>,
    pub messages: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct QueueItem {
    pub id: i64,
    pub title: Option<String>,
    /// The download client's ID, shared by the records of a release holding several albums.
    pub download_id: Option<String>,
    pub album_id: Option<i64>,
    pub album: Option<Album>,
    pub artist: Option<Artist>,
    pub size: Option<f64>,
    pub sizeleft: Option<f64>,
    /// "hh:mm:ss" or "d.hh:mm:ss".
    pub timeleft: Option<String>,
    pub status: Option<String>,
    pub tracked_download_state: Option<String>,
    pub tracked_download_status: Option<String>,
    pub error_message: Option<String>,
    pub status_messages: Vec<StatusMessage>,
}

/// `quality.quality.name`, next to a revision.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct QualityModel {
    pub quality: Quality,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Quality {
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Release {
    pub guid: String,
    pub indexer_id: i64,
    pub indexer: Option<String>,
    pub title: String,
    pub quality: Option<QualityModel>,
    pub quality_weight: Option<i32>,
    pub custom_format_score: Option<i32>,
    pub size: Option<u64>,
    /// Days.
    pub age: Option<i64>,
    pub age_minutes: Option<f64>,
    /// "TorrentDownloadProtocol" or "UsenetDownloadProtocol"; "torrent" or "usenet" before.
    pub protocol: Option<String>,
    pub seeders: Option<i64>,
    /// Worked out from other numbers, so it can be negative.
    pub leechers: Option<i64>,
    pub rejections: Vec<String>,
    /// `false` when Lidarr can't tell from the name which album it is.
    pub download_allowed: Option<bool>,
}

/// `POST /release`: which of the releases found last to download, and for which album if Lidarr
/// can't tell.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrabRelease {
    pub guid: String,
    pub indexer_id: i64,
    pub album_id: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HistoryPage {
    pub records: Vec<HistoryItem>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HistoryItem {
    pub id: i64,
    pub date: String,
    pub event_type: Option<String>,
    pub source_title: Option<String>,
    pub album: Option<Album>,
    pub artist: Option<Artist>,
    /// Details by event type, such as a failure's `message`.
    pub data: Option<HashMap<String, Option<String>>>,
}

/// One validation failure, as Lidarr reports a 400.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ValidationError {
    pub property_name: Option<String>,
    pub error_message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorAlbums {
    pub album_ids: Vec<i64>,
    pub monitored: bool,
}

/// `PUT /artist/editor`: what to change, leaving out the rest.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistEditor {
    pub artist_ids: Vec<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitored: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor_new_items: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality_profile_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata_profile_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    pub name: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_ids: Option<Vec<i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist_id: Option<i64>,
}
