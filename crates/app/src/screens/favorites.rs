//! Everything with a heart: favorite albums and artists in rows that scroll sideways, then the
//! songs (a windowed list, since there can be thousands).

use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Element, Fill};
use music_core::{LibraryItemId, SearchResults, Song, SongId};

use crate::app::{Message, PageMessage};
use crate::format;
use crate::icons::Icon;
use crate::images::Images;
use crate::router::Page;
use crate::theme;
use crate::widgets::{
    self, CARD_SIZE, CARD_TEXT_HEIGHT, SONG_ROW_HEIGHT, album_card, artist_card, carousel,
    song_row, virtual_list_with_header,
};

/// A section's title, with room around it.
const TITLE_HEIGHT: f32 = 48.0;
/// A row of cards and its scrollbar, with room below.
const CARDS_HEIGHT: f32 = CARD_SIZE + CARD_TEXT_HEIGHT + 28.0;

#[derive(Debug, Default)]
pub struct State {
    pub found: Option<SearchResults>,
    pub error: Option<String>,
    /// Hearts changed since this was loaded.
    pub stale: bool,
}

impl State {
    pub fn loaded(&mut self, result: Result<SearchResults, String>) {
        match result {
            Ok(found) => {
                self.found = Some(found);
                self.error = None;
            }
            // A refresh that failed keeps showing what was there.
            Err(error) if self.found.is_none() => self.error = Some(error),
            Err(error) => {
                tracing::warn!(%error, "couldn't refresh the favorites");
                self.stale = true;
            }
        }
    }

    pub fn songs(&self) -> &[Song] {
        self.found.as_ref().map_or(&[], |found| &found.songs)
    }

    /// Keep only what `starred` says still has its heart.
    pub fn retain(&mut self, starred: impl Fn(&LibraryItemId) -> bool) {
        if let Some(found) = &mut self.found {
            found
                .songs
                .retain(|song| starred(&LibraryItemId::Song(song.id.clone())));
            found
                .albums
                .retain(|album| starred(&LibraryItemId::Album(album.id.clone())));
            found
                .artists
                .retain(|artist| starred(&LibraryItemId::Artist(artist.id.clone())));
        }
    }
}

pub fn view<'a>(
    page: &'a Page,
    state: &'a State,
    images: &'a Images,
    playing: Option<&'a SongId>,
) -> Element<'a, Message> {
    let id = page.id;
    let header = row![
        widgets::heading("Favorites"),
        text(state.found.as_ref().map(summary).unwrap_or_default()).color(theme::MUTED),
    ]
    .spacing(16)
    .align_y(Alignment::Center)
    .padding([16.0, widgets::PAGE_PADDING]);

    let body = match (&state.found, &state.error) {
        (None, Some(error)) => widgets::failed(id, error),
        (None, None) => widgets::loading(),
        (Some(found), _)
            if found.songs.is_empty() && found.albums.is_empty() && found.artists.is_empty() =>
        {
            widgets::empty("No favorites yet. Click the heart on a song, album or artist.")
        }
        (Some(found), _) => virtual_list_with_header(
            id,
            (above_songs(found), move || {
                Some(sections(id, found, images))
            }),
            found.songs.len(),
            SONG_ROW_HEIGHT,
            page.scroll,
            move |i| {
                found
                    .songs
                    .get(i)
                    .map(|song| song_row(images, id, i, song, playing == Some(&song.id), None))
            },
            None,
        ),
    };
    column![header, body].into()
}

fn summary(found: &SearchResults) -> String {
    let mut parts = Vec::new();
    let mut add = |count: usize, one, many| {
        if count > 0 {
            parts.push(format::count(count as u64, one, many));
        }
    };
    add(found.songs.len(), "song", "songs");
    add(found.albums.len(), "album", "albums");
    add(found.artists.len(), "artist", "artists");
    parts.join("  ·  ")
}

