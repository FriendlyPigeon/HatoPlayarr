//! Artist page for someone in the library: header with genres and (from ListenBrainz) who they
//! are, bio and links, top songs, discography grouped by release type, related artists.

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Fill};
use music_core::{
    Album, Artist, ArtistId, ArtistInfo, LibraryItemId, Mbid, RemoteAlbum, SimilarArtist, Song,
    SongId,
};

use crate::app::{Message, PageMessage};
use crate::format;
use crate::icons::{Icon, icon};
use crate::images;
use crate::menu::Target;
use crate::router::Page;
use crate::screens::genres;
use crate::screens::lidarr::{self, Ctx, Section};
use crate::screens::profile::{self, Profile};
use crate::suggestions;
use crate::theme;
use crate::widgets::{
    self, CARD_SIZE, Place, album_card, artist_card, card_wrap, page_scroll, portrait, song_row,
};

const BIO_PREVIEW_CHARS: usize = 360;
pub const TOP_SONGS: u32 = 10;

#[derive(Debug)]
pub struct State {
    pub id: ArtistId,
    pub artist: Option<Artist>,
    pub albums: Option<Vec<Album>>,
    pub info: Option<ArtistInfo>,
    pub top_songs: Vec<Song>,
    pub error: Option<String>,
    pub bio_expanded: bool,
    /// What Lidarr knows about this artist.
    pub remote: Section,
    /// Lidarr albums the library doesn't have (from `remote` and `albums`).
    pub missing: Vec<RemoteAlbum>,
    /// Similar artists from the similarity provider (filtered against the library in view).
    pub similar: Option<Vec<SimilarArtist>>,
    /// The artist-profile provider's view of the artist.
    pub profile: Profile,
    /// The MusicBrainz ID Lidarr found by name, when the library has none.
    pub found_mbid: Option<Mbid>,
}

impl State {
    pub fn new(id: ArtistId) -> Self {
        Self {
            id,
            artist: None,
            albums: None,
            info: None,
            top_songs: Vec::new(),
            error: None,
            bio_expanded: false,
            remote: Section::Idle,
            missing: Vec::new(),
            similar: None,
            profile: Profile::Idle,
            found_mbid: None,
        }
    }

    /// The artist's MusicBrainz ID: the library's, else the server's artist info, else the one
    /// Lidarr found by name.
    pub fn known_mbid(&self) -> Option<Mbid> {
        let library = self.artist.as_ref().and_then(|artist| artist.mbid.clone());
        let info = self.info.as_ref().and_then(|info| info.mbid.clone());
        library
            .or(info)
            .or_else(|| self.found_mbid.clone())
            .and_then(suggestions::usable)
    }

    /// Recompute the missing albums once both the library and Lidarr discographies are in.
    pub fn refresh_missing(&mut self) {
        self.missing = match (self.remote.data(), &self.albums) {
            (Some(data), Some(albums)) => discovery::missing_albums(albums, &data.discography),
            _ => Vec::new(),
        };
    }
}

/// Whether an album is the artist's own, not one they're only a guest on.
fn is_own(artist: &ArtistId, album: &Album) -> bool {
    album.artists.is_empty() || album.artists.iter().any(|a| a.id.as_ref() == Some(artist))
}

/// The genres tagged on the artist's own albums, most common first.
fn tag_genres(artist: &ArtistId, albums: &[Album]) -> Vec<String> {
    // By lowercase name, keeping the spelling first seen.
    let mut counted: Vec<(String, String, usize)> = Vec::new();
    for genre in albums
        .iter()
        .filter(|album| is_own(artist, album))
        .flat_map(|album| &album.genres)
    {
        let name = genre.trim();
        if name.is_empty() {
            continue;
        }
        let key = name.to_lowercase();
        match counted.iter_mut().find(|(known, _, _)| *known == key) {
            Some((_, _, count)) => *count += 1,
            None => counted.push((key, name.to_owned(), 1)),
        }
    }
    counted.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    counted.into_iter().map(|(_, name, _)| name).collect()
}

/// Discography sections in display order. Albums where this artist is only a guest go last.
fn group_albums<'a>(artist: &ArtistId, albums: &'a [Album]) -> Vec<(&'static str, Vec<&'a Album>)> {
    let mut groups: Vec<(&'static str, Vec<&'a Album>)> = [
        "Albums",
        "EPs",
        "Singles",
        "Live",
        "Compilations",
        "Other releases",
        "Appears on",
    ]
    .into_iter()
    .map(|title| (title, Vec::new()))
    .collect();
    for album in albums {
        let own = is_own(artist, album);
        let types: Vec<&str> = album.release_types.iter().map(String::as_str).collect();
        let index = if !own {
            6
        } else if types.contains(&"compilation") {
            4
        } else if types.contains(&"live") {
            3
        } else {
            match types.first().copied() {
                None | Some("album") => 0,
                Some("ep") => 1,
                Some("single") => 2,
                Some(_) => 5,
            }
        };
        groups[index].1.push(album);
    }
    for (_, albums) in &mut groups {
        albums.sort_by(|a, b| b.year.cmp(&a.year).then_with(|| a.name.cmp(&b.name)));
    }
    groups.retain(|(_, albums)| !albums.is_empty());
    groups
}

