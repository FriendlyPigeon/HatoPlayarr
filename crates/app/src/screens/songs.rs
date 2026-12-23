//! Every song in the library, as a long virtualized list.

use std::fmt;

use iced::widget::{Space, column, pick_list, row, text};
use iced::{Alignment, Element, Fill, Size};
use music_core::{Page as ResultPage, Song, SongId, SongQuery, SongSort};

use crate::app::{Message, PageMessage};
use crate::format;
use crate::images::Images;
use crate::router::Page;
use crate::theme;
use crate::widgets::{self, SONG_ROW_HEIGHT, song_row, virtual_list};

pub const PAGE_SIZE: u32 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortChoice(pub SongSort);

impl fmt::Display for SortChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            SongSort::Title => "Title",
            SongSort::Artist => "Artist",
            SongSort::Album => "Album",
            SongSort::RecentlyAdded => "Recently added",
            SongSort::MostPlayed => "Most played",
            SongSort::Year => "Year",
        })
    }
}

const SORTS: [SortChoice; 6] = [
    SortChoice(SongSort::RecentlyAdded),
    SortChoice(SongSort::Title),
    SortChoice(SongSort::Artist),
    SortChoice(SongSort::Album),
    SortChoice(SongSort::Year),
    SortChoice(SongSort::MostPlayed),
];

#[derive(Debug)]
pub struct State {
    pub sort: SongSort,
    pub songs: Vec<Song>,
    pub total: Option<u32>,
    pub loading: bool,
    pub exhausted: bool,
    pub error: Option<String>,
    pub generation: u64,
    pub viewport: Option<Size>,
}

impl State {
    pub fn new(sort: SongSort) -> Self {
        Self {
            sort,
            songs: Vec::new(),
            total: None,
            loading: false,
            exhausted: false,
            error: None,
            generation: 0,
            viewport: None,
        }
    }

    pub fn count(&self) -> usize {
        match self.total {
            Some(total) if !self.exhausted => (total as usize).max(self.songs.len()),
            _ => self.songs.len(),
        }
    }

    pub fn set_sort(&mut self, sort: SongSort) {
        *self = Self {
            generation: self.generation + 1,
            viewport: self.viewport,
            ..Self::new(sort)
        };
    }

    pub fn wants_more(&self, scroll: f32) -> bool {
        if self.loading || self.exhausted || self.error.is_some() {
            return false;
        }
        let height = self.viewport.map_or(1000.0, |size| size.height);
        let last_visible = ((scroll + height) / SONG_ROW_HEIGHT).ceil() as usize;
        last_visible + 50 >= self.songs.len()
    }

    pub fn next_query(&self) -> SongQuery {
        SongQuery {
            sort: self.sort,
            descending: false,
            offset: self.songs.len() as u32,
            limit: PAGE_SIZE,
        }
    }

    pub fn loaded(&mut self, generation: u64, result: Result<ResultPage<Song>, String>) {
        if generation != self.generation {
            return;
        }
        self.loading = false;
        match result {
            Ok(page) => {
                let received = page.items.len();
                self.songs.extend(page.items);
                self.total = page.total.or(self.total);
                self.exhausted = received < PAGE_SIZE as usize
                    || self
                        .total
                        .is_some_and(|total| self.songs.len() >= total as usize);
            }
            Err(error) => self.error = Some(error),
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
    let count = state
        .total
        .map_or(String::new(), |total| format::count(total, "song", "songs"));
    let header = row![
        widgets::heading("Songs"),
        text(count).color(theme::MUTED),
        Space::new().width(Fill),
        pick_list(
            SORTS,
            Some(SortChoice(state.sort)),
            move |choice: SortChoice| { Message::Page(id, PageMessage::SongsSort(choice.0)) }
        )
        .padding([6, 12]),
    ]
    .spacing(16)
    .align_y(Alignment::Center)
    .padding([16.0, widgets::PAGE_PADDING]);

    let body = if state.songs.is_empty() {
        match &state.error {
            Some(error) => widgets::failed(page.id, error),
            None if state.exhausted => widgets::empty("No songs"),
            None => widgets::loading(),
        }
    } else {
        virtual_list(
            page.id,
            state.count(),
            SONG_ROW_HEIGHT,
            page.scroll,
            move |i| {
                state
                    .songs
                    .get(i)
                    .map(|song| song_row(images, id, i, song, playing == Some(&song.id), None))
            },
        )
    };
    column![header, body].into()
}
