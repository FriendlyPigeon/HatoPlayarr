//! The acquisition provider's download queue, for the sidebar's count and the Activity page.
//!
//! Checked in the background while Lidarr is connected, and more often while the Activity page
//! is open. Lidarr itself only asks its download clients for progress once a minute, so while
//! someone is watching the app also asks it to do that sooner.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use music_core::{DownloadItem, DownloadState, Mbid};

/// How often to check the queue in the background.
pub const CHECK: Duration = Duration::from_secs(30);
/// How often to check it while the Activity page is open.
pub const CHECK_OPEN: Duration = Duration::from_secs(5);
/// How long to leave Lidarr alone before asking it for fresh progress again. A bit under three
/// checks, so it happens on every third one.
const REFRESH: Duration = Duration::from_secs(14);

#[derive(Debug, Default)]
pub struct Downloads {
    /// `None` until first loaded.
    items: Option<Vec<DownloadItem>>,
    /// Why the last check failed, if it did. The items are then from an earlier one.
    pub error: Option<String>,
    checking: bool,
    /// Number of the newest check; answers to older ones are dropped.
    latest: u64,
    /// When the provider was last asked for fresh progress.
    refreshed: Option<Instant>,
    /// Downloads whose problem was already reported, `None` until the first check.
    reported: Option<HashSet<String>>,
}

impl Downloads {
    /// Forget everything (another server, or none).
    pub fn reset(&mut self) {
        *self = Self {
            // Not to be confused with a check that's still running.
            latest: self.latest + 1,
            ..Self::default()
        };
    }

    /// The queue, once loaded: what needs attention first, then by how far along it is.
    pub fn items(&self) -> Option<&[DownloadItem]> {
        self.items.as_deref()
    }

    /// The download that holds an album, if there is one.
    pub fn find(&self, album: &Mbid) -> Option<&DownloadItem> {
        self.items()?
            .iter()
            .find(|item| item.albums.iter().any(|held| &held.mbid == album))
    }

    /// How many downloads there are and whether any needs attention. `None` when there are none,
    /// or when the last check failed and an old count would mislead.
    pub fn count(&self) -> Option<(usize, bool)> {
        let items = self.items().filter(|items| !items.is_empty())?;
        self.error
            .is_none()
            .then(|| (items.len(), items.iter().any(DownloadItem::needs_attention)))
    }

    /// Start a check: its number, to hand to [`Downloads::checked`]. `None` while one is
    /// running, unless `force`d because the queue just changed.
    pub fn start(&mut self, force: bool) -> Option<u64> {
        if self.checking && !force {
            return None;
        }
        self.checking = true;
        self.latest += 1;
        Some(self.latest)
    }

    /// A check finished. Returns a message about imports that got stuck since the last one.
    pub fn checked(
        &mut self,
        check: u64,
        result: Result<Vec<DownloadItem>, String>,
    ) -> Option<String> {
        if check != self.latest {
            return None;
        }
        self.checking = false;
        let mut items = match result {
            Ok(items) => items,
            Err(error) => {
                self.error = Some(error);
                return None;
            }
        };
        self.error = None;
        // Not by time left or progress: rows would trade places under the pointer.
        items.sort_by_cached_key(|item| (rank(item), name(item).to_lowercase(), item.id.clone()));
        let problem = self.report(&items);
        self.items = Some(items);
        problem
    }

    /// Whether to ask the provider for fresh progress now: something that's `awaited` is
    /// downloading.
    pub fn refresh_due(&mut self, now: Instant, awaited: impl Fn(&DownloadItem) -> bool) -> bool {
        let downloading = self
            .items()
            .unwrap_or_default()
            .iter()
            .any(|item| item.state == DownloadState::Downloading && awaited(item));
        let rested = self
            .refreshed
            .is_none_or(|at| now.saturating_duration_since(at) >= REFRESH);
        let due = downloading && rested;
        if due {
            self.refreshed = Some(now);
        }
        due
    }

    fn report(&mut self, items: &[DownloadItem]) -> Option<String> {
        // Failed downloads are reported from history: most leave the queue before it's checked.
        let stuck =
            |item: &&DownloadItem| item.needs_attention() && item.state != DownloadState::Failed;
        let Some(reported) = &mut self.reported else {
            // Whatever was stuck when the app started isn't news; the sidebar shows it.
            self.reported = Some(items.iter().filter(stuck).map(|i| i.id.clone()).collect());
            return None;
        };
        // Once per download: Lidarr keeps retrying stuck imports, so they come and go.
        reported.retain(|id| items.iter().any(|item| &item.id == id));
        let fresh: Vec<&DownloadItem> = items
            .iter()
            .filter(stuck)
            .filter(|item| reported.insert(item.id.clone()))
            .collect();
        match fresh.as_slice() {
            [] => None,
            [item] => Some(match &item.message {
                Some(message) => format!("Can't import “{}”: {message}", album_line(item)),
                None => format!("Can't import “{}”", album_line(item)),
            }),
            [first, rest @ ..] => Some(format!(
                "Can't import “{}” and {} more",
                album_line(first),
                rest.len()
            )),
        }
    }
}

