//! Albums queued before they're in the library: the greyed-out rows in the queue.
//!
//! The queue knows which albums it waits for and where they go ([`player::Queue`]). This follows
//! each one from the request until its songs are in the library: is Lidarr searching, is it
//! downloading, was it imported, and has the library picked it up? Checked regularly while
//! anything is waiting, so albums that arrived while the app was closed are found too.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use discovery::Wanted;
use iced::Color;
use music_core::{
    AcquisitionProvider, AlbumAcquisitionState, AlbumDetail, DownloadState, LibraryProvider, Mbid,
    RemoteAlbum, RemoteTrack,
};
use player::{Queue, WaitingAlbum, WaitingTrack, When};

use crate::downloads::{self, Downloads};
use crate::theme;

/// How often to check on waiting albums.
pub const CHECK: Duration = Duration::from_secs(10);
/// How often once one is imported and only the library has to pick it up.
pub const CHECK_SOON: Duration = Duration::from_secs(3);
/// How long an album stays allowed to interrupt what's playing, in seconds.
const PATIENCE: u64 = 60 * 60;
/// How long to wait for the rest of an album that's only partly in the library, and before
/// asking for another scan.
const LINGER: Duration = Duration::from_secs(2 * 60);
/// How long after a search to say that nothing was found: a download may take a moment to show.
const SEARCH_GRACE: Duration = Duration::from_secs(60);
/// How long Lidarr may know an album's tracks without searching for it.
const SEARCH_DUE: Duration = Duration::from_secs(30);
/// How long after an import to say that the library isn't picking it up.
const LIBRARY_DUE: Duration = Duration::from_secs(10 * 60);
/// How often to start a library scan for one album: after that, more of them won't help.
const MAX_SCANS: u8 = 3;
/// How long to leave an album alone that Lidarr no longer has; asking goes to the internet.
const UNTRACKED_PAUSE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub enum Event {
    /// Queue an album that isn't in the library, requesting it if needed.
    Queue {
        album: Arc<RemoteAlbum>,
        when: When,
    },
    /// The request for a queued album went through, or didn't.
    Requested {
        album: Mbid,
        title: String,
        result: Result<(), String>,
    },
    /// Lidarr was asked once more for an album it wasn't searching for.
    AskedAgain(Result<(), String>),
    /// Change when a waiting album plays.
    Change(Mbid, When),
    /// Don't queue it after all.
    Remove(Mbid),
    Tick,
    /// A numbered check finished.
    Checked(u64, Vec<Report>),
}

#[derive(Debug, Default)]
pub struct Waiting {
    albums: HashMap<Mbid, Progress>,
    /// Albums that are in the queue by now, whose import Lidarr's history hasn't reported yet.
    arrived: HashSet<Mbid>,
    checking: bool,
    /// Number of the newest check; answers to older ones are dropped.
    latest: u64,
}

/// What's known about one album.
#[derive(Debug, Default)]
struct Progress {
    cover_url: Option<String>,
    /// The request is on its way; there's nothing to check before it's answered.
    requesting: bool,
    state: Option<AlbumAcquisitionState>,
    /// Since when Lidarr has known the tracks.
    listed: Option<Instant>,
    /// Since when it's known to have searched.
    searched: Option<Instant>,
    asked_again: bool,
    failed: bool,
    /// Since when the files have been in the music folder.
    imported: Option<Instant>,
    /// Lidarr's history reported the import.
    reported: bool,
    /// When the library was last told to scan for it, and how often it was.
    scanned: Option<Instant>,
    scans: u8,
    checked: Option<Instant>,
}

/// One album to check on.
#[derive(Debug, Clone)]
pub struct Job {
    wanted: Wanted,
    /// The queue doesn't show its tracks yet.
    list_tracks: bool,
    imported: bool,
    /// The library may be told to scan if it doesn't have the album.
    rescan: bool,
}

/// What a check found out about one album.
#[derive(Debug, Clone)]
pub struct Report {
    pub mbid: Mbid,
    /// `None` when the provider couldn't be asked.
    state: Option<AlbumAcquisitionState>,
    searched: bool,
    cover_url: Option<String>,
    tracks: Vec<RemoteTrack>,
    /// The tracks are known, now or from before.
    listed: bool,
    found: Option<AlbumDetail>,
    /// The library has as many songs as the provider has files.
    complete: bool,
    rescanned: bool,
}