/// How tall [`sections`] is.
fn above_songs(found: &SearchResults) -> f32 {
    let cards = |empty: bool| {
        if empty {
            0.0
        } else {
            TITLE_HEIGHT + CARDS_HEIGHT
        }
    };
    let songs = if found.songs.is_empty() {
        0.0
    } else {
        TITLE_HEIGHT
    };
    cards(found.albums.is_empty()) + cards(found.artists.is_empty()) + songs
}

/// Everything above the list of songs, which ends with its title.
fn sections<'a>(
    page: crate::router::PageId,
    found: &'a SearchResults,
    images: &'a Images,
) -> Element<'a, Message> {
    let title = |title: &'static str| {
        container(widgets::section_title(title))
            .height(TITLE_HEIGHT)
            .align_y(Alignment::Center)
    };
    let mut content = column![];
    if !found.albums.is_empty() {
        let cards = found
            .albums
            .iter()
            .map(|album| album_card(images, album, CARD_SIZE, None));
        content = content
            .push(title("Albums"))
            .push(container(carousel(cards)).height(CARDS_HEIGHT));
    }
    if !found.artists.is_empty() {
        let cards = found
            .artists
            .iter()
            .map(|artist| artist_card(images, artist, CARD_SIZE));
        content = content
            .push(title("Artists"))
            .push(container(carousel(cards)).height(CARDS_HEIGHT));
    }
    if !found.songs.is_empty() {
        let play = |shuffle| Some(Message::Page(page, PageMessage::PlayAll { shuffle }));
        content = content.push(
            row![
                title("Songs"),
                Space::new().width(Fill),
                widgets::pill_button(Icon::Play, "Play", play(false)),
                widgets::pill_button(Icon::Shuffle, "Shuffle", play(true)),
            ]
            .spacing(12)
            .height(TITLE_HEIGHT)
            .align_y(Alignment::Center),
        );
    }
    content.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn favorites() -> State {
        let library = music_core::memory::MemoryLibrary::generate(2, 1, 3, &["Rock"]);
        State {
            found: Some(SearchResults {
                songs: library.songs.clone(),
                albums: library.albums.clone(),
                artists: library.artists.clone(),
            }),
            ..State::default()
        }
    }

    #[test]
    fn losing_a_heart_removes_it() {
        let mut state = favorites();
        let found = state.found.as_ref().unwrap();
        assert_eq!(summary(found), "6 songs  ·  2 albums  ·  2 artists");
        let gone = [
            LibraryItemId::Song(found.songs[1].id.clone()),
            LibraryItemId::Album(found.albums[0].id.clone()),
        ];
        let next = found.songs[2].id.clone();
        state.retain(|item| !gone.contains(item));
        assert_eq!(state.songs().len(), 5);
        assert_eq!(state.songs()[1].id, next, "in the same order");
        assert_eq!(
            summary(state.found.as_ref().unwrap()),
            "5 songs  ·  1 album  ·  2 artists"
        );
    }

    #[test]
    fn only_sections_with_something_take_room() {
        let mut state = favorites();
        let all = above_songs(state.found.as_ref().unwrap());
        assert_eq!(all, 3.0 * TITLE_HEIGHT + 2.0 * CARDS_HEIGHT);
        state.retain(|item| matches!(item, LibraryItemId::Song(_)));
        assert_eq!(above_songs(state.found.as_ref().unwrap()), TITLE_HEIGHT);
        state.retain(|_| false);
        assert_eq!(above_songs(state.found.as_ref().unwrap()), 0.0);
    }

    #[test]
    fn a_failed_refresh_keeps_whats_there() {
        let mut state = favorites();
        state.loaded(Err("offline".into()));
        assert_eq!(state.songs().len(), 6);
        assert_eq!(state.error, None);
        assert!(state.stale, "tried again next time");

        let mut state = State::default();
        state.loaded(Err("offline".into()));
        assert_eq!(state.error.as_deref(), Some("offline"));
    }
}