fn rank(item: &DownloadItem) -> u8 {
    match item.state {
        _ if item.needs_attention() => 0,
        DownloadState::Importing | DownloadState::ImportPending => 1,
        DownloadState::Downloading => 2,
        DownloadState::Stalled => 3,
        _ => 4,
    }
}

/// The album being downloaded ("Album", "Album and 3 more"), or the release's name when the
/// provider doesn't know the album.
pub fn album_line(item: &DownloadItem) -> String {
    match item.albums.as_slice() {
        [] => item.title.clone(),
        [album] => album.title.clone(),
        [first, rest @ ..] => format!("{} and {} more", first.title, rest.len()),
    }
}

/// "Album — Artist", as the Activity page shows it, to sort by.
fn name(item: &DownloadItem) -> String {
    match &item.artist_name {
        Some(artist) if !item.albums.is_empty() => format!("{} — {artist}", album_line(item)),
        _ => album_line(item),
    }
}

/// What a download is doing, in plain words.
pub fn state_label(item: &DownloadItem) -> String {
    match &item.state {
        DownloadState::ImportBlocked => "Can't be imported",
        DownloadState::ImportPending | DownloadState::Importing if item.needs_attention() => {
            "Can't be imported"
        }
        DownloadState::Queued => "Queued",
        DownloadState::Delayed => "Held back in case a better release turns up",
        DownloadState::ClientUnavailable => "Waiting for the download client",
        DownloadState::Paused => "Paused",
        DownloadState::Downloading => "Downloading",
        DownloadState::Stalled => "Stalled",
        DownloadState::ImportPending => "Waiting to be imported",
        DownloadState::Importing => "Importing",
        DownloadState::Failed => "Failed",
        DownloadState::Other(state) => return humanize(state),
    }
    .to_owned()
}

/// `importPending` → "Import pending".
fn humanize(status: &str) -> String {
    let mut out = String::new();
    for (i, c) in status.chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// What can be done to a download, after asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Cancel it.
    Remove,
    /// Cancel it, never pick that release again and search for another.
    Retry,
}

#[cfg(test)]
mod tests {
    use super::*;
    use music_core::{DownloadAlbum, Mbid};

    fn item(id: &str, album: &str, state: DownloadState) -> DownloadItem {
        DownloadItem {
            id: id.into(),
            title: format!("{album}.FLAC-GROUP"),
            artist_name: Some("Somebody".into()),
            artist_mbid: None,
            albums: vec![DownloadAlbum {
                title: album.into(),
                mbid: Mbid::new(id),
            }],
            progress: 0.5,
            state,
            time_left: None,
            message: None,
            problem: false,
        }
    }

    fn check(downloads: &mut Downloads, items: Vec<DownloadItem>) -> Option<String> {
        let number = downloads.start(true).expect("forced");
        downloads.checked(number, Ok(items))
    }

    #[test]
    fn names() {
        let mut download = item("1", "First", DownloadState::Downloading);
        assert_eq!(name(&download), "First — Somebody");
        for title in ["Second", "Third"] {
            download.albums.push(DownloadAlbum {
                title: title.into(),
                mbid: Mbid::new(title),
            });
        }
        assert_eq!(name(&download), "First and 2 more — Somebody");
        download.albums.clear();
        assert_eq!(name(&download), "First.FLAC-GROUP");
    }

    #[test]
    fn stuck_downloads_come_first_and_are_counted() {
        let mut downloads = Downloads::default();
        assert_eq!(downloads.count(), None);
        check(
            &mut downloads,
            vec![
                item("1", "Queued", DownloadState::Queued),
                item("2", "beta", DownloadState::Downloading),
                item("3", "Alpha", DownloadState::Downloading),
            ],
        );
        assert_eq!(downloads.count(), Some((3, false)));
        check(
            &mut downloads,
            vec![
                item("1", "Queued", DownloadState::Queued),
                item("2", "beta", DownloadState::Downloading),
                item("3", "Alpha", DownloadState::Downloading),
                item("4", "Stuck", DownloadState::ImportBlocked),
            ],
        );
        let ids: Vec<_> = downloads.items().unwrap().iter().map(|i| &i.id).collect();
        assert_eq!(ids, ["4", "3", "2", "1"]);
        assert_eq!(downloads.count(), Some((4, true)));

        // An unreachable server: keep the list, but don't claim a count.
        let number = downloads.start(false).unwrap();
        assert_eq!(downloads.checked(number, Err("offline".into())), None);
        assert_eq!(downloads.count(), None);
        assert_eq!(downloads.items().unwrap().len(), 4);

        check(&mut downloads, Vec::new());
        assert_eq!(downloads.count(), None);
    }