/// What to do about a report.
#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    /// Tracks to show in the queue.
    pub tracks: Vec<WaitingTrack>,
    /// It's in the library: queue its songs.
    pub arrived: Option<AlbumDetail>,
    /// Lidarr isn't looking for it: request it again.
    pub ask_again: bool,
}

/// How to show a status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Quiet,
    Active,
    Attention,
}

impl Tone {
    pub fn color(self) -> Color {
        match self {
            Tone::Quiet => theme::MUTED,
            Tone::Active => theme::ACCENT,
            Tone::Attention => theme::WARNING,
        }
    }
}

impl Progress {
    fn count_scan(&mut self, now: Instant) {
        self.scanned = Some(now);
        self.scans = self.scans.saturating_add(1);
    }
}

impl Waiting {
    /// Forget everything but which check is the newest (another server, or none).
    pub fn reset(&mut self) {
        *self = Self {
            latest: self.latest + 1,
            ..Self::default()
        };
    }

    /// An album was just queued. `requesting` if it's being requested as well.
    pub fn add(&mut self, album: &RemoteAlbum, requesting: bool) {
        // Nothing left to wait for but the library, if that.
        let imported = album.state == AlbumAcquisitionState::Available;
        self.albums.insert(
            album.mbid.clone(),
            Progress {
                cover_url: album.cover_url.clone(),
                requesting,
                state: Some(album.state.clone()),
                imported: imported.then(Instant::now),
                reported: imported,
                ..Progress::default()
            },
        );
    }

    pub fn requested(&mut self, album: &Mbid) {
        if let Some(progress) = self.albums.get_mut(album) {
            progress.requesting = false;
            progress.state = None;
        }
    }

    pub fn remove(&mut self, album: &Mbid) {
        self.albums.remove(album);
    }

    /// An album's songs are in the queue.
    pub fn arrived(&mut self, album: &Mbid) {
        let progress = self.albums.remove(album);
        if !progress.is_some_and(|album| album.reported) {
            self.arrived.insert(album.clone());
        }
    }

    /// Whether an import that was just reported is of an album that's in the queue already, so
    /// there's nothing left to do about it.
    pub fn already_arrived(&mut self, album: &Mbid) -> bool {
        self.arrived.remove(album)
    }

    /// What a queued album looks like to its own page, which asks for the rest.
    pub fn describe(&self, album: &WaitingAlbum) -> RemoteAlbum {
        let progress = self.albums.get(&album.mbid);
        RemoteAlbum {
            provider_id: None,
            mbid: album.mbid.clone(),
            title: album.title.clone(),
            artist_name: album.artist.clone(),
            artist_mbid: album.artist_mbid.clone(),
            year: album.year,
            release_date: None,
            release_type: String::new(),
            secondary_types: Vec::new(),
            cover_url: progress.and_then(|progress| progress.cover_url.clone()),
            track_count: None,
            state: progress
                .and_then(|progress| progress.state.clone())
                .unwrap_or(AlbumAcquisitionState::Missing { monitored: true }),
            monitored: true,
            last_search: None,
        }
    }

    pub fn cover_url(&self, album: &Mbid) -> Option<&str> {
        self.albums.get(album)?.cover_url.as_deref()
    }

    /// Lidarr reports an import. The library was told to scan if `rescanned`.
    pub fn imported(&mut self, album: &Mbid, rescanned: bool, now: Instant) {
        let progress = self.albums.entry(album.clone()).or_default();
        progress.imported.get_or_insert(now);
        progress.reported = true;
        progress.failed = false;
        if rescanned {
            progress.count_scan(now);
        }
    }

    pub fn failed(&mut self, album: &Mbid) {
        self.albums.entry(album.clone()).or_default().failed = true;
    }

    /// How often to check: sooner while the library is about to pick something up.
    pub fn interval(&self) -> Duration {
        let soon = |album: &Progress| album.imported.is_some_and(|at| at.elapsed() < LINGER);
        if self.albums.values().any(soon) {
            CHECK_SOON
        } else {
            CHECK
        }
    }

