//! Logic that joins the library with acquisition and similarity providers. Only depends on the
//! `music-core` traits, so it works with any combination of providers.
//!
//! Matching follows the Feishin fork: release-group MBID first, then normalized title with a
//! year check that tolerates unknown years. Artist resolution never guesses: without an MBID,
//! only an exact normalized name match counts.

use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};

use music_core::text::normalize_name;
use music_core::{
    AcquisitionProvider, Album, AlbumDetail, AlbumQuery, AlbumSort, Artist, ArtistId, ImportedItem,
    LibraryProvider, Mbid, RemoteAlbum, RemoteArtist, Result, SimilarArtist, SimilarityProvider,
};

/// Whether a provider album is already in the library.
pub fn in_library(remote: &RemoteAlbum, library: &[Album]) -> bool {
    if library
        .iter()
        .any(|album| album.mbid.as_ref() == Some(&remote.mbid))
    {
        return true;
    }
    library
        .iter()
        .any(|album| same_title(album, &remote.title, remote.year))
}

/// Whether a library album has this title (normalized), and this year where both are known.
fn same_title(album: &Album, title: &str, year: Option<i32>) -> bool {
    let title = normalize_name(title);
    !title.is_empty()
        && normalize_name(&album.name) == title
        && match (album.year, year) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        }
}

/// An album to look for in the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// Release-group MBID.
    pub mbid: Mbid,
    pub title: String,
    pub artist: String,
    pub year: Option<i32>,
}

impl Wanted {
    /// The library album this is, if it's among `albums`: by release group, or else by title
    /// and album artist. Of several editions, the one with the most songs.
    fn pick<'a>(&self, albums: &'a [Album]) -> Option<&'a Album> {
        let artist = normalize_name(&self.artist);
        let same_group = |album: &&Album| album.mbid.as_ref() == Some(&self.mbid);
        let same_names = |album: &&Album| {
            same_title(album, &self.title, self.year)
                && !artist.is_empty()
                && (album
                    .artists
                    .iter()
                    .any(|a| normalize_name(&a.name) == artist)
                    || normalize_name(&album.artist_line()) == artist)
        };
        let fullest = |albums: Vec<&'a Album>| albums.into_iter().max_by_key(|a| a.song_count);
        fullest(albums.iter().filter(same_group).collect())
            .or_else(|| fullest(albums.iter().filter(same_names).collect()))
    }
}

/// An album that was just imported, with its songs, once the library has it. Never guesses:
/// `None` unless the release group, or the title and the artist, are the same.
pub async fn find_imported(
    wanted: &Wanted,
    library: &dyn LibraryProvider,
) -> Result<Option<AlbumDetail>> {
    let mut found = library.find_albums(wanted.mbid.as_str()).await?;
    if wanted.pick(&found).is_none() {
        found = library.find_albums(&wanted.title).await?;
    }
    if wanted.pick(&found).is_none() {
        // Servers differ in how they search for titles with unusual characters, but whatever
        // was just imported is among the newest.
        let newest = AlbumQuery::new(AlbumSort::RecentlyAdded, 0, 50);
        found = library.albums(&newest).await?.items;
    }
    match wanted.pick(&found) {
        Some(album) => library.album(&album.id).await.map(Some),
        None => Ok(None),
    }
}

/// Discography entries the library doesn't have, newest first.
pub fn missing_albums(library: &[Album], discography: &[RemoteAlbum]) -> Vec<RemoteAlbum> {
    let mut missing: Vec<RemoteAlbum> = discography
        .iter()
        .filter(|remote| !in_library(remote, library))
        .cloned()
        .collect();
    missing.sort_by(|a, b| b.year.cmp(&a.year).then_with(|| a.title.cmp(&b.title)));
    missing
}