pub fn view<'a>(
    page: &'a Page,
    state: &'a State,
    ctx: &Ctx<'a>,
    playing: Option<&'a SongId>,
    web_url: Option<String>,
    starred: bool,
) -> Element<'a, Message> {
    let images = ctx.images;
    let Some(artist) = &state.artist else {
        return match &state.error {
            Some(error) => widgets::failed(page.id, error),
            None => widgets::loading(),
        };
    };
    let id = page.id;

    let mut facts = Vec::new();
    if let Some(albums) = &state.albums {
        facts.push(format::count(albums.len() as u64, "release", "releases"));
    } else if let Some(count) = artist.album_count {
        facts.push(format::count(count, "album", "albums"));
    }
    let image_key = widgets::artist_image_key(artist, images::LARGE).or_else(|| {
        state
            .info
            .as_ref()
            .and_then(|info| info.image_url.as_deref())
            .map(|url| images::ImageKey::url(url, images::LARGE))
    });

    let actions = row![
        button(icon(Icon::Play, 26.0))
            .padding(14)
            .style(theme::primary_round)
            .on_press(Message::Page(
                id,
                PageMessage::PlayArtist { shuffle: false }
            )),
        widgets::pill_button(
            Icon::Shuffle,
            "Shuffle",
            Some(Message::Page(id, PageMessage::PlayArtist { shuffle: true }))
        ),
        widgets::with_tip(
            widgets::pill_button(
                Icon::Radio,
                "Radio",
                Some(Message::StartArtistRadio(
                    artist.id.clone(),
                    artist.name.clone()
                ))
            ),
            "Songs by them and similar artists, from your library"
        ),
        widgets::heart_button(LibraryItemId::Artist(artist.id.clone()), starred, 22.0),
    ]
    .push(lidarr::artist_button(ctx, &state.remote))
    .spacing(12)
    .align_y(Alignment::Center)
    .wrap();

    let profile = state.profile.get();
    let mut details = column![
        widgets::kind_row("ARTIST", Some(Place::Library), None),
        text(&artist.name).size(40).font(widgets::bold()),
        text(facts.join("  ·  ")).size(15).color(theme::MUTED),
    ]
    .spacing(6);
    if let Some(facts) = profile
        .map(profile::facts)
        .filter(|facts| !facts.is_empty())
    {
        details = details.push(text(facts).size(14).color(theme::MUTED));
    }
    // Your own tags first; ListenBrainz's only when there are none.
    let genres = state
        .albums
        .as_deref()
        .map(|albums| tag_genres(&state.id, albums))
        .filter(|genres| !genres.is_empty());
    match (&genres, profile) {
        (Some(genres), _) => details = details.push(genres::links(genres)),
        (None, Some(profile)) if !profile.genres.is_empty() => {
            details = details.push(profile::genre_badges(&profile.genres));
        }
        _ => {}
    }
    let header = row![
        widgets::enlargeable(
            images,
            image_key.as_ref(),
            portrait(images, image_key.clone(), widgets::PORTRAIT_SIZE),
            Some(Target::Artist(artist.clone())),
        ),
        details.push(Space::new().height(8)).push(actions),
    ]
    .spacing(28)
    .align_y(Alignment::Center);

    let mut content = column![container(header).padding([24, 0])].spacing(32);
    content = content.push(lidarr::neglected_note(ctx, &state.remote));

    let bio = state
        .info
        .as_ref()
        .and_then(|info| info.biography.as_deref())
        .filter(|bio| !bio.trim().is_empty());
    let lastfm = state
        .info
        .as_ref()
        .and_then(|info| info.external_url.as_deref());
    let mbid = state.known_mbid();
    let links = profile::links(profile, mbid.as_ref(), lastfm);
    if bio.is_some() || !links.is_empty() {
        let mut about = column![widgets::section_title("About")]
            .spacing(10)
            .max_width(860);
        let long = bio.is_some_and(|bio| bio.chars().count() > BIO_PREVIEW_CHARS);
        if let Some(bio) = bio {
            let shown: String = if long && !state.bio_expanded {
                let cut: String = bio.chars().take(BIO_PREVIEW_CHARS).collect();
                format!("{}…", cut.trim_end())
            } else {
                bio.to_owned()
            };
            about = about.push(text(shown).size(14).color(theme::MUTED));
        }
        if long {
            about = about.push(
                button(
                    text(if state.bio_expanded {
                        "Show less"
                    } else {
                        "Read more"
                    })
                    .size(13),
                )
                .padding(0)
                .style(theme::link)
                .on_press(Message::Page(id, PageMessage::ToggleBio)),
            );
        }
        if !links.is_empty() {
            about = about.push(profile::links_row(links));
        }
        content = content.push(about);
    }

    if !state.top_songs.is_empty() {
        let mut songs = column![widgets::section_title("Top songs")].spacing(2);
        for (i, song) in state.top_songs.iter().enumerate() {
            songs = songs.push(song_row(
                images,
                id,
                i,
                song,
                playing == Some(&song.id),
                Some(&state.id),
            ));
        }
        content = content.push(songs);
    }

    match &state.albums {
        None => content = content.push(text("Loading discography…").color(theme::MUTED)),
        Some(albums) => {
            for (title, group) in group_albums(&state.id, albums) {
                content = content.push(
                    column![
                        widgets::section_title(title),
                        card_wrap(group.into_iter().map(|album| album_card(
                            images,
                            album,
                            CARD_SIZE,
                            Some(&state.id)
                        )))
                    ]
                    .spacing(14),
                );
            }
        }
    }

    if let Some(missing) = lidarr::missing_section(ctx, &state.remote, &state.missing, web_url) {
        content = content.push(missing);
    }

    if let Some(info) = &state.info
        && !info.similar.is_empty()
    {
        content = content.push(
            column![
                widgets::section_title("Related artists in your library"),
                card_wrap(info.similar.iter().take(12).map(|artist| artist_card(
                    images,
                    artist,
                    CARD_SIZE * 0.8
                )))
            ]
            .spacing(14),
        );
    }

    if let Some(similar) = state.similar.as_deref().and_then(|similar| {
        lidarr::similar_section(ctx, "Similar artists you don't have", similar, 12)
    }) {
        content = content.push(similar);
    }

    page_scroll(page.id, content.push(Space::new().height(24)).width(Fill))
}