    /// Start a check: its number, to hand back with the reports, and what to look into. `None`
    /// while one is running or when there's nothing to check.
    pub fn start(&mut self, queue: &Queue, now: Instant) -> Option<(u64, Vec<Job>)> {
        if self.checking {
            return None;
        }
        // One that's still being requested may not have reached the queue we're shown.
        self.albums
            .retain(|mbid, album| album.requesting || queue.waiting_album(mbid).is_some());
        let mut jobs = Vec::new();
        for album in queue.waiting() {
            let progress = self.albums.entry(album.mbid.clone()).or_default();
            let rested = |at: Option<Instant>, pause| {
                at.is_none_or(|at| now.saturating_duration_since(at) >= pause)
            };
            let untracked = progress.state == Some(AlbumAcquisitionState::NotTracked);
            if progress.requesting || (untracked && !rested(progress.checked, UNTRACKED_PAUSE)) {
                continue;
            }
            progress.checked = Some(now);
            jobs.push(Job {
                wanted: Wanted {
                    mbid: album.mbid.clone(),
                    title: album.title.clone(),
                    artist: album.artist.clone(),
                    year: album.year,
                },
                list_tracks: queue.items().iter().any(|item| {
                    item.waiting()
                        .is_some_and(|track| track.album == album.mbid && track.title.is_none())
                }),
                imported: progress.imported.is_some(),
                rescan: progress.scans < MAX_SCANS && rested(progress.scanned, LINGER),
            });
        }
        if jobs.is_empty() {
            return None;
        }
        self.checking = true;
        self.latest += 1;
        Some((self.latest, jobs))
    }

    /// Whether these are the reports of the check that's running, which ends it.
    pub fn finish(&mut self, check: u64) -> bool {
        let current = check == self.latest;
        if current {
            self.checking = false;
        }
        current
    }

    /// Take in what a check found.
    pub fn take(&mut self, report: Report, downloads: &Downloads, now: Instant) -> Outcome {
        let Some(progress) = self.albums.get_mut(&report.mbid) else {
            return Outcome::default();
        };
        let since = |at: Option<Instant>, wait| {
            at.is_some_and(|at| now.saturating_duration_since(at) >= wait)
        };
        if report.cover_url.is_some() {
            progress.cover_url = report.cover_url;
        }
        if report.listed {
            progress.listed.get_or_insert(now);
        }
        if report.searched {
            progress.searched.get_or_insert(now);
        }
        if report.rescanned {
            progress.count_scan(now);
        }
        let downloading = downloads.find(&report.mbid).is_some();
        if downloading {
            // Another release, after one that failed.
            progress.failed = false;
        }
        match &report.state {
            Some(AlbumAcquisitionState::Available) => {
                progress.imported.get_or_insert(now);
            }
            // Imported, but short of tracks, while the app wasn't there to see it.
            Some(AlbumAcquisitionState::Partial { .. })
                if !downloading && since(progress.searched, LINGER) =>
            {
                progress.imported.get_or_insert(now);
            }
            _ => {}
        }
        let unwanted = matches!(
            report.state,
            Some(AlbumAcquisitionState::Missing { monitored: false })
        );
        let missing = matches!(report.state, Some(AlbumAcquisitionState::Missing { .. }));
        if report.state.is_some() {
            progress.state = report.state;
        }

        // Adding an album along with its artist can leave it unwanted or not searched for.
        let ask_again = !progress.asked_again
            && progress.imported.is_none()
            && downloads.items().is_some()
            && !downloading
            && since(progress.listed, SEARCH_DUE)
            && (unwanted || (missing && progress.searched.is_none()));
        if ask_again {
            progress.asked_again = true;
            // Lidarr may not say when it searches; from now on, assume it did.
            progress.searched = Some(now);
        }
        let arrived = report.found.filter(|album| {
            !album.songs.is_empty() && (report.complete || since(progress.imported, LINGER))
        });
        Outcome {
            tracks: report
                .tracks
                .into_iter()
                .map(|track| WaitingTrack {
                    album: report.mbid.clone(),
                    title: Some(track.title),
                    duration: track.duration,
                })
                .collect(),
            arrived,
            ask_again,
        }
    }

