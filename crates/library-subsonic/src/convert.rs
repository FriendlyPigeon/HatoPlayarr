//! Wire types → `music_core` domain types.

use std::time::Duration;

use music_core::{
    Album, AlbumId, Artist, ArtistId, ArtistRef, CoverArtId, Genre, Mbid, Playlist, ReplayGain,
    Song, SongId,
};

use crate::native::{NdAlbum, NdGenre, NdParticipant, NdSong};
use crate::types::{AlbumId3, ArtistId3, Child, IdName, ItemGenre, WireGenre, WirePlaylist};

/// Servers send `""` for unknown strings; treat those as absent.
fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

fn mbid(value: Option<String>) -> Option<Mbid> {
    non_empty(value).map(Mbid)
}

fn year(value: Option<i32>) -> Option<i32> {
    value.filter(|y| *y > 0)
}

fn rating(value: Option<u8>) -> Option<u8> {
    value.filter(|r| *r > 0)
}

fn genre_names(genres: Vec<ItemGenre>, fallback: Option<String>) -> Vec<String> {
    let names: Vec<String> = genres
        .into_iter()
        .map(|g| g.name)
        .filter(|n| !n.is_empty())
        .collect();
    if names.is_empty() {
        non_empty(fallback).into_iter().collect()
    } else {
        names
    }
}

fn nd_genre_names(genres: Option<Vec<NdGenre>>, fallback: Option<String>) -> Vec<String> {
    genre_names(
        genres
            .unwrap_or_default()
            .into_iter()
            .map(|g| ItemGenre { name: g.name })
            .collect(),
        fallback,
    )
}

/// Split release types like "album;compilation", "Album/Live" or ["Album", "Compilation"].
pub fn release_types<I: IntoIterator<Item = String>>(raw: I) -> Vec<String> {
    let mut types = Vec::new();
    for value in raw {
        for part in value.split([';', ',', '/']) {
            let part = part.trim().to_lowercase();
            if !part.is_empty() && !types.contains(&part) {
                types.push(part);
            }
        }
    }
    types
}

fn artist_refs(
    list: Vec<IdName>,
    fallback_name: Option<String>,
    fallback_id: Option<String>,
) -> Vec<ArtistRef> {
    if list.is_empty() {
        return non_empty(fallback_name)
            .map(|name| ArtistRef {
                id: non_empty(fallback_id).map(ArtistId),
                name,
                mbid: None,
            })
            .into_iter()
            .collect();
    }
    list.into_iter()
        .map(|a| ArtistRef {
            id: non_empty(a.id).map(ArtistId),
            name: a.name,
            mbid: mbid(a.music_brainz_id),
        })
        .collect()
}

pub fn artist(a: ArtistId3) -> Artist {
    Artist {
        id: ArtistId(a.id),
        name: a.name,
        album_count: a.album_count,
        cover_art: non_empty(a.cover_art).map(CoverArtId),
        image_url: non_empty(a.artist_image_url),
        starred: a.starred.is_some(),
        mbid: mbid(a.music_brainz_id),
    }
}

pub fn album(a: AlbumId3) -> Album {
    let mut types = release_types(a.release_types);
    if a.is_compilation == Some(true) && !types.iter().any(|t| t == "compilation") {
        types.push("compilation".into());
    }
    Album {
        id: AlbumId(a.id),
        name: a.name,
        artists: artist_refs(a.artists, a.artist, a.artist_id),
        year: year(a.year),
        genres: genre_names(a.genres, a.genre),
        song_count: a.song_count,
        duration: a.duration.map(Duration::from_secs),
        cover_art: non_empty(a.cover_art).map(CoverArtId),
        starred: a.starred.is_some(),
        rating: rating(a.user_rating),
        play_count: a.play_count,
        release_types: types,
        // The Subsonic API only has the release MBID, not the release group.
        mbid: None,
        release_mbid: mbid(a.music_brainz_id),
    }
}

pub fn song(c: Child) -> Song {
    let artists = artist_refs(c.artists, c.artist.clone(), c.artist_id.clone());
    let album_artists = if c.album_artists.is_empty() {
        non_empty(c.display_album_artist)
            .map(|name| {
                vec![ArtistRef {
                    id: None,
                    name,
                    mbid: None,
                }]
            })
            .unwrap_or_default()
    } else {
        artist_refs(c.album_artists, None, None)
    };
    Song {
        id: SongId(c.id),
        title: c.title,
        album: non_empty(c.album),
        album_id: non_empty(c.album_id).map(AlbumId),
        artists,
        album_artists,
        duration: c.duration.map(Duration::from_secs),
        track: c.track,
        disc: c.disc_number,
        year: year(c.year),
        genres: genre_names(c.genres, c.genre),
        cover_art: non_empty(c.cover_art).map(CoverArtId),
        replay_gain: c.replay_gain.map(|rg| ReplayGain {
            track_gain_db: rg.track_gain,
            album_gain_db: rg.album_gain,
            track_peak: rg.track_peak,
            album_peak: rg.album_peak,
        }),
        bitrate_kbps: c.bit_rate,
        suffix: non_empty(c.suffix),
        starred: c.starred.is_some(),
        rating: rating(c.user_rating),
        play_count: c.play_count,
        mbid: mbid(c.music_brainz_id),
    }
}

