//! The album grid: every album in the library, or a genre's, paged in as you scroll.

use std::fmt;

use iced::widget::{column, pick_list, row, text};
use iced::{Alignment, Element, Fill, Size};
use music_core::{Album, AlbumQuery, AlbumSort, Page as ResultPage};

use crate::app::{Message, PageMessage};
use crate::format;
use crate::icons::Icon;
use crate::images::Images;
use crate::router::Page;
use crate::theme;
use crate::widgets::{self, GridMetrics, album_card, virtual_grid};

pub const PAGE_SIZE: u32 = 120;
/// Assumed until the grid reports its real size.
const DEFAULT_VIEWPORT: Size = Size::new(1400.0, 1000.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortChoice(pub AlbumSort);

impl fmt::Display for SortChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            AlbumSort::RecentlyAdded => "Recently added",
            AlbumSort::RecentlyPlayed => "Recently played",
            AlbumSort::MostPlayed => "Most played",
            AlbumSort::Random => "Random",
            AlbumSort::Name => "Name",
            AlbumSort::Artist => "Artist",
            AlbumSort::Year => "Year",
            AlbumSort::Starred => "Favorites",
        })
    }
}

const SORTS: [SortChoice; 8] = [
    SortChoice(AlbumSort::RecentlyAdded),
    SortChoice(AlbumSort::Name),
    SortChoice(AlbumSort::Artist),
    SortChoice(AlbumSort::Year),
    SortChoice(AlbumSort::RecentlyPlayed),
    SortChoice(AlbumSort::MostPlayed),
    SortChoice(AlbumSort::Starred),
    SortChoice(AlbumSort::Random),
];

#[derive(Debug)]
pub struct State {
    /// Only this genre's albums.
    genre: Option<String>,
    pub sort: AlbumSort,
    pub albums: Vec<Album>,
    pub total: Option<u32>,
    pub loading: bool,
    pub exhausted: bool,
    pub error: Option<String>,
    /// Bumped when the sort changes, so pages from the old sort are dropped.
    pub generation: u64,
    pub viewport: Option<Size>,
}

impl State {
    pub fn new(sort: AlbumSort) -> Self {
        Self {
            genre: None,
            sort,
            albums: Vec::new(),
            total: None,
            loading: false,
            exhausted: false,
            error: None,
            generation: 0,
            viewport: None,
        }
    }

    pub fn of_genre(genre: String) -> Self {
        Self {
            genre: Some(genre),
            ..Self::new(AlbumSort::Name)
        }
    }

    /// Items in the grid, including placeholders for pages not loaded yet.
    pub fn count(&self) -> usize {
        match self.total {
            Some(total) if !self.exhausted => (total as usize).max(self.albums.len()),
            _ => self.albums.len(),
        }
    }

    pub fn set_sort(&mut self, sort: AlbumSort) {
        *self = Self {
            generation: self.generation + 1,
            viewport: self.viewport,
            genre: self.genre.take(),
            ..Self::new(sort)
        };
    }

    /// Whether the next page should load, given the current scroll offset.
    pub fn wants_more(&self, scroll: f32) -> bool {
        if self.loading || self.exhausted || self.error.is_some() {
            return false;
        }
        let viewport = self.viewport.unwrap_or(DEFAULT_VIEWPORT);
        let metrics = GridMetrics::for_width(viewport.width);
        let count = self.count().max(self.albums.len() + 1);
        let last = metrics.last_visible_item(count, scroll, viewport.height);
        last + metrics.columns * 4 >= self.albums.len()
    }

    pub fn next_query(&self) -> AlbumQuery {
        AlbumQuery {
            genre: self.genre.clone(),
            ..AlbumQuery::new(self.sort, self.albums.len() as u32, PAGE_SIZE)
        }
    }

    pub fn loaded(&mut self, generation: u64, result: Result<ResultPage<Album>, String>) {
        if generation != self.generation {
            return;
        }
        self.loading = false;
        match result {
            Ok(page) => {
                let received = page.items.len();
                self.albums.extend(page.items);
                self.total = page.total.or(self.total);
                self.exhausted = received < PAGE_SIZE as usize
                    // Each random page is a fresh sample: one is enough.
                    || self.sort == AlbumSort::Random
                    || self.total.is_some_and(|total| self.albums.len() >= total as usize);
            }
            Err(error) => self.error = Some(error),
        }
    }
}

pub fn view<'a>(page: &'a Page, state: &'a State, images: &'a Images) -> Element<'a, Message> {
    let count = match state.total {
        Some(total) => format::count(total, "album", "albums"),
        None if state.exhausted => format::count(state.albums.len() as u64, "album", "albums"),
        None => String::new(),
    };
    let id = page.id;
    let count = text(count).color(theme::MUTED).width(Fill);
    let sort = pick_list(
        SORTS,
        Some(SortChoice(state.sort)),
        move |choice: SortChoice| Message::Page(id, PageMessage::AlbumsSort(choice.0)),
    )
    .padding([6, 12]);
    let header = match &state.genre {
        // The name has a line for itself, as it can be long.
        Some(genre) => {
            let shuffle = Message::ShuffleGenre(genre.clone());
            column![
                widgets::heading_line(genre),
                row![
                    count,
                    widgets::pill_button(Icon::Shuffle, "Shuffle", Some(shuffle)),
                    sort,
                ]
                .spacing(16)
                .align_y(Alignment::Center),
            ]
            .spacing(4)
        }
        None => column![
            row![widgets::heading("Albums"), count, sort]
                .spacing(16)
                .align_y(Alignment::Center)
        ],
    }
    .padding([16.0, widgets::PAGE_PADDING]);

    let body = if state.albums.is_empty() {
        match &state.error {
            Some(error) => widgets::failed(page.id, error),
            None if state.exhausted => widgets::empty("No albums here yet"),
            None => widgets::loading(),
        }
    } else {
        virtual_grid(page.id, state.count(), page.scroll, move |i, size| {
            state
                .albums
                .get(i)
                .map(|album| album_card(images, album, size, None))
        })
    };
    column![header, body].into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn albums(n: usize) -> ResultPage<Album> {
        let library = music_core::memory::MemoryLibrary::generate(1, n, 1, &["Rock"]);
        ResultPage::new(library.albums, Some(500))
    }

    #[test]
    fn pages_append_until_total() {
        let mut state = State::new(AlbumSort::Name);
        assert!(state.wants_more(0.0));
        state.loading = true;
        state.loaded(0, Ok(albums(PAGE_SIZE as usize)));
        assert_eq!(state.albums.len(), PAGE_SIZE as usize);
        assert_eq!(state.count(), 500, "placeholders fill up to the total");
        assert!(!state.exhausted);
        assert!(!state.wants_more(0.0), "the first screen is covered");
        assert!(state.wants_more(100_000.0), "scrolled far down");
    }

    #[test]
    fn sorting_a_genre_keeps_to_it() {
        let mut state = State::of_genre("Folk".into());
        state.set_sort(AlbumSort::Year);
        let query = state.next_query();
        assert_eq!(query.genre.as_deref(), Some("Folk"));
        assert_eq!(query.sort, AlbumSort::Year);
    }

    #[test]
    fn stale_pages_are_dropped_after_resorting() {
        let mut state = State::new(AlbumSort::Name);
        state.loading = true;
        state.set_sort(AlbumSort::Year);
        state.loaded(0, Ok(albums(10)));
        assert!(state.albums.is_empty());
        assert_eq!(state.generation, 1);
    }
}
