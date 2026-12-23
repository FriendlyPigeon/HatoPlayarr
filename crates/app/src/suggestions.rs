//! The side bar's Suggestions: artists similar to the one playing that aren't in the library.
//!
//! Looked up from the similarity provider (ListenBrainz) whenever the playing artist changes
//! while the side bar is open, the same lookup the artist page does. Only the artist's MusicBrainz
//! ID is sent, and the provider caches answers for a day. When the library has no ID for the
//! artist, the app finds it by name through Lidarr first.

use discovery::LibraryArtists;
use music_core::{ArtistRef, Mbid, SimilarArtist, Song};

/// How many to list at most.
pub const LIMIT: usize = 20;

/// MusicBrainz's "Various Artists": similar artists to it would be noise.
const VARIOUS_ARTISTS: &str = "89ad4ac3-39f7-470e-963a-56509c546377";

/// Suggestions for one artist.
#[derive(Debug, Clone)]
pub struct Suggestions {
    /// The artist they're similar to.
    pub artist: String,
    pub mbid: Option<Mbid>,
    pub status: Status,
}

#[derive(Debug, Clone)]
pub enum Status {
    /// Similarity lookups are turned off in Settings.
    Off,
    /// The artist has no MusicBrainz ID to look up. `searched`: Lidarr was asked by name too.
    NoMbid {
        searched: bool,
    },
    Loading,
    /// Everything the provider returned, most similar first (owned artists included).
    Loaded(Vec<SimilarArtist>),
    Failed(String),
}

impl Suggestions {
    /// The ones not in the library, most similar first.
    pub fn missing<'a>(
        &'a self,
        library: &'a LibraryArtists,
    ) -> impl Iterator<Item = &'a SimilarArtist> + 'a {
        let similar = match &self.status {
            Status::Loaded(similar) => similar.as_slice(),
            _ => &[],
        };
        similar
            .iter()
            .filter(|artist| !library.contains(&artist.mbid, &artist.name))
            .take(LIMIT)
    }
}

/// `mbid`, unless it's one whose similar artists would be noise ("Various Artists").
pub fn usable(mbid: Mbid) -> Option<Mbid> {
    (mbid.as_str() != VARIOUS_ARTISTS).then_some(mbid)
}

/// Whose similar artists to show while `song` plays: the first credited artist with a
/// MusicBrainz ID (its own, or its library entry's), trying the track's artists before the album
/// artists so compilations go by who's actually playing. Without any ID, the first artist's
/// name, to find one by (or to say why there's nothing).
pub fn seed(song: &Song, library: &LibraryArtists) -> Option<(String, Option<Mbid>)> {
    let mbid_of = |artist: &ArtistRef| {
        artist
            .mbid
            .clone()
            .or_else(|| {
                artist
                    .id
                    .as_ref()
                    .and_then(|id| library.mbid_of(id).cloned())
            })
            .and_then(usable)
    };
    let credited = || song.artists.iter().chain(&song.album_artists);
    credited()
        .find_map(|artist| Some((artist.name.clone(), Some(mbid_of(artist)?))))
        .or_else(|| credited().next().map(|artist| (artist.name.clone(), None)))
}

#[cfg(test)]
mod tests {
    use music_core::memory::MemoryLibrary;
    use music_core::{Artist, ArtistId};

    use super::*;

    fn credit(name: &str, id: Option<&str>, mbid: Option<&str>) -> ArtistRef {
        ArtistRef {
            id: id.map(ArtistId::from),
            name: name.into(),
            mbid: mbid.map(Mbid::new),
        }
    }

    fn song(artists: Vec<ArtistRef>, album_artists: Vec<ArtistRef>) -> Song {
        let mut song = MemoryLibrary::generate(1, 1, 1, &["Rock"]).songs.remove(0);
        song.artists = artists;
        song.album_artists = album_artists;
        song
    }

    fn library() -> LibraryArtists {
        LibraryArtists::new(&[Artist {
            id: ArtistId::from("ar1"),
            name: "Owned".into(),
            album_count: None,
            cover_art: None,
            image_url: None,
            starred: false,
            mbid: Some(Mbid::new("mbid-owned")),
        }])
    }

    #[test]
    fn seeds_from_the_playing_artist() {
        let library = library();
        let various = credit("Various Artists", None, Some(VARIOUS_ARTISTS));

        // A compilation track: its own artist, not "Various Artists".
        let track = song(
            vec![credit("Band", None, Some("mbid-band"))],
            vec![various.clone()],
        );
        assert_eq!(
            seed(&track, &library),
            Some(("Band".into(), Some(Mbid::new("mbid-band"))))
        );

        // No MBID on the credit, but the library knows the artist.
        let track = song(vec![credit("Owned", Some("ar1"), None)], vec![]);
        assert_eq!(
            seed(&track, &library),
            Some(("Owned".into(), Some(Mbid::new("mbid-owned"))))
        );

        // Nothing to look up: say whose it would have been.
        let track = song(vec![credit("Unknown", None, None)], vec![various]);
        assert_eq!(seed(&track, &library), Some(("Unknown".into(), None)));

        assert_eq!(seed(&song(vec![], vec![]), &library), None);
    }

    #[test]
    fn lists_only_artists_not_in_the_library() {
        let similar = |mbid: &str, name: &str| SimilarArtist {
            mbid: Mbid::new(mbid),
            name: name.into(),
            score: None,
        };
        let suggestions = Suggestions {
            artist: "Band".into(),
            mbid: Some(Mbid::new("mbid-band")),
            status: Status::Loaded(vec![
                similar("mbid-owned", "Owned"),
                similar("mbid-new", "New"),
                similar("mbid-other", "owned"), // the same name: in the library
            ]),
        };
        let library = library();
        let names: Vec<_> = suggestions
            .missing(&library)
            .map(|artist| artist.name.as_str())
            .collect();
        assert_eq!(names, ["New"]);
    }
}
