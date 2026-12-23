//! Search results across the library, plus artists and albums Lidarr could add.

use discovery::in_library;
use iced::widget::{Space, column, text};
use iced::{Element, Fill};
use music_core::{RemoteAlbum, RemoteArtist, SearchResults, SongId};

use crate::app::Message;
use crate::router::Page;
use crate::screens::lidarr::{self, Ctx};
use crate::theme;
use crate::widgets::{self, CARD_SIZE, album_card, artist_card, card_wrap, page_scroll, song_row};

const ARTIST_SIZE: f32 = 136.0;
/// Most provider results shown per kind.
const REMOTE_LIMIT: usize = 12;
/// Songs shown; the rest are a refinement away.
const SONGS_SHOWN: usize = 8;

#[derive(Debug, Clone, Default)]
pub struct RemoteResults {
    pub artists: Vec<RemoteArtist>,
    pub albums: Vec<RemoteAlbum>,
}

#[derive(Debug)]
pub struct State {
    pub term: String,
    pub results: Option<SearchResults>,
    pub error: Option<String>,
    /// Acquisition provider results; `None` while loading or without a provider.
    pub remote: Option<Result<RemoteResults, String>>,
    pub remote_started: bool,
}

impl State {
    pub fn new(term: String) -> Self {
        Self {
            term,
            results: None,
            error: None,
            remote: None,
            remote_started: false,
        }
    }
}

pub fn view<'a>(
    page: &'a Page,
    state: &'a State,
    ctx: &Ctx<'a>,
    playing: Option<&'a SongId>,
) -> Element<'a, Message> {
    let images = ctx.images;
    let title = widgets::heading(format!("Results for “{}”", state.term));
    let Some(results) = &state.results else {
        return match &state.error {
            Some(error) => widgets::failed(page.id, error),
            None => column![title, widgets::loading()]
                .padding(widgets::PAGE_PADDING)
                .into(),
        };
    };

    let mut content = column![title].spacing(28);
    if results.artists.is_empty() && results.albums.is_empty() && results.songs.is_empty() {
        content = content.push(text("Nothing in your library matches.").color(theme::MUTED));
    }
    if !results.songs.is_empty() {
        let mut songs = column![widgets::section_title("Songs")].spacing(2);
        for (i, song) in results.songs.iter().take(SONGS_SHOWN).enumerate() {
            songs = songs.push(song_row(
                images,
                page.id,
                i,
                song,
                playing == Some(&song.id),
                None,
            ));
        }
        content = content.push(songs);
    }
    if !results.artists.is_empty() {
        content = content.push(
            column![
                widgets::section_title("Artists"),
                card_wrap(
                    results
                        .artists
                        .iter()
                        .map(|a| artist_card(images, a, ARTIST_SIZE))
                )
            ]
            .spacing(14),
        );
    }
    if !results.albums.is_empty() {
        content = content.push(
            column![
                widgets::section_title("Albums"),
                card_wrap(
                    results
                        .albums
                        .iter()
                        .map(|a| album_card(images, a, CARD_SIZE, None))
                )
            ]
            .spacing(14),
        );
    }

    if ctx.connected {
        content = content.push(remote_section(ctx, state, results));
    }
    page_scroll(page.id, content.push(Space::new().height(24)).width(Fill))
}

fn remote_section<'a>(
    ctx: &Ctx<'a>,
    state: &'a State,
    library: &'a SearchResults,
) -> Element<'a, Message> {
    let title = widgets::section_title("Not in your library");
    let remote = match &state.remote {
        None => {
            return column![title, text("Searching Lidarr…").color(theme::MUTED)]
                .spacing(14)
                .into();
        }
        Some(Err(error)) => {
            return column![
                title,
                text(format!("Couldn't search Lidarr: {error}"))
                    .size(13)
                    .color(theme::MUTED)
            ]
            .spacing(14)
            .into();
        }
        Some(Ok(remote)) => remote,
    };
    let artists: Vec<_> = remote
        .artists
        .iter()
        .filter(|artist| !ctx.library.contains(&artist.mbid, &artist.name))
        .take(REMOTE_LIMIT)
        .map(|artist| {
            let subtitle = artist.disambiguation.clone().unwrap_or_else(|| {
                if artist.tracked.is_some() {
                    "In Lidarr".into()
                } else {
                    String::new()
                }
            });
            lidarr::remote_artist_card(
                ctx.images,
                &artist.mbid,
                &artist.name,
                subtitle,
                artist.image_url.as_deref(),
                ARTIST_SIZE,
            )
        })
        .collect();
    let albums: Vec<_> = remote
        .albums
        .iter()
        .filter(|album| !in_library(album, &library.albums))
        .take(REMOTE_LIMIT)
        .map(|album| lidarr::album_card(ctx, album, true))
        .collect();

    let mut section = column![title].spacing(14);
    if artists.is_empty() && albums.is_empty() {
        return section
            .push(text("Lidarr found nothing else.").color(theme::MUTED))
            .into();
    }
    if !artists.is_empty() {
        section = section
            .push(text("Artists").size(15).color(theme::MUTED))
            .push(card_wrap(artists));
    }
    if !albums.is_empty() {
        section = section
            .push(text("Albums").size(15).color(theme::MUTED))
            .push(card_wrap(albums));
    }
    section.into()
}
