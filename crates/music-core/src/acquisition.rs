//! The acquisition slot: finding and requesting music you don't have yet.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::ids::Mbid;
use crate::model::Page;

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
    /// Whether the provider gets this artist's wanted albums by itself.
    pub monitored: bool,
    pub new_albums: NewAlbums,
    pub quality_profile_id: Option<i64>,
    pub metadata_profile_id: Option<i64>,
    pub album_count: Option<u32>,
    pub track_file_count: Option<u32>,
}

impl TrackedArtist {
    /// The artist once these changes are made.
    pub fn apply(&mut self, changes: &ArtistChanges) {
        self.monitored = changes.monitored.unwrap_or(self.monitored);
        self.new_albums = changes.new_albums.unwrap_or(self.new_albums);
        self.quality_profile_id = changes.quality_profile_id.or(self.quality_profile_id);
        self.metadata_profile_id = changes.metadata_profile_id.or(self.metadata_profile_id);
    }
}

/// Which albums to want of those that turn up after the artist was added.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NewAlbums {
    /// Any the provider's list gains, old releases too.
    All,
    /// Only those released after the latest one it lists.
    New,
    #[default]
    None,
}

/// Changes to a tracked artist's settings; `None` leaves one as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistChanges {
    pub monitored: Option<bool>,
    pub new_albums: Option<NewAlbums>,
    pub quality_profile_id: Option<i64>,
    pub metadata_profile_id: Option<i64>,
}

impl ArtistChanges {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Add later changes, which win over these.
    pub fn merge(&mut self, later: ArtistChanges) {
        self.monitored = later.monitored.or(self.monitored);
        self.new_albums = later.new_albums.or(self.new_albums);
        self.quality_profile_id = later.quality_profile_id.or(self.quality_profile_id);
        self.metadata_profile_id = later.metadata_profile_id.or(self.metadata_profile_id);
    }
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
    /// `YYYY-MM-DD`, when the provider knows the day.
    pub release_date: Option<String>,
    /// Primary type, lowercase: "album", "ep", "single", "broadcast", "other".
    pub release_type: String,
    /// Secondary types, lowercase: "compilation", "live", "soundtrack", ...
    pub secondary_types: Vec<String>,
    pub cover_url: Option<String>,
    pub track_count: Option<u32>,
    pub state: AlbumAcquisitionState,
    /// The provider gets the album when it finds it, or a better copy of it.
    pub monitored: bool,
    /// When the provider last looked for a download, as an RFC 3339 timestamp. `None` when it
    /// never did, or doesn't say.
    pub last_search: Option<String>,
}

impl RemoteAlbum {
    /// Out by `today` (`YYYY-MM-DD`). Albums without a date don't count as out.
    pub fn is_released(&self, today: &str) -> bool {
        self.release_date
            .as_deref()
            .is_some_and(|date| date <= today)
    }

    /// Whether any of its songs are on disk.
    pub fn has_files(&self) -> bool {
        matches!(
            self.state,
            AlbumAcquisitionState::Available | AlbumAcquisitionState::Partial { .. }
        )
    }

    /// Wanted and incomplete, with nothing on its way.
    pub fn is_wanted(&self) -> bool {
        self.monitored
            && matches!(
                self.state,
                AlbumAcquisitionState::Missing { .. } | AlbumAcquisitionState::Partial { .. }
            )
    }

    /// Wanted, incomplete and already out, so it's worth searching for.
    pub fn is_findable(&self, today: &str) -> bool {
        self.is_wanted() && self.is_released(today)
    }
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

/// Which of the albums the provider lists to want: when adding an artist, or as a one-time
/// change.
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

impl MonitorMode {
    /// Which of an artist's albums are monitored after switching to this mode, in the albums'
    /// order. Follows Lidarr's rules.
    pub fn monitors(self, albums: &[RemoteAlbum], today: &str) -> Vec<bool> {
        let only = |chosen: Option<usize>| (0..albums.len()).map(|i| Some(i) == chosen).collect();
        let dates = || {
            let dates = albums.iter().map(|album| album.release_date.as_deref());
            dates.enumerate()
        };
        match self {
            MonitorMode::None => only(None),
            MonitorMode::All => vec![true; albums.len()],
            // Of several with the same date, the first.
            MonitorMode::Latest => only(dates().rev().max_by_key(|(_, date)| *date).map(|a| a.0)),
            MonitorMode::First => only(dates().min_by_key(|(_, date)| *date).map(|a| a.0)),
            MonitorMode::Future | MonitorMode::Missing | MonitorMode::Existing => albums
                .iter()
                .map(|album| {
                    if album.has_files() {
                        self == MonitorMode::Existing
                    } else if album.is_released(today) {
                        self == MonitorMode::Missing
                    } else {
                        // These leave albums that aren't out yet as they are.
                        album.monitored
                    }
                })
                .collect(),
        }
    }
}

/// Today's date as `YYYY-MM-DD` (UTC), which is how release dates are compared.
pub fn today() -> String {
    days_from_today(0)
}

/// The date this many days from today, as [`today`] gives it.
pub fn days_from_today(days: u64) -> String {
    let today = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() / 86_400);
    date_after_epoch(today + days)
}

