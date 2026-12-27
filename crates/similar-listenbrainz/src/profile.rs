//! [`ArtistProfileProvider`] using ListenBrainz's metadata and popularity APIs (no account or key
//! needed; only the artist's MBID is sent). One request gives the artist's type, area, years,
//! genre tags, links and every release group; a second gives the listener count. An album's songs
//! are a request of their own. Results are cached for a day.

use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use music_core::{
    AlbumAcquisitionState, ArtistLink, ArtistProfile, ArtistProfileProvider, Mbid, ProviderError,
    RemoteAlbum, RemoteTrack, Result,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::cache::Cache;
use crate::http_client;

pub const DEFAULT_API_URL: &str = "https://api.listenbrainz.org/1/";
const COVER_ART: &str = "https://coverartarchive.org/release";
const CACHE_MAX: usize = 100;

/// Relationship types worth a link, in the order they're shown.
const LINK_ORDER: [&str; 7] = [
    "official homepage",
    "bandcamp",
    "soundcloud",
    "youtube",
    "youtube music",
    "streaming",
    "free streaming",
];

#[derive(Debug, Deserialize)]
struct WireArtist {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    area: Option<String>,
    #[serde(default)]
    begin_year: Option<i32>,
    #[serde(default)]
    end_year: Option<i32>,
    #[serde(default)]
    rels: HashMap<String, String>,
    #[serde(default)]
    tag: Option<WireTags>,
    #[serde(default)]
    release_group: Vec<WireReleaseGroup>,
}

#[derive(Debug, Default, Deserialize)]
struct WireTags {
    #[serde(default)]
    artist: Vec<WireTag>,
}

#[derive(Debug, Deserialize)]
struct WireTag {
    #[serde(default)]
    tag: String,
    #[serde(default)]
    count: i64,
    /// Set when the tag is one of MusicBrainz's genres.
    #[serde(default)]
    genre_mbid: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireReleaseGroup {
    #[serde(default)]
    mbid: String,
    #[serde(default)]
    name: String,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    secondary_types: Vec<String>,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    caa_id: Option<u64>,
    #[serde(default)]
    caa_release_mbid: Option<String>,
    #[serde(default)]
    artist_credit_name: Option<String>,
}

/// What's asked for about a release group: the songs of its main release, by disc.
#[derive(Debug, Default, Deserialize)]
struct WireAlbum {
    #[serde(default)]
    recording: Option<WireRecordings>,
}

#[derive(Debug, Default, Deserialize)]
struct WireRecordings {
    #[serde(default)]
    mediums: Option<Vec<WireMedium>>,
}

#[derive(Debug, Deserialize)]
struct WireMedium {
    #[serde(default)]
    position: Option<u32>,
    #[serde(default)]
    tracks: Option<Vec<WireTrack>>,
}

#[derive(Debug, Deserialize)]
struct WireTrack {
    #[serde(default)]
    name: String,
    #[serde(default)]
    position: Option<u32>,
    /// Milliseconds.
    #[serde(default)]
    length: Option<u64>,
}

#[derive(Serialize)]
struct PopularityQuery<'a> {
    artist_mbids: [&'a str; 1],
}

#[derive(Debug, Deserialize)]
struct WirePopularity {
    #[serde(default)]
    total_user_count: Option<u64>,
}

pub struct ListenBrainzProfiles {
    http: reqwest::Client,
    api: Url,
    profiles: Cache<Option<ArtistProfile>>,
    songs: Cache<Vec<RemoteTrack>>,
}

impl ListenBrainzProfiles {
    pub fn new() -> Self {
        Self::with_url(DEFAULT_API_URL.parse().expect("valid URL"))
    }

    /// `api` is the API root (ending in `/1/`), for tests or a mirror.
    pub fn with_url(mut api: Url) -> Self {
        if !api.path().ends_with('/') {
            api.set_path(&format!("{}/", api.path()));
        }
        Self {
            http: http_client(),
            api,
            profiles: Cache::new(CACHE_MAX),
            songs: Cache::new(CACHE_MAX),
        }
    }

    fn endpoint(&self, path: &str) -> Result<Url> {
        self.api
            .join(path)
            .map_err(|e| ProviderError::Decode(e.to_string()))
    }

    async fn read<T: DeserializeOwned>(response: reqwest::Response) -> Result<T> {
        let status = response.status();
        if !status.is_success() {
            return Err(ProviderError::Server {
                code: i64::from(status.as_u16()),
                message: format!("ListenBrainz answered {status}"),
            });
        }
        response
            .json()
            .await
            .map_err(|e| ProviderError::Decode(e.to_string()))
    }

    async fn metadata(&self, mbid: &Mbid) -> Result<Option<WireArtist>> {
        let response = self
            .http
            .get(self.endpoint("metadata/artist/")?)
            .query(&[
                ("artist_mbids", mbid.as_str()),
                ("inc", "tag release_group"),
            ])
            .send()
            .await
            .map_err(|e| ProviderError::Network(e.to_string()))?;
        let artists: Vec<WireArtist> = Self::read(response).await?;
        Ok(artists.into_iter().next())
    }

    async fn listeners(&self, mbid: &Mbid) -> Result<Option<u64>> {
        let response = self
            .http
            .post(self.endpoint("popularity/artist")?)
            .json(&PopularityQuery {
                artist_mbids: [mbid.as_str()],
            })
            .send()
            .await
            .map_err(|e| ProviderError::Network(e.to_string()))?;
        let counts: Vec<Option<WirePopularity>> = Self::read(response).await?;
        Ok(counts
            .into_iter()
            .next()
            .flatten()
            .and_then(|count| count.total_user_count))
    }

    async fn fetch(&self, mbid: &Mbid) -> Result<Option<ArtistProfile>> {
        let (metadata, listeners) = futures::join!(self.metadata(mbid), self.listeners(mbid));
        let Some(artist) = metadata? else {
            return Ok(None);
        };
        // The count is a nice-to-have; don't lose the page over it.
        let listeners = listeners
            .inspect_err(|error| tracing::debug!(%error, "ListenBrainz listener count"))
            .ok()
            .flatten();
        Ok(Some(convert(artist, mbid, listeners)))
    }
}

impl Default for ListenBrainzProfiles {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl ArtistProfileProvider for ListenBrainzProfiles {
    fn name(&self) -> &str {
        "ListenBrainz"
    }

    async fn artist_profile(&self, artist: &Mbid) -> Result<Option<ArtistProfile>> {
        if let Some(info) = self.profiles.get(artist) {
            return Ok(info);
        }
        let info = self.fetch(artist).await?;
        self.profiles.store(artist, info.clone());
        Ok(info)
    }

    async fn album_tracks(&self, album: &Mbid) -> Result<Vec<RemoteTrack>> {
        if let Some(songs) = self.songs.get(album) {
            return Ok(songs);
        }
        let response = self
            .http
            .get(self.endpoint("metadata/release_group/")?)
            // Allowed by the server for release groups, though its documentation leaves it out.
            .query(&[
                ("release_group_mbids", album.as_str()),
                ("inc", "recording"),
            ])
            .send()
            .await
            .map_err(|e| ProviderError::Network(e.to_string()))?;
        // By MBID; an album it doesn't know is left out.
        let mut albums: HashMap<String, WireAlbum> = Self::read(response).await?;
        let songs = songs(albums.remove(album.as_str()).unwrap_or_default());
        self.songs.store(album, songs.clone());
        Ok(songs)
    }
}

/// An album's songs in order.
fn songs(album: WireAlbum) -> Vec<RemoteTrack> {
    let mut discs = album
        .recording
        .and_then(|recording| recording.mediums)
        .unwrap_or_default();
    discs.sort_by_key(|disc| disc.position);
    let mut songs = Vec::new();
    for disc in discs {
        let mut tracks = disc.tracks.unwrap_or_default();
        tracks.sort_by_key(|track| track.position);
        songs.extend(tracks.into_iter().map(|track| {
            RemoteTrack {
                title: track.name,
                disc: disc.position,
                track_number: track.position.map(|position| position.to_string()),
                duration: track
                    .length
                    .filter(|length| *length > 0)
                    .map(Duration::from_millis),
                has_file: false,
            }
        }));
    }
    songs
}

fn convert(artist: WireArtist, mbid: &Mbid, listeners: Option<u64>) -> ArtistProfile {
    let mut dated: Vec<(Option<String>, RemoteAlbum)> = artist
        .release_group
        .into_iter()
        .filter_map(|group| {
            let date = non_empty(group.date.clone());
            release(group, &artist.name, mbid).map(|album| (date, album))
        })
        .collect();
    // Newest first; ISO dates sort as text, and undated ones (None) go last.
    dated.sort_by(|a, b| b.0.cmp(&a.0));
    let releases = dated.into_iter().map(|(_, album)| album).collect();
    ArtistProfile {
        name: artist.name,
        kind: non_empty(artist.kind),
        area: non_empty(artist.area),
        begin_year: artist.begin_year,
        end_year: artist.end_year,
        genres: genres(artist.tag.unwrap_or_default().artist),
        links: links(&artist.rels),
        releases,
        listeners,
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

/// Tags that are MusicBrainz genres and have more up-votes than down-votes, most voted first.
fn genres(tags: Vec<WireTag>) -> Vec<String> {
    let mut genres: Vec<WireTag> = tags
        .into_iter()
        .filter(|tag| {
            tag.count > 0
                && !tag.tag.trim().is_empty()
                && tag.genre_mbid.as_deref().is_some_and(|id| !id.is_empty())
        })
        .collect();
    genres.sort_by_key(|tag| std::cmp::Reverse(tag.count));
    let mut names: Vec<String> = Vec::new();
    for tag in genres {
        if !names.iter().any(|name| name.eq_ignore_ascii_case(&tag.tag)) {
            names.push(tag.tag);
        }
    }
    names
}

fn links(rels: &HashMap<String, String>) -> Vec<ArtistLink> {
    let mut links: Vec<ArtistLink> = Vec::new();
    for relation in LINK_ORDER {
        let Some(url) = rels.get(relation) else {
            continue;
        };
        // Links are opened in the browser: web pages only.
        let Ok(parsed) = Url::parse(url) else {
            continue;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            continue;
        }
        let host = parsed.host_str().unwrap_or_default();
        let label = match relation {
            "official homepage" => "Website".to_owned(),
            _ => match service(host) {
                Some(name) => name.to_owned(),
                None => host.trim_start_matches("www.").to_owned(),
            },
        };
        if !label.is_empty() && !links.iter().any(|link| link.label == label) {
            links.push(ArtistLink {
                label,
                url: url.clone(),
            });
        }
    }
    links
}

/// Friendly names for the music sites MusicBrainz links to most.
fn service(host: &str) -> Option<&'static str> {
    const SERVICES: [(&str, &str); 11] = [
        ("bandcamp.com", "Bandcamp"),
        ("soundcloud.com", "SoundCloud"),
        ("youtube.com", "YouTube"),
        ("spotify.com", "Spotify"),
        ("deezer.com", "Deezer"),
        ("tidal.com", "Tidal"),
        ("music.apple.com", "Apple Music"),
        ("qobuz.com", "Qobuz"),
        ("audiomack.com", "Audiomack"),
        ("napster.com", "Napster"),
        ("pandora.com", "Pandora"),
    ];
    SERVICES
        .iter()
        .find(|(domain, _)| host == *domain || host.ends_with(&format!(".{domain}")))
        .map(|(_, name)| *name)
}

fn release(group: WireReleaseGroup, artist: &str, mbid: &Mbid) -> Option<RemoteAlbum> {
    if group.mbid.is_empty() || group.name.trim().is_empty() {
        return None;
    }
    let cover_url = match (group.caa_release_mbid.as_deref(), group.caa_id) {
        (Some(release), Some(image)) if !release.is_empty() => {
            Some(format!("{COVER_ART}/{release}/{image}-500.jpg"))
        }
        _ => None,
    };
    Some(RemoteAlbum {
        provider_id: None,
        mbid: Mbid::new(group.mbid),
        title: group.name,
        artist_name: non_empty(group.artist_credit_name).unwrap_or_else(|| artist.to_owned()),
        artist_mbid: Some(mbid.clone()),
        year: group
            .date
            .as_deref()
            .and_then(|date| date.get(..4))
            .and_then(|year| year.parse().ok()),
        release_date: group.date.filter(|date| date.len() == 10),
        release_type: non_empty(group.kind)
            .map(|kind| kind.to_lowercase())
            .unwrap_or_else(|| "other".to_owned()),
        secondary_types: group
            .secondary_types
            .into_iter()
            .map(|kind| kind.to_lowercase())
            .collect(),
        cover_url,
        track_count: None,
        state: AlbumAcquisitionState::NotTracked,
        monitored: false,
        last_search: None,
    })
}