    #[test]
    fn a_stuck_import_is_reported_once() {
        let mut downloads = Downloads::default();
        let old = item("1", "Old", DownloadState::ImportBlocked);
        assert_eq!(
            check(&mut downloads, vec![old.clone()]),
            None,
            "stuck before the app started"
        );

        let mut new = item("2", "New", DownloadState::Downloading);
        assert_eq!(check(&mut downloads, vec![old.clone(), new.clone()]), None);
        new.state = DownloadState::ImportBlocked;
        new.message = Some("Not close enough".into());
        assert_eq!(
            check(&mut downloads, vec![old.clone(), new.clone()]).as_deref(),
            Some("Can't import “New”: Not close enough")
        );
        // Lidarr tries again and gets stuck again.
        let mut retried = new.clone();
        retried.state = DownloadState::Importing;
        assert_eq!(check(&mut downloads, vec![old.clone(), retried]), None);
        assert_eq!(check(&mut downloads, vec![old.clone(), new.clone()]), None);
        // It left the queue and came back: that's a new problem.
        assert_eq!(check(&mut downloads, vec![old.clone()]), None);
        assert!(check(&mut downloads, vec![old, new]).is_some());
    }

    #[test]
    fn failures_and_stalls_are_not_reported_from_the_queue() {
        let mut downloads = Downloads::default();
        check(&mut downloads, Vec::new());
        let failed = item("1", "Failed", DownloadState::Failed);
        let stalled = item("2", "Stalled", DownloadState::Stalled);
        assert_eq!(check(&mut downloads, vec![failed, stalled]), None);
        assert_eq!(downloads.count(), Some((2, true)));
    }

    #[test]
    fn only_the_newest_check_counts() {
        let mut downloads = Downloads::default();
        let old = downloads.start(false).unwrap();
        assert_eq!(downloads.start(false), None, "one at a time");
        // A download was just removed: look again without waiting.
        let new = downloads.start(true).unwrap();
        downloads.checked(new, Ok(Vec::new()));
        downloads.checked(old, Ok(vec![item("1", "Gone", DownloadState::Queued)]));
        assert_eq!(downloads.items(), Some(&[][..]));

        // Likewise for a check of a server that's no longer connected.
        let old = downloads.start(false).unwrap();
        downloads.reset();
        downloads.checked(old, Ok(vec![item("1", "Gone", DownloadState::Queued)]));
        assert_eq!(downloads.items(), None);
        assert!(downloads.start(false).is_some());
    }

    #[test]
    fn asks_for_progress_only_while_downloading_and_not_too_often() {
        let mut downloads = Downloads::default();
        let start = Instant::now();
        let due = |downloads: &mut Downloads, at| downloads.refresh_due(at, |_| true);
        assert!(!due(&mut downloads, start));
        check(
            &mut downloads,
            vec![item("1", "Queued", DownloadState::Queued)],
        );
        assert!(!due(&mut downloads, start));
        check(
            &mut downloads,
            vec![item("1", "Now", DownloadState::Downloading)],
        );
        let after = |secs| start + Duration::from_secs(secs);
        assert!(due(&mut downloads, start));
        assert!(!due(&mut downloads, after(5)));
        assert!(!due(&mut downloads, after(10)));
        assert!(due(&mut downloads, after(15)));
        assert!(!due(&mut downloads, after(20)));
        assert!(
            !downloads.refresh_due(after(60), |item| item.id == "2"),
            "nothing awaited is downloading"
        );
    }

    #[test]
    fn finds_the_download_holding_an_album() {
        let mut downloads = Downloads::default();
        assert_eq!(downloads.find(&Mbid::new("1")), None);
        let mut pack = item("1", "First", DownloadState::Downloading);
        pack.albums.push(DownloadAlbum {
            title: "Second".into(),
            mbid: Mbid::new("second"),
        });
        check(&mut downloads, vec![pack]);
        let found = downloads.find(&Mbid::new("second")).unwrap();
        assert_eq!(found.id, "1");
        assert_eq!(downloads.find(&Mbid::new("third")), None);
    }

    #[test]
    fn unknown_states_are_made_readable() {
        assert_eq!(humanize("importPending"), "Import pending");
        assert_eq!(humanize("downloading"), "Downloading");
    }
}