    /// Where an album is on its way, in a few words.
    pub fn status(
        &self,
        album: &Mbid,
        downloads: &Downloads,
        connected: bool,
        now: Instant,
    ) -> (String, Tone) {
        let say = |text: &str, tone| (text.to_owned(), tone);
        let nothing = Progress::default();
        let progress = self.albums.get(album).unwrap_or(&nothing);
        if !connected {
            return say("Lidarr isn't connected", Tone::Quiet);
        }
        if progress.requesting {
            return say("Asking Lidarr for it", Tone::Quiet);
        }
        let since = |at: Option<Instant>, wait| {
            at.is_some_and(|at| now.saturating_duration_since(at) >= wait)
        };
        if since(progress.imported, LIBRARY_DUE) {
            return say("Downloaded, but not in your library", Tone::Attention);
        }
        if progress.imported.is_some() {
            return say("Adding it to your library", Tone::Active);
        }
        if let Some(download) = downloads.find(album) {
            return match &download.state {
                _ if download.needs_attention() => say("Can't be imported", Tone::Attention),
                DownloadState::Downloading => (
                    format!("Downloading {:.0}%", download.progress * 100.0),
                    Tone::Active,
                ),
                DownloadState::Importing | DownloadState::ImportPending => {
                    say("Importing", Tone::Active)
                }
                DownloadState::Delayed => say("Waiting for a better release", Tone::Quiet),
                DownloadState::Stalled | DownloadState::ClientUnavailable => {
                    (downloads::state_label(download), Tone::Attention)
                }
                _ => (downloads::state_label(download), Tone::Quiet),
            };
        }
        if progress.failed {
            return say("Download failed", Tone::Attention);
        }
        if progress.state == Some(AlbumAcquisitionState::NotTracked) {
            return say("No longer in Lidarr", Tone::Attention);
        }
        if since(progress.searched, SEARCH_GRACE) {
            say("Not found yet", Tone::Quiet)
        } else {
            say("Searching", Tone::Quiet)
        }
    }
}

/// Look into one album: what the provider has, and whether the library has it too.
pub async fn check(
    job: Job,
    acquisition: Arc<dyn AcquisitionProvider>,
    library: Arc<dyn LibraryProvider>,
) -> Report {
    let mbid = job.wanted.mbid.clone();
    let mut report = Report {
        mbid: mbid.clone(),
        state: None,
        searched: false,
        cover_url: None,
        tracks: Vec::new(),
        listed: !job.list_tracks,
        found: None,
        complete: false,
        rescanned: false,
    };
    let mut files = None;
    match acquisition.album(&mbid).await {
        Ok(Some(album)) => {
            files = match album.state {
                AlbumAcquisitionState::Available => album.track_count,
                AlbumAcquisitionState::Partial { have, .. } => Some(have),
                _ => None,
            };
            report.searched = album.last_search.is_some();
            report.cover_url = album.cover_url;
            report.state = Some(album.state);
        }
        Ok(None) => report.state = Some(AlbumAcquisitionState::NotTracked),
        Err(error) => tracing::debug!(%error, %mbid, "couldn't check on a waiting album"),
    }
    let tracked = !matches!(report.state, None | Some(AlbumAcquisitionState::NotTracked));
    if job.list_tracks && tracked {
        report.tracks = acquisition.album_tracks(&mbid).await.unwrap_or_default();
        report.listed = !report.tracks.is_empty();
    }

    if job.imported || report.state == Some(AlbumAcquisitionState::Available) {
        look(&job, files, library.as_ref(), &mut report).await;
    }
    report
}

/// Look for an imported album in the library, which should have songs for `files` files.
async fn look(job: &Job, files: Option<u32>, library: &dyn LibraryProvider, report: &mut Report) {
    // A running scan may have only part of the album.
    if library.scanning().await.unwrap_or(false) {
        return;
    }
    let mbid = &job.wanted.mbid;
    match discovery::find_imported(&job.wanted, library).await {
        Ok(found) => {
            let songs = found.as_ref().map_or(0, |album| album.songs.len());
            report.complete = files.is_some_and(|files| songs > 0 && songs >= files as usize);
            report.found = found;
        }
        Err(error) => tracing::debug!(%error, %mbid, "couldn't look for an imported album"),
    }
    if !report.complete && job.rescan && library.capabilities().rescan {
        match library.start_rescan().await {
            Ok(()) => tracing::debug!(%mbid, "scanning for an imported album"),
            Err(error) => tracing::debug!(%error, "couldn't start a library scan"),
        }
        // Not again for a while, even if it was refused.
        report.rescanned = true;
    }
}

