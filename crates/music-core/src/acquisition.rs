//! The acquisition slot: finding and requesting music you don't have yet.

use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::ids::Mbid;

/// What an acquisition provider can request and report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcquisitionCapabilities {
    pub request_artist: bool,
    pub request_album: bool,
    /// Single tracks. Lidarr can't; a track request becomes a request for its album.
    pub request_track: bool,
    /// The provider keeps "monitored" state (wanted albums it will grab when found).
    pub monitoring: bool,
    /// `activity()` reports download progress.
    pub progress: bool,
    /// Downloads can be removed or retried.
    pub manage_downloads: bool,
}

/// An artist as the acquisition provider knows it, tracked or not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteArtist {
    pub mbid: Mbid,
    pub name: String,
    pub disambiguation: Option<String>,
    pub overview: Option<String>,
    pub image_url: Option<String>,
    /// `Some` when the provider already tracks this artist.
    pub tracked: Option<TrackedArtist>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedArtist {
    /// The provider's own ID (e.g. the Lidarr artist ID).
    pub provider_id: String,
    pub monitored: bool,
    pub album_count: Option<u32>,
    pub track_file_count: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AlbumAcquisitionState {
    /// All tracks are on disk.
    Available,
    /// Some tracks are on disk.
    Partial {
        have: u32,
        total: u32,
    },
    /// Tracked but nothing on disk.
    Missing {
        monitored: bool,
    },
    Downloading {
        progress: f32,
    },
    /// The provider doesn't track this album (e.g. its artist isn't added).
    NotTracked,
}

/// An album (release group) from the acquisition provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteAlbum {
    /// The provider's own ID, when tracked.
    pub provider_id: Option<String>,
    /// Release-group MBID.
    pub mbid: Mbid,
    pub title: String,
    pub artist_name: String,
    pub artist_mbid: Option<Mbid>,
    pub year: Option<i32>,
    /// Primary type, lowercase: "album", "ep", "single", "broadcast", "other".
    pub release_type: String,
    /// Secondary types, lowercase: "compilation", "live", "soundtrack", ...
    pub secondary_types: Vec<String>,
    pub cover_url: Option<String>,
    pub track_count: Option<u32>,
    pub state: AlbumAcquisitionState,
    /// Whether the provider has looked for a download at least once. `false` also when it
    /// doesn't say.
    pub searched: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteTrack {
    pub title: String,
    /// Which disc, counted from 1.
    pub disc: Option<u32>,
    pub track_number: Option<String>,
    pub duration: Option<Duration>,
    pub has_file: bool,
}

/// What to request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestTarget {
    Artist {
        mbid: Mbid,
    },
    /// `artist_mbid` lets the provider add the artist first if needed.
    Album {
        mbid: Mbid,
        artist_mbid: Mbid,
    },
    /// A recording. Album-only providers resolve this to `album_mbid`.
    Track {
        recording_mbid: Mbid,
        album_mbid: Mbid,
        artist_mbid: Mbid,
    },
}

/// Which albums to want when adding an artist.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MonitorMode {
    /// Add the artist but want nothing (the safe default: never mass-downloads).
    #[default]
    None,
    All,
    Future,
    Missing,
    Existing,
    Latest,
    First,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestOptions {
    pub root_folder: Option<String>,
    pub quality_profile_id: Option<i64>,
    pub metadata_profile_id: Option<i64>,
    pub monitor: MonitorMode,
    /// Start searching for the wanted albums right away.
    pub search_now: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedOption {
    pub id: i64,
    pub name: String,
}

/// Choices for where and how new music is added.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcquisitionOptions {
    pub root_folders: Vec<RootFolder>,
    pub quality_profiles: Vec<NamedOption>,
    pub metadata_profiles: Vec<NamedOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootFolder {
    pub path: String,
    /// Profiles the provider uses for this folder unless told otherwise.
    pub default_quality_profile_id: Option<i64>,
    pub default_metadata_profile_id: Option<i64>,
}

/// The root folder and profiles a request will use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveOptions {
    pub root_folder: Option<String>,
    pub quality_profile_id: Option<i64>,
    pub metadata_profile_id: Option<i64>,
}

