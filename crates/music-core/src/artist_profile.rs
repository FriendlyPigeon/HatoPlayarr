//! The artist-profile slot: what a metadata service knows about an artist (genres, origin, links,
//! releases and their songs), for deciding whether to get their music.

use async_trait::async_trait;

use crate::acquisition::{RemoteAlbum, RemoteTrack};
use crate::error::Result;
use crate::ids::Mbid;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ArtistProfile {
    pub name: String,
    /// MusicBrainz artist type: "Group", "Person", "Orchestra", "Choir", ...
    pub kind: Option<String>,
    /// Where they're from, usually a country.
    pub area: Option<String>,
    /// For a person, birth and death; for a group, formed and disbanded.
    pub begin_year: Option<i32>,
    pub end_year: Option<i32>,
    /// Most voted first.
    pub genres: Vec<String>,
    pub links: Vec<ArtistLink>,
    /// Release groups, newest first, as [`AlbumAcquisitionState::NotTracked`] albums.
    ///
    /// [`AlbumAcquisitionState::NotTracked`]: crate::AlbumAcquisitionState::NotTracked
    pub releases: Vec<RemoteAlbum>,
    /// How many people have listened to them, when known.
    pub listeners: Option<u64>,
}

/// A page about the artist elsewhere: their website, Bandcamp, a streaming service.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtistLink {
    pub label: String,
    pub url: String,
}

#[async_trait]
pub trait ArtistProfileProvider: Send + Sync + 'static {
    fn name(&self) -> &str;

    /// `None` when the provider doesn't know the artist.
    async fn artist_profile(&self, artist_mbid: &Mbid) -> Result<Option<ArtistProfile>>;

    /// The songs on one of the artist's releases, in order. Empty when the provider doesn't
    /// know them.
    async fn album_tracks(&self, album_mbid: &Mbid) -> Result<Vec<RemoteTrack>>;
}