/// Section headings for provider albums, in display order.
pub fn release_group_label(album: &RemoteAlbum) -> &'static str {
    let secondary = |kind: &str| album.secondary_types.iter().any(|t| t == kind);
    if secondary("compilation") {
        "Compilations"
    } else if secondary("live") {
        "Live"
    } else if !album.secondary_types.is_empty() {
        "Other releases"
    } else {
        match album.release_type.as_str() {
            "album" => "Albums",
            "ep" => "EPs",
            "single" => "Singles",
            _ => "Other releases",
        }
    }
}

pub const RELEASE_GROUP_ORDER: [&str; 6] = [
    "Albums",
    "EPs",
    "Singles",
    "Live",
    "Compilations",
    "Other releases",
];

/// Group albums under [`release_group_label`]s, in [`RELEASE_GROUP_ORDER`].
pub fn group_by_release_type<T: Borrow<RemoteAlbum>>(
    albums: impl IntoIterator<Item = T>,
) -> Vec<(&'static str, Vec<T>)> {
    let mut groups: Vec<(&'static str, Vec<T>)> = RELEASE_GROUP_ORDER
        .iter()
        .map(|label| (*label, Vec::new()))
        .collect();
    for album in albums {
        let label = release_group_label(album.borrow());
        if let Some((_, group)) = groups.iter_mut().find(|(l, _)| *l == label) {
            group.push(album);
        }
    }
    groups.retain(|(_, group)| !group.is_empty());
    groups
}

/// The acquisition provider's view of a library artist. Uses the MBID when there is one;
/// otherwise searches by name and takes the match [`pick_by_name`] allows.
pub async fn resolve_artist(
    artist: &Artist,
    acquisition: &dyn AcquisitionProvider,
) -> Result<Option<RemoteArtist>> {
    if let Some(mbid) = &artist.mbid {
        return acquisition.artist(mbid).await;
    }
    if normalize_name(&artist.name).is_empty() {
        return Ok(None);
    }
    let found = acquisition.search_artists(&artist.name).await?;
    Ok(pick_by_name(found, &artist.name))
}

/// The MusicBrainz ID of the artist called `name`, for when the library has none: the
/// acquisition provider's search covers all of MusicBrainz, not only the artists it manages.
pub async fn find_artist_mbid(
    name: &str,
    acquisition: &dyn AcquisitionProvider,
) -> Result<Option<Mbid>> {
    if normalize_name(name).is_empty() {
        return Ok(None);
    }
    let found = acquisition.search_artists(name).await?;
    Ok(pick_by_name(found, name).map(|artist| artist.mbid))
}

/// The search result that is the artist called `name`: the only exact (normalized) name match,
/// or, when several artists share the name, the only one the provider manages. Anything else is
/// ambiguous, so it's `None` rather than a guess.
pub fn pick_by_name(found: Vec<RemoteArtist>, name: &str) -> Option<RemoteArtist> {
    let wanted = normalize_name(name);
    let mut named: Vec<RemoteArtist> = found
        .into_iter()
        .filter(|candidate| !wanted.is_empty() && normalize_name(&candidate.name) == wanted)
        .collect();
    if named.len() > 1 {
        named.retain(|candidate| candidate.tracked.is_some());
    }
    if named.len() == 1 { named.pop() } else { None }
}

/// Names and MBIDs of library artists, for "is this artist in my library?" checks, and the
/// MBIDs of library artist IDs.
#[derive(Debug, Default, Clone)]
pub struct LibraryArtists {
    mbids: HashSet<Mbid>,
    names: HashSet<String>,
    mbid_by_id: HashMap<ArtistId, Mbid>,
    /// Library IDs by normalized name; usually one, more when artists share a name.
    ids_by_name: HashMap<String, Vec<ArtistId>>,
}

impl LibraryArtists {
    pub fn new(artists: &[Artist]) -> Self {
        let mut ids_by_name: HashMap<String, Vec<ArtistId>> = HashMap::new();
        for artist in artists {
            ids_by_name
                .entry(normalize_name(&artist.name))
                .or_default()
                .push(artist.id.clone());
        }
        Self {
            ids_by_name,
            mbids: artists.iter().filter_map(|a| a.mbid.clone()).collect(),
            names: artists.iter().map(|a| normalize_name(&a.name)).collect(),
            mbid_by_id: artists
                .iter()
                .filter_map(|a| Some((a.id.clone(), a.mbid.clone()?)))
                .collect(),
        }
    }

    /// The MusicBrainz ID of a library artist, if it has one.
    pub fn mbid_of(&self, id: &ArtistId) -> Option<&Mbid> {
        self.mbid_by_id.get(id)
    }

    /// The library artist with this MusicBrainz ID.
    pub fn id_of(&self, mbid: &Mbid) -> Option<&ArtistId> {
        self.mbid_by_id
            .iter()
            .find(|(_, known)| *known == mbid)
            .map(|(id, _)| id)
    }

    /// The library artist with this MusicBrainz ID, or else the only one with this name. One
    /// with another ID is someone else by the same name, so names only match artists without.
    pub fn find(&self, mbid: &Mbid, name: &str) -> Option<&ArtistId> {
        self.id_of(mbid).or_else(|| {
            let mut unnamed = self
                .ids_by_name
                .get(&normalize_name(name))?
                .iter()
                .filter(|id| !self.mbid_by_id.contains_key(*id));
            match (unnamed.next(), unnamed.next()) {
                (Some(id), None) => Some(id),
                _ => None,
            }
        })
    }

    pub fn contains(&self, mbid: &Mbid, name: &str) -> bool {
        self.mbids.contains(mbid) || self.names.contains(&normalize_name(name))
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

/// Similar artists that aren't in the library, most similar first.
pub async fn similar_not_in_library(
    seed: &Mbid,
    similarity: &dyn SimilarityProvider,
    library: &LibraryArtists,
    limit: usize,
) -> Result<Vec<SimilarArtist>> {
    let similar = similarity
        .similar_artists(seed, u32::try_from(limit * 3).unwrap_or(u32::MAX))
        .await?;
    Ok(similar
        .into_iter()
        .filter(|artist| &artist.mbid != seed && !library.contains(&artist.mbid, &artist.name))
        .take(limit)
        .collect())
}

/// How far one kind of provider history has been read, to tell new entries from old ones.
///
/// The first read only records where history ends, so starting the app never reports what
/// happened before.
#[derive(Debug, Default, Clone)]
pub struct HistoryCursor {
    /// Date of the newest entry seen (RFC 3339, as the provider reports it).
    newest: Option<String>,
    primed: bool,
}

impl HistoryCursor {
    /// Date of the newest entry seen; ask for entries since then in the next check.
    pub fn date(&self) -> Option<&str> {
        self.newest.as_deref()
    }

    /// Move past `entries`; return the ones not seen before.
    pub fn advance<T>(&mut self, entries: Vec<T>, date: impl Fn(&T) -> &String) -> Vec<T> {
        let fresh: Vec<T> = entries
            .into_iter()
            .filter(|entry| {
                self.newest
                    .as_ref()
                    .is_none_or(|newest| date(entry) > newest)
            })
            .collect();
        if let Some(newest) = fresh.iter().map(&date).max() {
            self.newest = Some(newest.clone());
        }
        if self.primed {
            fresh
        } else {
            self.primed = true;
            Vec::new()
        }
    }
}

/// Watches the acquisition provider for finished imports and asks the library to rescan.
#[derive(Debug, Default, Clone)]
pub struct ImportWatcher {
    history: HistoryCursor,
}

impl ImportWatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Date of the newest import seen; pass to `recent_imports` for the next check.
    pub fn cursor(&self) -> Option<&str> {
        self.history.date()
    }

    /// New imports since the last check. Rescans the library when there are any and
    /// `rescan` is true (it needs a capable provider and usually admin rights).
    pub async fn check(
        &mut self,
        acquisition: &dyn AcquisitionProvider,
        library: &dyn LibraryProvider,
        rescan: bool,
    ) -> Result<Vec<ImportedItem>> {
        let imports = acquisition.recent_imports(self.cursor()).await?;
        let fresh = self.advance(imports);
        if !fresh.is_empty()
            && rescan
            && let Err(error) = library.start_rescan().await
        {
            tracing::warn!(%error, "library rescan after import failed");
        }
        Ok(fresh)
    }

    /// Move the cursor past `imports`; return the ones not seen before.
    pub fn advance(&mut self, imports: Vec<ImportedItem>) -> Vec<ImportedItem> {
        self.history.advance(imports, |item| &item.date)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use music_core::{AlbumAcquisitionState, AlbumId, ArtistId, TrackedArtist};

    fn found(name: &str, mbid: &str, managed: bool) -> RemoteArtist {
        RemoteArtist {
            mbid: Mbid::new(mbid),
            name: name.into(),
            disambiguation: None,
            overview: None,
            image_url: None,
            tracked: managed.then(|| TrackedArtist {
                provider_id: "7".into(),
                monitored: true,
                new_albums: music_core::NewAlbums::None,
                quality_profile_id: None,
                metadata_profile_id: None,
                album_count: None,
                track_file_count: None,
            }),
        }
    }

    #[test]
    fn names_pick_one_artist_or_none() {
        let pick = |list: Vec<RemoteArtist>, name: &str| {
            pick_by_name(list, name).map(|artist| artist.mbid.as_str().to_owned())
        };
        // Case and punctuation don't matter; partial matches don't count.
        let list = vec![
            found("Arm's Length", "a", false),
            found("Arms Race", "b", false),
        ];
        assert_eq!(pick(list, "arm’s length").as_deref(), Some("a"));
        assert_eq!(
            pick(vec![found("Arms Race", "b", false)], "Arm's Length"),
            None
        );

        // Two artists share the name: the one Lidarr manages, or none.
        let twins =
            |managed: bool| vec![found("Mirage", "x", false), found("Mirage", "y", managed)];
        assert_eq!(pick(twins(true), "Mirage").as_deref(), Some("y"));
        assert_eq!(pick(twins(false), "Mirage"), None);

        assert_eq!(pick(vec![found("", "z", false)], ""), None);
    }

    fn library_album(name: &str, year: Option<i32>, mbid: Option<&str>) -> Album {
        Album {
            id: AlbumId::new(name),
            name: name.into(),
            artists: Vec::new(),
            year,
            genres: Vec::new(),
            song_count: None,
            duration: None,
            cover_art: None,
            starred: false,
            rating: None,
            play_count: None,
            release_types: Vec::new(),
            mbid: mbid.map(Mbid::new),
            release_mbid: None,
        }
    }

    fn remote(
        title: &str,
        year: Option<i32>,
        mbid: &str,
        kind: &str,
        secondary: &[&str],
    ) -> RemoteAlbum {
        RemoteAlbum {
            provider_id: Some("1".into()),
            mbid: Mbid::new(mbid),
            title: title.into(),
            artist_name: "X".into(),
            artist_mbid: None,
            year,
            release_date: None,
            release_type: kind.into(),
            secondary_types: secondary.iter().map(|s| s.to_string()).collect(),
            cover_url: None,
            track_count: None,
            state: AlbumAcquisitionState::Missing { monitored: false },
            monitored: false,
            last_search: None,
        }
    }

    #[test]
    fn matching_by_mbid_then_name_and_year() {
        let library = vec![
            library_album("Totally Different Title", Some(2001), Some("rg-1")),
            library_album("Björk's Album!", Some(2005), None),
            library_album("No Year", None, None),
        ];
        // Same release group, different title.
        assert!(in_library(
            &remote("Retitled", Some(2001), "rg-1", "album", &[]),
            &library
        ));
        // Name match ignores case, accents and punctuation; years must agree when known.
        assert!(in_library(
            &remote("bjork's album", Some(2005), "rg-2", "album", &[]),
            &library
        ));
        assert!(!in_library(
            &remote("Bjork's Album", Some(2010), "rg-2", "album", &[]),
            &library
        ));
        assert!(in_library(
            &remote("Bjork's Album", None, "rg-2", "album", &[]),
            &library
        ));
        assert!(in_library(
            &remote("No Year", Some(1999), "rg-3", "album", &[]),
            &library
        ));
        assert!(!in_library(
            &remote("Something Else", Some(2001), "rg-9", "album", &[]),
            &library
        ));
    }

    #[test]
    fn an_imported_album_is_picked_by_release_group_or_title_and_artist() {
        let by = |artist: &str, mut album: Album| {
            album.artists = vec![music_core::ArtistRef {
                id: None,
                name: artist.into(),
                mbid: None,
            }];
            album
        };
        let wanted = Wanted {
            mbid: Mbid::new("rg-1"),
            title: "Björk’s Album".into(),
            artist: "Björk".into(),
            year: Some(2005),
        };
        let pick = |albums: &[Album]| wanted.pick(albums).map(|a| a.id.as_str().to_owned());

        // The release group wins over an album that only shares the names.
        let mut tagged = by(
            "Someone",
            library_album("Renamed", Some(1999), Some("rg-1")),
        );
        let named = by("bjork", library_album("Bjork's Album", Some(2005), None));
        assert_eq!(
            pick(&[named.clone(), tagged.clone()]).as_deref(),
            Some("Renamed")
        );
        assert_eq!(pick(&[named]).as_deref(), Some("Bjork's Album"));

        // The same title by someone else, or from another year, is another album.
        let title = "Bjork's Album";
        assert_eq!(
            pick(&[by("Other", library_album(title, Some(2005), None))]),
            None
        );
        assert_eq!(
            pick(&[by("Björk", library_album(title, Some(2015), None))]),
            None
        );
        assert_eq!(pick(&[library_album(title, Some(2005), None)]), None);

        // Two editions: the fuller one.
        tagged.song_count = Some(10);
        let mut deluxe = tagged.clone();
        deluxe.id = AlbumId::new("Deluxe");
        deluxe.song_count = Some(18);
        assert_eq!(
            pick(&[tagged.clone(), deluxe, tagged]).as_deref(),
            Some("Deluxe")
        );
    }

    #[tokio::test]
    async fn an_imported_album_is_found_with_its_songs() {
        let library = music_core::memory::MemoryLibrary::generate(2, 2, 3, &["Rock"]);
        let mut wanted = Wanted {
            mbid: Mbid::new("mbid-rg2.1"),
            title: "Something else".into(),
            artist: "Artist 2".into(),
            year: None,
        };
        let found = find_imported(&wanted, &library).await.unwrap().unwrap();
        assert_eq!(found.album.name, "Album 2.1");
        assert_eq!(found.songs.len(), 3);

        wanted.mbid = Mbid::new("unknown");
        assert_eq!(find_imported(&wanted, &library).await.unwrap(), None);
        wanted.title = "album 1.2".into();
        assert_eq!(
            find_imported(&wanted, &library).await.unwrap(),
            None,
            "by another artist"
        );
        wanted.artist = "Artist 1".into();
        let found = find_imported(&wanted, &library).await.unwrap().unwrap();
        assert_eq!(found.album.name, "Album 1.2");
    }

    #[test]
    fn missing_albums_are_grouped_newest_first() {
        let library = vec![library_album("Have", Some(2010), Some("rg-have"))];
        let discography = vec![
            remote("Have", Some(2010), "rg-have", "album", &[]),
            remote("Old LP", Some(2001), "rg-a", "album", &[]),
            remote("New LP", Some(2020), "rg-b", "album", &[]),
            remote("An EP", Some(2015), "rg-c", "ep", &[]),
            remote("Live LP", Some(2016), "rg-d", "album", &["live"]),
            remote("Best Of", Some(2018), "rg-e", "album", &["compilation"]),
            remote("Remixes", Some(2019), "rg-f", "album", &["remix"]),
        ];
        let missing = missing_albums(&library, &discography);
        assert_eq!(missing.len(), 6);
        let groups = group_by_release_type(missing);
        let labels: Vec<_> = groups.iter().map(|(label, _)| *label).collect();
        assert_eq!(
            labels,
            ["Albums", "EPs", "Live", "Compilations", "Other releases"]
        );
        let lps: Vec<_> = groups[0].1.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(lps, ["New LP", "Old LP"]);
    }

    #[test]
    fn library_artist_lookup() {
        let artists = vec![Artist {
            id: ArtistId::new("1"),
            name: "Sigur Rós".into(),
            album_count: None,
            cover_art: None,
            image_url: None,
            starred: false,
            mbid: Some(Mbid::new("sr")),
        }];
        let index = LibraryArtists::new(&artists);
        assert!(index.contains(&Mbid::new("other"), "sigur ros"));
        assert!(index.contains(&Mbid::new("sr"), "renamed"));
        assert!(!index.contains(&Mbid::new("x"), "Múm"));
    }

    #[test]
    fn finding_a_library_artist() {
        let artist = |id: &str, name: &str, mbid: Option<&str>| Artist {
            id: ArtistId::new(id),
            name: name.into(),
            album_count: None,
            cover_art: None,
            image_url: None,
            starred: false,
            mbid: mbid.map(Mbid::new),
        };
        let index = LibraryArtists::new(&[
            artist("1", "Sigur Rós", Some("sr")),
            artist("2", "Múm", None),
            artist("3", "Twin", None),
            artist("4", "twin", None),
            artist("5", "Low", Some("low-us")),
        ]);
        let found = |mbid: &str, name: &str| index.find(&Mbid::new(mbid), name).cloned();
        assert_eq!(found("sr", "renamed"), Some(ArtistId::new("1")));
        assert_eq!(found("other", "mum"), Some(ArtistId::new("2")));
        assert_eq!(found("other", "Twin"), None, "two artists by that name");
        assert_eq!(found("low-uk", "Low"), None, "someone else by that name");
        assert_eq!(found("other", "Nobody"), None);
    }

    fn import(date: &str) -> ImportedItem {
        ImportedItem {
            id: date.into(),
            artist_name: None,
            artist_mbid: None,
            album_title: None,
            album_mbid: None,
            date: date.into(),
        }
    }

    #[test]
    fn an_empty_history_still_counts_as_read() {
        let mut cursor = HistoryCursor::default();
        let read = |cursor: &mut HistoryCursor, dates: &[&str]| {
            cursor
                .advance(dates.iter().map(|d| (*d).to_owned()).collect(), |d| d)
                .len()
        };
        assert_eq!(read(&mut cursor, &[]), 0);
        assert_eq!(cursor.date(), None);
        // Nothing had ever failed; the first failure is news.
        assert_eq!(read(&mut cursor, &["2026-01-02T00:00:00Z"]), 1);
        assert_eq!(cursor.date(), Some("2026-01-02T00:00:00Z"));
        assert_eq!(read(&mut cursor, &["2026-01-02T00:00:00Z"]), 0);
    }

    #[test]
    fn import_watcher_primes_then_reports_new_items() {
        let mut watcher = ImportWatcher::new();
        assert!(
            watcher
                .advance(vec![import("2026-01-02T00:00:00Z")])
                .is_empty(),
            "first check is a baseline"
        );
        // The provider may repeat the boundary item; only newer ones count.
        let fresh = watcher.advance(vec![
            import("2026-01-02T00:00:00Z"),
            import("2026-01-03T00:00:00Z"),
        ]);
        assert_eq!(fresh.len(), 1);
        assert!(
            watcher
                .advance(vec![import("2026-01-03T00:00:00Z")])
                .is_empty()
        );
    }
}
