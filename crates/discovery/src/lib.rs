//! Logic that joins the library with acquisition and similarity providers. Only depends on the
//! `music-core` traits, so it works with any combination of providers.
//!
//! Matching follows the Feishin fork: release-group MBID first, then normalized title with a
//! year check that tolerates unknown years. Artist resolution never guesses: without an MBID,
//! only an exact normalized name match counts.

use std::borrow::Borrow;
use std::collections::HashSet;

use music_core::text::normalize_name;
use music_core::{
    AcquisitionProvider, Album, Artist, ImportedItem, LibraryProvider, Mbid, RemoteAlbum,
    RemoteArtist, Result, SimilarArtist, SimilarityProvider,
};

/// Whether a provider album is already in the library.
pub fn in_library(remote: &RemoteAlbum, library: &[Album]) -> bool {
    if library
        .iter()
        .any(|album| album.mbid.as_ref() == Some(&remote.mbid))
    {
        return true;
    }
    let title = normalize_name(&remote.title);
    !title.is_empty()
        && library.iter().any(|album| {
            normalize_name(&album.name) == title
                && match (album.year, remote.year) {
                    (Some(a), Some(b)) => a == b,
                    _ => true,
                }
        })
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
/// otherwise searches by name and accepts only an exact normalized match.
pub async fn resolve_artist(
    artist: &Artist,
    acquisition: &dyn AcquisitionProvider,
) -> Result<Option<RemoteArtist>> {
    if let Some(mbid) = &artist.mbid {
        return acquisition.artist(mbid).await;
    }
    let wanted = normalize_name(&artist.name);
    if wanted.is_empty() {
        return Ok(None);
    }
    let mut matches = acquisition
        .search_artists(&artist.name)
        .await?
        .into_iter()
        .filter(|candidate| normalize_name(&candidate.name) == wanted);
    let first = matches.next();
    // Two artists with the same name: ambiguous, so don't guess.
    if matches.next().is_some() {
        return Ok(None);
    }
    Ok(first)
}

/// Names and MBIDs of library artists, for "is this artist in my library?" checks.
#[derive(Debug, Default, Clone)]
pub struct LibraryArtists {
    mbids: HashSet<Mbid>,
    names: HashSet<String>,
}

impl LibraryArtists {
    pub fn new(artists: &[Artist]) -> Self {
        Self {
            mbids: artists.iter().filter_map(|a| a.mbid.clone()).collect(),
            names: artists.iter().map(|a| normalize_name(&a.name)).collect(),
        }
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

/// Watches the acquisition provider for finished imports and asks the library to rescan.
///
/// The first check only records where history ends, so starting the app never triggers a
/// rescan for old imports.
#[derive(Debug, Default, Clone)]
pub struct ImportWatcher {
    /// Date of the newest import seen (RFC 3339, as the provider reports it).
    cursor: Option<String>,
    primed: bool,
}

impl ImportWatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Date of the newest import seen; pass to `recent_imports` for the next check.
    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }

    /// New imports since the last check. Rescans the library when there are any and
    /// `rescan` is true (it needs a capable provider and usually admin rights).
    pub async fn check(
        &mut self,
        acquisition: &dyn AcquisitionProvider,
        library: &dyn LibraryProvider,
        rescan: bool,
    ) -> Result<Vec<ImportedItem>> {
        let imports = acquisition.recent_imports(self.cursor.as_deref()).await?;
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
        let fresh: Vec<ImportedItem> = imports
            .into_iter()
            .filter(|item| {
                self.cursor
                    .as_ref()
                    .is_none_or(|cursor| &item.date > cursor)
            })
            .collect();
        if let Some(newest) = fresh.iter().map(|item| &item.date).max() {
            self.cursor = Some(newest.clone());
        }
        if self.primed {
            fresh
        } else {
            self.primed = true;
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use music_core::{AlbumAcquisitionState, AlbumId, ArtistId};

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
            release_type: kind.into(),
            secondary_types: secondary.iter().map(|s| s.to_string()).collect(),
            cover_url: None,
            track_count: None,
            state: AlbumAcquisitionState::Missing { monitored: false },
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

    fn import(date: &str) -> ImportedItem {
        ImportedItem {
            id: date.into(),
            artist_name: None,
            album_title: None,
            album_mbid: None,
            date: date.into(),
        }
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