impl AcquisitionOptions {
    /// Resolve the user's choices: each one that still exists wins, else the root folder's
    /// defaults, else the first available.
    pub fn effective(
        &self,
        root_folder: Option<&str>,
        quality_profile_id: Option<i64>,
        metadata_profile_id: Option<i64>,
    ) -> EffectiveOptions {
        let root = root_folder
            .and_then(|path| self.root_folders.iter().find(|r| r.path == path))
            .or(self.root_folders.first());
        let pick = |chosen: Option<i64>, default: Option<i64>, all: &[NamedOption]| {
            let exists = |id: &i64| all.iter().any(|p| p.id == *id);
            chosen
                .filter(exists)
                .or(default.filter(exists))
                .or(all.first().map(|p| p.id))
        };
        EffectiveOptions {
            root_folder: root.map(|r| r.path.clone()),
            quality_profile_id: pick(
                quality_profile_id,
                root.and_then(|r| r.default_quality_profile_id),
                &self.quality_profiles,
            ),
            metadata_profile_id: pick(
                metadata_profile_id,
                root.and_then(|r| r.default_metadata_profile_id),
                &self.metadata_profiles,
            ),
        }
    }
}

/// Where a download is on its way into the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DownloadState {
    /// The download client hasn't started it yet.
    Queued,
    /// Held back on purpose, in case a better release turns up.
    Delayed,
    /// Waiting for a download client that can't be reached.
    ClientUnavailable,
    Paused,
    Downloading,
    /// The download client has trouble with it (no peers, say); it may recover by itself.
    Stalled,
    /// Downloaded, waiting to be imported.
    ImportPending,
    Importing,
    /// Downloaded, but the provider won't import it without help.
    ImportBlocked,
    Failed,
    /// Anything else, as the provider names it.
    Other(String),
}

/// An album a download holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadAlbum {
    pub title: String,
    pub mbid: Mbid,
}

/// One download in the queue. It may hold several albums (a discography, say).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadItem {
    /// Stays the same for as long as the download is in the queue.
    pub id: String,
    /// The release's name.
    pub title: String,
    pub artist_name: Option<String>,
    pub artist_mbid: Option<Mbid>,
    pub albums: Vec<DownloadAlbum>,
    /// 0.0 to 1.0.
    pub progress: f32,
    pub state: DownloadState,
    pub time_left: Option<Duration>,
    /// What the provider or its download client says about it; not always a problem.
    pub message: Option<String>,
    /// The provider flags a warning or an error.
    pub problem: bool,
}

impl DownloadItem {
    /// Whether it's stuck until someone steps in. Stalled downloads don't count: they come and
    /// go by themselves.
    pub fn needs_attention(&self) -> bool {
        match self.state {
            DownloadState::Failed | DownloadState::ImportBlocked => true,
            DownloadState::ImportPending | DownloadState::Importing => self.problem,
            _ => false,
        }
    }
}

/// Something finished importing into the music folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedItem {
    pub id: String,
    pub artist_name: Option<String>,
    pub artist_mbid: Option<Mbid>,
    pub album_title: Option<String>,
    pub album_mbid: Option<Mbid>,
    /// RFC 3339 timestamp from the provider.
    pub date: String,
}

/// An album whose download failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedItem {
    pub id: String,
    pub artist_name: Option<String>,
    pub artist_mbid: Option<Mbid>,
    pub album_title: Option<String>,
    pub album_mbid: Option<Mbid>,
    /// RFC 3339 timestamp from the provider.
    pub date: String,
    pub message: Option<String>,
    /// Someone marked it as failed (here or in the provider), rather than it failing by itself.
    pub by_user: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcquisitionStatus {
    pub name: String,
    pub version: Option<String>,
}