/// A new entry for the queue.
/// The choice of when an album that isn't here yet should play.
pub fn label(when: When) -> &'static str {
    match when {
        When::Now => "Play as soon as it's ready",
        When::Next => "Play next when it's ready",
        When::InPlace => "Add to queue when it's ready",
    }
}

pub fn entry(album: &RemoteAlbum, when: When) -> WaitingAlbum {
    WaitingAlbum {
        mbid: album.mbid.clone(),
        artist_mbid: album.artist_mbid.clone(),
        title: album.title.clone(),
        artist: album.artist_name.clone(),
        year: album.year,
        when,
        requested_at: unix_now(),
    }
}

/// Whether an album was asked for so long ago that it shouldn't interrupt any more.
pub fn overdue(album: &WaitingAlbum, now: u64) -> bool {
    album.when == When::Now && now.saturating_sub(album.requested_at) >= PATIENCE
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use music_core::memory::MemoryLibrary;
    use music_core::{DownloadAlbum, DownloadItem};

    const RG: &str = "mbid-rg1.1";

    fn mbid() -> Mbid {
        Mbid::new(RG)
    }

    fn remote(state: AlbumAcquisitionState) -> RemoteAlbum {
        RemoteAlbum {
            provider_id: None,
            mbid: mbid(),
            title: "Album 1.1".into(),
            artist_name: "Artist 1".into(),
            artist_mbid: Some(Mbid::new("mbid-ar1")),
            year: None,
            release_date: None,
            release_type: "album".into(),
            secondary_types: Vec::new(),
            cover_url: Some("https://covers/1".into()),
            track_count: None,
            state,
            monitored: false,
            last_search: None,
        }
    }

    /// A queue waiting for the album, and what follows it.
    fn setup() -> (Queue, Waiting, Downloads) {
        let mut queue = Queue::new();
        let album = remote(AlbumAcquisitionState::NotTracked);
        queue.wait(entry(&album, When::Next));
        let mut waiting = Waiting::default();
        waiting.add(&album, true);
        let mut downloads = Downloads::default();
        load(&mut downloads, None);
        (queue, waiting, downloads)
    }

    fn load(downloads: &mut Downloads, state: Option<DownloadState>) {
        let items = state
            .map(|state| DownloadItem {
                id: "1".into(),
                title: "Release".into(),
                artist_name: None,
                artist_mbid: None,
                albums: vec![DownloadAlbum {
                    title: "Album 1.1".into(),
                    mbid: mbid(),
                }],
                progress: 0.45,
                state,
                time_left: None,
                message: None,
                problem: false,
            })
            .into_iter()
            .collect();
        let check = downloads.start(true).unwrap();
        downloads.checked(check, Ok(items));
    }

    fn report(state: AlbumAcquisitionState) -> Report {
        Report {
            mbid: mbid(),
            state: Some(state),
            searched: false,
            cover_url: None,
            tracks: Vec::new(),
            listed: true,
            found: None,
            complete: false,
            rescanned: false,
        }
    }

    const WANTED: AlbumAcquisitionState = AlbumAcquisitionState::Missing { monitored: true };

    fn at(start: Instant, secs: u64) -> Instant {
        start + Duration::from_secs(secs)
    }

    #[test]
    fn statuses_along_the_way() {
        let (_, mut waiting, mut downloads) = setup();
        let now = Instant::now();
        let status = |waiting: &Waiting, downloads: &Downloads, secs| {
            waiting.status(&mbid(), downloads, true, at(now, secs)).0
        };
        assert_eq!(status(&waiting, &downloads, 0), "Asking Lidarr for it");
        waiting.requested(&mbid());
        assert_eq!(status(&waiting, &downloads, 0), "Searching");

        let mut searched = report(WANTED);
        searched.searched = true;
        waiting.take(searched, &downloads, now);
        assert_eq!(status(&waiting, &downloads, 30), "Searching");
        assert_eq!(status(&waiting, &downloads, 90), "Not found yet");

        load(&mut downloads, Some(DownloadState::Downloading));
        assert_eq!(status(&waiting, &downloads, 90), "Downloading 45%");
        load(&mut downloads, Some(DownloadState::ImportBlocked));
        assert_eq!(
            waiting.status(&mbid(), &downloads, true, now),
            ("Can't be imported".into(), Tone::Attention)
        );
        load(&mut downloads, None);
        waiting.failed(&mbid());
        assert_eq!(status(&waiting, &downloads, 90), "Download failed");
        // Lidarr found another release: the failure is history.
        load(&mut downloads, Some(DownloadState::Queued));
        waiting.take(report(WANTED), &downloads, now);
        assert_eq!(status(&waiting, &downloads, 90), "Queued");
        load(&mut downloads, None);
        assert_eq!(status(&waiting, &downloads, 90), "Not found yet");

        waiting.imported(&mbid(), true, at(now, 100));
        assert_eq!(
            status(&waiting, &downloads, 101),
            "Adding it to your library"
        );
        assert_eq!(
            status(&waiting, &downloads, 100 + 601),
            "Downloaded, but not in your library"
        );
        assert_eq!(
            waiting.status(&mbid(), &downloads, false, now).0,
            "Lidarr isn't connected"
        );
    }

    #[test]
    fn lidarr_is_asked_again_once_when_it_isnt_looking() {
        let unwanted = AlbumAcquisitionState::Missing { monitored: false };
        for state in [WANTED, unwanted.clone()] {
            let (_, mut waiting, downloads) = setup();
            waiting.requested(&mbid());
            let now = Instant::now();
            let ask = |waiting: &mut Waiting, downloads: &Downloads, secs| {
                let report = report(state.clone());
                waiting.take(report, downloads, at(now, secs)).ask_again
            };
            assert!(!ask(&mut waiting, &downloads, 0), "it may be about to");
            assert!(!ask(&mut waiting, &downloads, 20));
            assert!(ask(&mut waiting, &downloads, 31));
            assert!(!ask(&mut waiting, &downloads, 100), "only once");
        }

        // Not while the download is there, nor after a search.
        let (_, mut waiting, mut downloads) = setup();
        let now = Instant::now();
        load(&mut downloads, Some(DownloadState::Downloading));
        waiting.take(report(WANTED), &downloads, now);
        let later = at(now, 60);
        assert!(!waiting.take(report(WANTED), &downloads, later).ask_again);
        load(&mut downloads, None);
        let mut searched = report(WANTED);
        searched.searched = true;
        assert!(!waiting.take(searched, &downloads, later).ask_again);
        assert!(!waiting.take(report(WANTED), &downloads, later).ask_again);
        // Unless the search left it unwanted.
        assert!(waiting.take(report(unwanted), &downloads, later).ask_again);
    }

    #[test]
    fn checks_one_at_a_time_and_not_before_the_request() {
        let (queue, mut waiting, _) = setup();
        let now = Instant::now();
        assert!(
            waiting.start(&queue, now).is_none(),
            "still being requested"
        );
        waiting.requested(&mbid());
        let (check, jobs) = waiting.start(&queue, now).unwrap();
        assert!(jobs[0].list_tracks && jobs[0].rescan && !jobs[0].imported);
        assert!(waiting.start(&queue, now).is_none());
        assert!(!waiting.finish(check - 1));
        assert!(waiting.finish(check));
        assert!(waiting.start(&queue, now).is_some());

        // Other server: that check's answer is about nothing.
        waiting.reset();
        assert!(!waiting.finish(check + 1));
        assert!(waiting.start(&queue, now).is_some(), "still in the queue");
        assert!(waiting.start(&Queue::new(), now).is_none());
    }

    #[test]
    fn an_album_lidarr_dropped_is_checked_less_often() {
        let (queue, mut waiting, downloads) = setup();
        waiting.requested(&mbid());
        let now = Instant::now();
        let (check, _) = waiting.start(&queue, now).unwrap();
        waiting.finish(check);
        waiting.take(report(AlbumAcquisitionState::NotTracked), &downloads, now);
        assert_eq!(
            waiting.status(&mbid(), &downloads, true, now).0,
            "No longer in Lidarr"
        );
        assert!(waiting.start(&queue, at(now, 10)).is_none());
        assert!(waiting.start(&queue, at(now, 60)).is_some());
    }

    #[test]
    fn library_scans_are_limited() {
        let (queue, mut waiting, downloads) = setup();
        waiting.requested(&mbid());
        let now = Instant::now();
        waiting.imported(&mbid(), true, now);
        let mut may_scan = |secs| {
            let (check, jobs) = waiting.start(&queue, at(now, secs)).unwrap();
            waiting.finish(check);
            let mut report = report(AlbumAcquisitionState::Available);
            report.rescanned = jobs[0].rescan;
            waiting.take(report, &downloads, at(now, secs));
            jobs[0].rescan
        };
        assert!(!may_scan(10), "the import started one");
        assert!(may_scan(130));
        assert!(!may_scan(140));
        assert!(may_scan(260));
        assert!(!may_scan(1000), "three didn't help");
    }

    #[tokio::test]
    async fn an_album_arrives_once_the_library_has_all_of_it() {
        let library = MemoryLibrary::generate(1, 1, 3, &["Rock"]);
        let job = Job {
            wanted: Wanted {
                mbid: mbid(),
                title: "Album 1.1".into(),
                artist: "Artist 1".into(),
                year: None,
            },
            list_tracks: false,
            imported: true,
            rescan: true,
        };
        for (files, complete) in [(Some(3), true), (Some(5), false), (None, false)] {
            let (_, mut waiting, downloads) = setup();
            waiting.requested(&mbid());
            let now = Instant::now();
            let mut found = report(AlbumAcquisitionState::Available);
            look(&job, files, &library, &mut found).await;
            assert_eq!(found.complete, complete, "{files:?}");
            assert!(!found.rescanned, "this library can't");
            let outcome = waiting.take(found.clone(), &downloads, now);
            assert_eq!(outcome.arrived.is_some(), complete);
            // The rest isn't coming, or how much there is isn't known: take what's there.
            let outcome = waiting.take(found, &downloads, at(now, 120));
            assert_eq!(outcome.arrived.unwrap().songs.len(), 3);
        }
    }

    #[test]
    fn an_import_is_announced_once() {
        // The check can find an album before the history tells of its import, or after.
        let (_, mut waiting, _) = setup();
        waiting.arrived(&mbid());
        assert!(waiting.already_arrived(&mbid()));
        assert!(!waiting.already_arrived(&mbid()), "a later import is new");

        let (_, mut waiting, _) = setup();
        waiting.imported(&mbid(), true, Instant::now());
        waiting.arrived(&mbid());
        assert!(!waiting.already_arrived(&mbid()));
    }

    #[test]
    fn a_partial_import_is_noticed_without_its_history() {
        let (_, mut waiting, downloads) = setup();
        waiting.requested(&mbid());
        let now = Instant::now();
        let partial = || {
            let mut report = report(AlbumAcquisitionState::Partial { have: 8, total: 10 });
            report.searched = true;
            report
        };
        waiting.take(partial(), &downloads, now);
        waiting.take(partial(), &downloads, at(now, 119));
        assert_eq!(
            waiting.status(&mbid(), &downloads, true, at(now, 119)).0,
            "Not found yet"
        );
        waiting.take(partial(), &downloads, at(now, 121));
        assert_eq!(
            waiting.status(&mbid(), &downloads, true, at(now, 121)).0,
            "Adding it to your library"
        );
    }

    #[test]
    fn tracks_become_rows() {
        let (_, mut waiting, downloads) = setup();
        let mut listed = report(WANTED);
        listed.tracks = vec![RemoteTrack {
            title: "One".into(),
            disc: None,
            track_number: Some("1".into()),
            duration: Some(Duration::from_secs(61)),
            has_file: false,
        }];
        let outcome = waiting.take(listed, &downloads, Instant::now());
        assert_eq!(
            outcome.tracks,
            [WaitingTrack {
                album: mbid(),
                title: Some("One".into()),
                duration: Some(Duration::from_secs(61)),
            }]
        );
        assert_eq!(waiting.cover_url(&mbid()), Some("https://covers/1"));
    }

    #[test]
    fn an_hour_later_an_album_no_longer_interrupts() {
        let mut album = entry(&remote(WANTED), When::Now);
        album.requested_at = 1_000;
        assert!(!overdue(&album, 1_000 + 3_599));
        assert!(overdue(&album, 1_000 + 3_600));
        assert!(!overdue(&album, 0), "the clock was set back");
        album.when = When::Next;
        assert!(!overdue(&album, 1_000 + 3_600));
    }
}