/// The date this many days after 1970-01-01. Years are counted from March, so that leap days
/// come last, in eras of 400 years.
fn date_after_epoch(days: u64) -> String {
    let days = days + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestOptions {
    pub root_folder: Option<String>,
    pub quality_profile_id: Option<i64>,
    pub metadata_profile_id: Option<i64>,
    /// Whether the provider gets a new artist's wanted albums by itself, now or later.
    pub monitored: bool,
    /// Which of a new artist's albums to want.
    pub monitor: MonitorMode,
    /// Which albums to want of those that turn up later.
    pub new_albums: NewAlbums,
    /// Start searching for the wanted albums right away.
    pub search_now: bool,
}

impl Default for RequestOptions {
    /// Wants nothing by itself, but keeps looking for what's requested later.
    fn default() -> Self {
        Self {
            root_folder: None,
            quality_profile_id: None,
            metadata_profile_id: None,
            monitored: true,
            monitor: MonitorMode::None,
            new_albums: NewAlbums::None,
            search_now: false,
        }
    }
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

/// How a release is downloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleaseSource {
    Torrent,
    Usenet,
}

/// One download that the indexers offer for an album.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// The provider's name for it, only good for a while after the search that found it.
    pub id: String,
    /// The release's name.
    pub title: String,
    pub indexer: Option<String>,
    pub source: Option<ReleaseSource>,
    /// Such as "FLAC" or "MP3-320".
    pub quality: Option<String>,
    /// Higher is better. Only for comparing releases of one search.
    pub quality_rank: Option<i32>,
    /// Points from the provider's own rules for what to prefer; 0 without any.
    pub score: i32,
    /// In bytes.
    pub size: Option<u64>,
    /// How long ago it was published.
    pub age: Option<Duration>,
    /// How many share it, for torrents.
    pub seeders: Option<u32>,
    /// How many are still downloading it, for torrents.
    pub leechers: Option<u32>,
    /// Why the provider wouldn't pick it by itself. Empty when it would.
    pub rejections: Vec<String>,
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

    /// Ask the indexers what they have for a tracked album, the provider's favorite first. Can
    /// take minutes.
    async fn releases(&self, album_mbid: &Mbid) -> Result<Vec<Release>>;
    /// Download one of the releases that [`AcquisitionProvider::releases`] found for the album,
    /// even if the provider wouldn't. `NotFound` when that search was too long ago.
    async fn download_release(&self, album_mbid: &Mbid, release: &str) -> Result<()>;

    /// Change a tracked artist's settings. `NotFound` if the artist isn't tracked.
    async fn change_artist(&self, artist_mbid: &Mbid, changes: &ArtistChanges) -> Result<()>;
    /// Set which of a tracked artist's listed albums are wanted, once. `None` may also stop
    /// monitoring the artist.
    async fn monitor_albums(&self, artist_mbid: &Mbid, mode: MonitorMode) -> Result<()>;
    /// Albums of all artists that the provider is looking for: wanted, incomplete and out
    /// already, the latest release first. Leaves out artists that aren't monitored. `offset` has
    /// to be a multiple of `limit`.
    async fn wanted(&self, offset: u32, limit: u32) -> Result<Page<RemoteAlbum>>;
    /// Wanted albums that come out within a year, the next one first.
    async fn upcoming(&self) -> Result<Vec<RemoteAlbum>>;
    /// Search indexers for everything that [`AcquisitionProvider::wanted`] lists.
    async fn search_wanted_now(&self) -> Result<()>;
    /// Search indexers for all the artist's albums that are [`RemoteAlbum::is_findable`].
    /// Returns how many that is.
    async fn search_artist_now(&self, artist_mbid: &Mbid) -> Result<usize>;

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
    /// A link to open the list of wanted albums in the provider's own web UI, if it has one.
    fn web_url_for_wanted(&self) -> Option<String>;
    /// A link to open the download queue in the provider's own web UI, if it has one.
    fn web_url_for_downloads(&self) -> Option<String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: &str = "2026-12-26";

    fn album(state: AlbumAcquisitionState, date: Option<&str>, monitored: bool) -> RemoteAlbum {
        RemoteAlbum {
            provider_id: Some("1".into()),
            mbid: Mbid::new("rg"),
            title: "Album".into(),
            artist_name: "Band".into(),
            artist_mbid: None,
            year: None,
            release_date: date.map(str::to_owned),
            release_type: "album".into(),
            secondary_types: Vec::new(),
            cover_url: None,
            track_count: None,
            state,
            monitored,
            last_search: None,
        }
    }

    #[test]
    fn monitoring_modes_follow_lidarr() {
        let missing = AlbumAcquisitionState::Missing { monitored: false };
        let albums = [
            album(AlbumAcquisitionState::Available, Some("2001-05-01"), false),
            album(missing.clone(), Some("2010-01-01"), true),
            album(
                AlbumAcquisitionState::Partial { have: 1, total: 9 },
                Some("2026-12-26"),
                true,
            ),
            album(missing.clone(), Some("2027-03-01"), true),
            album(missing, None, false),
        ];
        let monitors = |mode: MonitorMode| {
            let marks = mode.monitors(&albums, TODAY);
            let marks = marks.into_iter().map(|on| if on { 'x' } else { '.' });
            marks.collect::<String>()
        };
        assert_eq!(monitors(MonitorMode::None), ".....");
        assert_eq!(monitors(MonitorMode::All), "xxxxx");
        // Albums that aren't out yet, or have no date, stay as they are.
        assert_eq!(monitors(MonitorMode::Future), "...x.");
        assert_eq!(monitors(MonitorMode::Missing), ".x.x.");
        assert_eq!(monitors(MonitorMode::Existing), "x.xx.");
        assert_eq!(monitors(MonitorMode::Latest), "...x.");
        // As in Lidarr, no date sorts before any date.
        assert_eq!(monitors(MonitorMode::First), "....x");

        assert!(MonitorMode::First.monitors(&[], TODAY).is_empty());
    }

    #[test]
    fn searches_are_for_wanted_albums_that_are_out() {
        let missing = AlbumAcquisitionState::Missing { monitored: true };
        assert!(album(missing.clone(), Some(TODAY), true).is_findable(TODAY));
        assert!(!album(missing.clone(), Some("2026-12-27"), true).is_findable(TODAY));
        assert!(!album(missing.clone(), None, true).is_findable(TODAY));
        assert!(!album(missing, Some(TODAY), false).is_findable(TODAY));
        let partial = AlbumAcquisitionState::Partial { have: 3, total: 9 };
        assert!(album(partial, Some(TODAY), true).is_findable(TODAY));
        assert!(!album(AlbumAcquisitionState::Available, Some(TODAY), true).is_findable(TODAY));
        let downloading = AlbumAcquisitionState::Downloading { progress: 0.5 };
        assert!(!album(downloading, Some(TODAY), true).is_findable(TODAY));
    }

    #[test]
    fn later_changes_win() {
        let mut changes = ArtistChanges::default();
        assert!(changes.is_empty());
        changes.merge(ArtistChanges {
            monitored: Some(true),
            quality_profile_id: Some(1),
            ..ArtistChanges::default()
        });
        changes.merge(ArtistChanges {
            quality_profile_id: Some(2),
            new_albums: Some(NewAlbums::New),
            ..ArtistChanges::default()
        });
        assert!(!changes.is_empty());

        let mut artist = TrackedArtist {
            provider_id: "7".into(),
            monitored: false,
            new_albums: NewAlbums::None,
            quality_profile_id: Some(1),
            metadata_profile_id: Some(3),
            album_count: None,
            track_file_count: None,
        };
        artist.apply(&changes);
        assert!(artist.monitored);
        assert_eq!(artist.new_albums, NewAlbums::New);
        assert_eq!(artist.quality_profile_id, Some(2));
        assert_eq!(artist.metadata_profile_id, Some(3), "left alone");
    }

    #[test]
    fn dates_count_from_the_epoch() {
        assert_eq!(date_after_epoch(0), "1970-01-01");
        assert_eq!(date_after_epoch(59), "1970-03-01");
        assert_eq!(date_after_epoch(11_016), "2000-02-29");
        assert_eq!(date_after_epoch(20_813), "2026-12-26");
        assert_eq!(date_after_epoch(20_818), "2026-12-31");
        assert_eq!(date_after_epoch(20_819), "2027-01-01");
    }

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
