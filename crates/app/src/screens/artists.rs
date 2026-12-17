//! Every library artist, filterable by name.

use iced::widget::{Space, column, row, text, text_input};
use iced::{Alignment, Element, Fill};
use music_core::Artist;
use music_core::text::normalize_name;

use crate::app::{Message, PageMessage};
use crate::format;
use crate::images::Images;
use crate::router::Page;
use crate::theme;
use crate::widgets::{self, artist_card, virtual_grid};

#[derive(Debug, Default)]
pub struct State {
    pub artists: Option<Vec<Artist>>,
    pub error: Option<String>,
    pub filter: String,
    /// Indexes into `artists` that match the filter.
    pub visible: Vec<usize>,
}

impl State {
    pub fn loaded(&mut self, result: Result<Vec<Artist>, String>) {
        match result {
            Ok(artists) => {
                self.artists = Some(artists);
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
            .artists
            .iter()
            .flatten()
            .enumerate()
            .filter(|(_, artist)| {
                needle.is_empty() || normalize_name(&artist.name).contains(&needle)
            })
            .map(|(i, _)| i)
            .collect();
    }
}

pub fn view<'a>(page: &'a Page, state: &'a State, images: &'a Images) -> Element<'a, Message> {
    let id = page.id;
    let count = state.artists.as_ref().map_or(String::new(), |all| {
        format::count(all.len() as u64, "artist", "artists")
    });
    let header = row![
        widgets::heading("Artists"),
        text(count).color(theme::MUTED),
        Space::new().width(Fill),
        text_input("Filter artists", &state.filter)
            .on_input(move |filter| Message::Page(id, PageMessage::Filter(filter)))
            .style(theme::input)
            .padding([6, 12])
            .width(240),
    ]
    .spacing(16)
    .align_y(Alignment::Center)
    .padding([16.0, widgets::PAGE_PADDING]);

    let body = match (&state.artists, &state.error) {
        (_, Some(error)) => widgets::failed(page.id, error),
        (None, None) => widgets::loading(),
        (Some(_), None) if state.visible.is_empty() => widgets::empty("No artists match"),
        (Some(artists), None) => {
            virtual_grid(page.id, state.visible.len(), page.scroll, move |i, size| {
                state
                    .visible
                    .get(i)
                    .and_then(|&index| artists.get(index))
                    .map(|artist| artist_card(images, artist, size))
            })
        }
    };
    column![header, body].into()
}
