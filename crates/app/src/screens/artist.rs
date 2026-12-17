//! Artist page: header and bio, top songs, discography grouped by release type, related artists.

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Fill};
use music_core::{
    Album, Artist, ArtistId, ArtistInfo, LibraryItemId, RemoteAlbum, SimilarArtist, Song, SongId,
};

use crate::app::{Message, PageMessage};
use crate::format;
use crate::icons::{Icon, icon};
use crate::images;
use crate::router::Page;
use crate::screens::lidarr::{self, Ctx, Section};
use crate::theme;
use crate::widgets::{self, album_card, artist_card, card_wrap, page_scroll, portrait, song_row};

const PORTRAIT_SIZE: f32 = 200.0;
const CARD_SIZE: f32 = 176.0;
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
        }
    }

    /// Recompute the missing albums once both the library and Lidarr discographies are in.
    pub fn refresh_missing(&mut self) {
        self.missing = match (self.remote.data(), &self.albums) {
            (Some(data), Some(albums)) => discovery::missing_albums(albums, &data.discography),
            _ => Vec::new(),
        };
    }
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
        let own =
            album.artists.is_empty() || album.artists.iter().any(|a| a.id.as_ref() == Some(artist));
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
        widgets::heart_button(LibraryItemId::Artist(artist.id.clone()), starred, 22.0),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let header = row![
        portrait(images, image_key, PORTRAIT_SIZE),
        column![
            text("ARTIST").size(12).color(theme::MUTED),
            text(&artist.name).size(40).font(widgets::bold()),
            text(facts.join("  ·  ")).size(15).color(theme::MUTED),
            Space::new().height(8),
            actions,
        ]
        .spacing(6),
    ]
    .spacing(28)
    .align_y(Alignment::Center);

    let mut content = column![container(header).padding([24, 0])].spacing(32);

    if let Some(bio) = state
        .info
        .as_ref()
        .and_then(|info| info.biography.as_deref())
        .filter(|bio| !bio.trim().is_empty())
    {
        let long = bio.chars().count() > BIO_PREVIEW_CHARS;
        let shown: String = if long && !state.bio_expanded {
            let cut: String = bio.chars().take(BIO_PREVIEW_CHARS).collect();
            format!("{}…", cut.trim_end())
        } else {
            bio.to_owned()
        };
        let mut about = column![
            widgets::section_title("About"),
            text(shown).size(14).color(theme::MUTED)
        ]
        .spacing(10)
        .max_width(860);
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
        content = content.push(about);
    }

    if !state.top_songs.is_empty() {
        let mut songs = column![widgets::section_title("Top songs")].spacing(2);
        for (i, song) in state.top_songs.iter().enumerate() {
            songs = songs.push(song_row(images, id, i, song, playing == Some(&song.id)));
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
                        card_wrap(
                            group
                                .into_iter()
                                .map(|album| album_card(images, album, CARD_SIZE))
                        )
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
}