/// An acquisition backend (Lidarr, slskd, ...).
#[async_trait]
pub trait AcquisitionProvider: Send + Sync + 'static {
    fn name(&self) -> &str;
    fn capabilities(&self) -> AcquisitionCapabilities;

    async fn status(&self) -> Result<AcquisitionStatus>;
    async fn options(&self) -> Result<AcquisitionOptions>;

    async fn search_artists(&self, term: &str) -> Result<Vec<RemoteArtist>>;
    async fn search_albums(&self, term: &str) -> Result<Vec<RemoteAlbum>>;
    /// The artist, tracked or not. `None` if the provider can't find the MBID at all.
    async fn artist(&self, mbid: &Mbid) -> Result<Option<RemoteArtist>>;
    /// The artist's albums with their acquisition state. Empty if the artist isn't tracked.
    async fn discography(&self, artist_mbid: &Mbid) -> Result<Vec<RemoteAlbum>>;
    async fn album(&self, album_mbid: &Mbid) -> Result<Option<RemoteAlbum>>;
    /// The album's tracks in order. Empty while the provider doesn't know them, such as before
    /// the album is added and for a moment after.
    async fn album_tracks(&self, album_mbid: &Mbid) -> Result<Vec<RemoteTrack>>;

    async fn request(&self, target: &RequestTarget, options: &RequestOptions) -> Result<()>;
    async fn set_album_monitored(&self, album_mbid: &Mbid, monitored: bool) -> Result<()>;
    /// Search indexers for an album now.
    async fn search_album_now(&self, album_mbid: &Mbid) -> Result<()>;

    /// The download queue.
    async fn activity(&self) -> Result<Vec<DownloadItem>>;
    /// Ask for fresh progress now. Providers may only check their download clients now and then;
    /// what this turns up shows in `activity()` a moment later.
    async fn refresh_downloads(&self) -> Result<()>;
    /// Cancel a download and delete its files. Its albums stay wanted. `NotFound` if it has left
    /// the queue.
    async fn remove_download(&self, id: &str) -> Result<()>;
    /// Cancel a download, never pick that release again, and search for another one.
    async fn retry_download(&self, id: &str) -> Result<()>;
    /// Imports completed since `since` (RFC 3339), newest first.
    async fn recent_imports(&self, since: Option<&str>) -> Result<Vec<ImportedItem>>;
    /// Downloads that failed since `since` (RFC 3339), newest first. A failed download may leave
    /// the queue at once, so `activity()` can miss it.
    async fn recent_failures(&self, since: Option<&str>) -> Result<Vec<FailedItem>>;

    /// A link to open the artist in the provider's own web UI, if it has one.
    fn web_url_for_artist(&self, artist_mbid: &Mbid) -> Option<String>;
    /// A link to open a tracked album in the provider's own web UI, if it has one.
    fn web_url_for_album(&self, album_mbid: &Mbid) -> Option<String>;
    /// A link to open the download queue in the provider's own web UI, if it has one.
    fn web_url_for_downloads(&self) -> Option<String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(id: i64) -> NamedOption {
        NamedOption {
            id,
            name: format!("#{id}"),
        }
    }

    #[test]
    fn attention_is_for_downloads_that_wont_recover() {
        let item = |state, problem| DownloadItem {
            id: "1".into(),
            title: "Release".into(),
            artist_name: None,
            artist_mbid: None,
            albums: Vec::new(),
            progress: 0.0,
            state,
            time_left: None,
            message: None,
            problem,
        };
        assert!(item(DownloadState::ImportBlocked, false).needs_attention());
        assert!(item(DownloadState::Failed, false).needs_attention());
        assert!(item(DownloadState::ImportPending, true).needs_attention());
        assert!(!item(DownloadState::ImportPending, false).needs_attention());
        assert!(!item(DownloadState::Stalled, true).needs_attention());
        assert!(!item(DownloadState::Downloading, true).needs_attention());
    }

    #[test]
    fn effective_options_fall_back_to_folder_defaults() {
        let options = AcquisitionOptions {
            root_folders: vec![
                RootFolder {
                    path: "/a".into(),
                    default_quality_profile_id: Some(2),
                    default_metadata_profile_id: None,
                },
                RootFolder {
                    path: "/b".into(),
                    default_quality_profile_id: Some(9),
                    default_metadata_profile_id: Some(5),
                },
            ],
            quality_profiles: vec![named(1), named(2), named(5)],
            metadata_profiles: vec![named(4), named(5)],
        };
        // Nothing chosen: first folder, its quality default, first metadata profile.
        let none = options.effective(None, None, None);
        assert_eq!(none.root_folder.as_deref(), Some("/a"));
        assert_eq!(none.quality_profile_id, Some(2));
        assert_eq!(none.metadata_profile_id, Some(4));
        // A folder whose default quality profile no longer exists: first profile instead.
        let b = options.effective(Some("/b"), None, None);
        assert_eq!(
            (b.quality_profile_id, b.metadata_profile_id),
            (Some(1), Some(5))
        );
        // Explicit choices win; vanished ones don't.
        let chosen = options.effective(Some("/gone"), Some(5), Some(99));
        assert_eq!(chosen.root_folder.as_deref(), Some("/a"));
        assert_eq!(
            (chosen.quality_profile_id, chosen.metadata_profile_id),
            (Some(5), Some(4))
        );
        assert_eq!(
            AcquisitionOptions::default()
                .effective(None, None, None)
                .root_folder,
            None
        );
    }
}