pub fn genre(g: WireGenre) -> Genre {
    Genre {
        name: g.value,
        song_count: g.song_count,
        album_count: g.album_count,
    }
}

/// `user` is who is logged in: only their own playlists can be changed.
pub fn playlist(p: WirePlaylist, user: &str) -> Playlist {
    let editable = p.readonly != Some(true) && p.owner.as_deref() == Some(user);
    Playlist {
        editable,
        id: p.id.into(),
        name: p.name,
        comment: non_empty(p.comment),
        owner: non_empty(p.owner),
        public: p.public.unwrap_or(false),
        song_count: p.song_count.unwrap_or(0),
        duration: p.duration.map(Duration::from_secs),
        cover_art: non_empty(p.cover_art).map(CoverArtId),
    }
}

fn participants(
    map: &Option<std::collections::HashMap<String, Vec<NdParticipant>>>,
    role: &str,
) -> Vec<ArtistRef> {
    map.as_ref()
        .and_then(|m| m.get(role))
        .map(|list| {
            list.iter()
                .map(|p| ArtistRef {
                    id: non_empty(Some(p.id.clone())).map(ArtistId),
                    name: p.name.clone(),
                    mbid: None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn single_ref(name: Option<String>, id: Option<String>, mbz: Option<String>) -> Vec<ArtistRef> {
    non_empty(name)
        .map(|name| ArtistRef {
            id: non_empty(id).map(ArtistId),
            name,
            mbid: mbid(mbz),
        })
        .into_iter()
        .collect()
}

pub fn nd_album(a: NdAlbum) -> Album {
    let mut artists = participants(&a.participants, "albumartist");
    if artists.is_empty() {
        artists = single_ref(
            a.album_artist.clone(),
            a.album_artist_id.clone(),
            a.mbz_album_artist_id.clone(),
        );
    } else if artists.len() == 1 {
        // Participants carry no MBIDs; the single album artist's is on the album.
        artists[0].mbid = mbid(a.mbz_album_artist_id.clone());
    }
    let mut types = release_types(a.mbz_album_type);
    if a.compilation == Some(true) && !types.iter().any(|t| t == "compilation") {
        types.push("compilation".into());
    }
    Album {
        // Navidrome serves cover art for a bare album ID.
        cover_art: Some(CoverArtId(a.id.clone())),
        id: AlbumId(a.id),
        name: a.name,
        artists,
        year: year(a.max_original_year).or(year(a.max_year)),
        genres: nd_genre_names(a.genres, a.genre),
        song_count: a.song_count,
        duration: a.duration.map(Duration::from_secs_f64),
        starred: a.starred.unwrap_or(false),
        rating: rating(a.rating),
        play_count: a.play_count,
        release_types: types,
        mbid: mbid(a.mbz_release_group_id),
        release_mbid: mbid(a.mbz_album_id),
    }
}

pub fn nd_song(s: NdSong) -> Song {
    let mut artists = participants(&s.participants, "artist");
    if artists.is_empty() {
        artists = single_ref(
            s.artist.clone(),
            s.artist_id.clone(),
            s.mbz_artist_id.clone(),
        );
    }
    let mut album_artists = participants(&s.participants, "albumartist");
    if album_artists.is_empty() {
        album_artists = single_ref(
            s.album_artist.clone(),
            s.album_artist_id.clone(),
            s.mbz_album_artist_id.clone(),
        );
    }
    let has_gain = s.rg_track_gain.is_some() || s.rg_album_gain.is_some();
    Song {
        cover_art: if s.has_cover_art == Some(true) {
            Some(CoverArtId(s.id.clone()))
        } else {
            non_empty(s.album_id.clone()).map(CoverArtId)
        },
        id: SongId(s.id),
        title: s.title,
        album: non_empty(s.album),
        album_id: non_empty(s.album_id).map(AlbumId),
        artists,
        album_artists,
        duration: s.duration.map(Duration::from_secs_f64),
        track: s.track_number.filter(|t| *t > 0),
        disc: s.disc_number.filter(|d| *d > 0),
        year: year(s.year),
        genres: nd_genre_names(s.genres, s.genre),
        replay_gain: has_gain.then_some(ReplayGain {
            track_gain_db: s.rg_track_gain,
            album_gain_db: s.rg_album_gain,
            track_peak: s.rg_track_peak,
            album_peak: s.rg_album_peak,
        }),
        bitrate_kbps: s.bit_rate,
        suffix: non_empty(s.suffix),
        starred: s.starred.unwrap_or(false),
        rating: rating(s.rating),
        play_count: s.play_count,
        mbid: mbid(s.mbz_recording_id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_release_types() {
        assert_eq!(
            release_types(["Album/Live".to_owned(), "album;compilation".to_owned()]),
            vec!["album", "live", "compilation"]
        );
    }
}