#[cfg(test)]
mod tests {
    use super::*;
    use music_core::{AlbumId, ArtistRef};

    fn album(name: &str, types: &[&str], artist: &str, year: i32) -> Album {
        Album {
            id: AlbumId::new(name),
            name: name.into(),
            artists: vec![ArtistRef {
                id: Some(ArtistId::new(artist)),
                name: artist.into(),
                mbid: None,
            }],
            year: Some(year),
            genres: Vec::new(),
            song_count: None,
            duration: None,
            cover_art: None,
            starred: false,
            rating: None,
            play_count: None,
            release_types: types.iter().map(|t| t.to_string()).collect(),
            mbid: None,
            release_mbid: None,
        }
    }

    #[test]
    fn discography_groups() {
        let me = ArtistId::new("me");
        let albums = vec![
            album("Old LP", &["album"], "me", 2001),
            album("New LP", &["album"], "me", 2020),
            album("Untyped", &[], "me", 2010),
            album("Some EP", &["ep"], "me", 2015),
            album("Hits", &["album", "compilation"], "me", 2018),
            album("Live at X", &["album", "live"], "me", 2019),
            album("Guest spot", &["album"], "someone else", 2017),
        ];
        let groups = group_albums(&me, &albums);
        let titles: Vec<_> = groups.iter().map(|(t, _)| *t).collect();
        assert_eq!(
            titles,
            ["Albums", "EPs", "Live", "Compilations", "Appears on"]
        );
        let lps: Vec<_> = groups[0].1.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(lps, ["New LP", "Untyped", "Old LP"], "newest first");
    }

    #[test]
    fn genres_come_from_the_artists_own_albums() {
        let me = ArtistId::new("me");
        let tagged = |name: &str, artist: &str, genres: &[&str]| Album {
            genres: genres.iter().map(|g| g.to_string()).collect(),
            ..album(name, &["album"], artist, 2000)
        };
        let albums = vec![
            tagged("One", "me", &["Shoegaze", "Dream Pop"]),
            tagged("Two", "me", &["dream pop", " "]),
            tagged("Three", "me", &["Ambient"]),
            tagged("Guest spot", "someone else", &["Techno", "Techno"]),
        ];
        assert_eq!(
            tag_genres(&me, &albums),
            ["Dream Pop", "Ambient", "Shoegaze"]
        );
        assert!(tag_genres(&me, &[]).is_empty());
    }
}
