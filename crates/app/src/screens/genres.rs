//! Every genre in the library, filterable by name. One genre's albums are the album grid's job
//! (see `albums`).

use iced::widget::{button, column, container, responsive, row, text, text_input};
use iced::{Alignment, Element, Fill};
use music_core::Genre;
use music_core::text::normalize_name;

use crate::app::{Message, PageMessage};
use crate::format;
use crate::icons::Icon;
use crate::router::{Page, Route};
use crate::theme;
use crate::widgets::{self, PAGE_PADDING};

const TILE_MIN_WIDTH: f32 = 250.0;
const TILE_HEIGHT: f32 = 68.0;
const GAP: f32 = 12.0;

#[derive(Debug, Default)]
pub struct State {
    pub genres: Option<Vec<Genre>>,
    pub error: Option<String>,
    filter: String,
    /// Indexes into `genres` that match the filter.
    visible: Vec<usize>,
}

impl State {
    pub fn loaded(&mut self, result: Result<Vec<Genre>, String>) {
        match result {
            Ok(genres) => {
                self.genres = Some(genres);
                self.refilter();
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        self.refilter();
    }

    fn refilter(&mut self) {
        let needle = normalize_name(&self.filter);
        self.visible = self
            .genres
            .iter()
            .flatten()
            .enumerate()
            .filter(|(_, genre)| needle.is_empty() || normalize_name(&genre.name).contains(&needle))
            .map(|(i, _)| i)
            .collect();
    }
}

pub fn view<'a>(page: &'a Page, state: &'a State) -> Element<'a, Message> {
    let id = page.id;
    let count = state.genres.as_ref().map_or(String::new(), |all| {
        format::count(all.len() as u64, "genre", "genres")
    });
    let filter = text_input("Filter genres", &state.filter)
        .on_input(move |filter| Message::Page(id, PageMessage::Filter(filter)))
        .style(theme::input)
        .padding([6, 12]);
    let header = row![
        widgets::heading("Genres"),
        text(count).color(theme::MUTED),
        container(container(filter).max_width(240))
            .width(Fill)
            .align_x(Alignment::End),
    ]
    .spacing(16)
    .align_y(Alignment::Center)
    .padding([16.0, PAGE_PADDING]);

    let body = match (&state.genres, &state.error) {
        (_, Some(error)) => widgets::failed(id, error),
        (None, None) => widgets::loading(),
        (Some(genres), None) if genres.is_empty() => {
            widgets::empty("No genres yet. They come from the tags in your music files.")
        }
        (Some(_), None) if state.visible.is_empty() => widgets::empty("No genres match"),
        (Some(genres), None) => tiles(page, genres, &state.visible),
    };
    column![header, body].into()
}

fn tiles<'a>(page: &'a Page, genres: &'a [Genre], visible: &'a [usize]) -> Element<'a, Message> {
    responsive(move |size| {
        let columns = columns(size.width);
        widgets::virtual_list(
            page.id,
            visible.len().div_ceil(columns),
            TILE_HEIGHT + GAP,
            page.scroll,
            move |line| {
                let tiles = (0..columns).map(|column| {
                    let genre = visible
                        .get(line * columns + column)
                        .and_then(|&index| genres.get(index));
                    // Empty places keep the last line's tiles as wide as the others.
                    container(genre.map(tile)).width(Fill).into()
                });
                Some(row(tiles).spacing(GAP).into())
            },
        )
    })
    .into()
}

/// How many tiles fit next to each other on a page this wide.
fn columns(width: f32) -> usize {
    let room = width - 2.0 * PAGE_PADDING + GAP;
    ((room / (TILE_MIN_WIDTH + GAP)) as usize).max(1)
}

fn tile(genre: &Genre) -> Element<'_, Message> {
    let counts = [
        genre
            .album_count
            .map(|count| format::count(count, "album", "albums")),
        genre
            .song_count
            .map(|count| format::count(count, "song", "songs")),
    ];
    let counts: Vec<String> = counts.into_iter().flatten().collect();
    button(
        row![
            column![
                widgets::line(&genre.name, 15.0),
                widgets::muted_line(counts.join(" · "), 12.0),
            ]
            .spacing(3)
            .width(Fill),
            widgets::icon_tip(
                Icon::Shuffle,
                18.0,
                "Shuffle",
                Some(Message::ShuffleGenre(genre.name.clone())),
            ),
        ]
        .spacing(8)
        .height(Fill)
        .align_y(Alignment::Center),
    )
    .padding([0, 14])
    .width(Fill)
    .height(TILE_HEIGHT)
    .style(theme::tile)
    .on_press(Message::Navigate(Route::Genre(genre.name.clone())))
    .into()
}

/// How many of an album's or artist's genres to show.
pub const SHOWN: usize = 6;

/// The first few genres of something in the library, each opening its page.
pub fn links<'a>(genres: &[String]) -> Element<'a, Message> {
    row(genres.iter().take(SHOWN).map(|genre| {
        button(text(genre.clone()).size(12))
            .padding([3, 10])
            .style(theme::badge_link)
            .on_press(Message::Navigate(Route::Genre(genre.clone())))
            .into()
    }))
    .spacing(6)
    .wrap()
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn genre(name: &str) -> Genre {
        Genre {
            name: name.into(),
            song_count: Some(1),
            album_count: Some(1),
        }
    }

    #[test]
    fn the_filter_survives_loading() {
        let mut state = State::default();
        state.set_filter("post rock".into());
        let genres = ["Post-Rock", "Folk", "Rock", "Instrumental Post-Rock"];
        state.loaded(Ok(genres.map(genre).to_vec()));
        assert_eq!(state.visible, [0, 3]);
        state.set_filter("  ".into());
        assert_eq!(state.visible, [0, 1, 2, 3]);
    }

    #[test]
    fn tiles_fill_the_width() {
        assert_eq!(columns(100.0), 1, "never none");
        assert_eq!(columns(420.0), 1);
        assert_eq!(columns(2.0 * PAGE_PADDING + 2.0 * TILE_MIN_WIDTH + GAP), 2);
        assert_eq!(columns(1380.0), 5);
    }
}
