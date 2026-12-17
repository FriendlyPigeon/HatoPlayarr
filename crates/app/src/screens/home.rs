//! Home: carousels of recently added, recently played, most played, random and favorite albums.

use iced::widget::{Space, button, column, row, text};
use iced::{Alignment, Element, Fill};
use music_core::{Album, AlbumSort};

use crate::app::Message;
use crate::images::Images;
use crate::router::Page;
use crate::screens::albums::SortChoice;
use crate::theme;
use crate::widgets::{self, album_card, carousel, page_scroll};

pub const SECTION_SIZE: u32 = 20;
const CARD_SIZE: f32 = 176.0;

#[derive(Debug)]
pub struct Section {
    pub sort: AlbumSort,
    pub title: &'static str,
    pub albums: Option<Result<Vec<Album>, String>>,
}

#[derive(Debug)]
pub struct State {
    pub sections: Vec<Section>,
}

impl State {
    pub fn new() -> Self {
        let section = |sort, title| Section {
            sort,
            title,
            albums: None,
        };
        Self {
            sections: vec![
                section(AlbumSort::RecentlyAdded, "Recently added"),
                section(AlbumSort::RecentlyPlayed, "Recently played"),
                section(AlbumSort::Random, "Something different"),
                section(AlbumSort::MostPlayed, "Most played"),
                section(AlbumSort::Starred, "Favorites"),
            ],
        }
    }

    pub fn loaded(&mut self, sort: AlbumSort, result: Result<Vec<Album>, String>) {
        if let Some(section) = self.sections.iter_mut().find(|s| s.sort == sort) {
            section.albums = Some(result);
        }
    }
}

pub fn view<'a>(page: &'a Page, state: &'a State, images: &'a Images) -> Element<'a, Message> {
    let mut content = column![widgets::heading("Home")].spacing(28);
    let mut any = false;
    for section in &state.sections {
        let body: Element<'a, Message> = match &section.albums {
            None => text("Loading…").color(theme::MUTED).into(),
            Some(Err(error)) => text(error).color(theme::DANGER).into(),
            // Empty sections (nothing played yet, no favorites) are hidden.
            Some(Ok(albums)) if albums.is_empty() => continue,
            Some(Ok(albums)) => carousel(
                albums
                    .iter()
                    .map(|album| album_card(images, album, CARD_SIZE)),
            ),
        };
        any = true;
        let see_all = button(text("See all").size(13))
            .padding([4, 10])
            .style(theme::flat(false))
            .on_press(Message::OpenAlbums(SortChoice(section.sort)));
        content = content.push(
            column![
                row![
                    widgets::section_title(section.title),
                    Space::new().width(Fill),
                    see_all
                ]
                .align_y(Alignment::Center),
                body
            ]
            .spacing(12),
        );
    }
    if !any {
        content = content.push(text("Your library is empty.").color(theme::MUTED));
    }
    page_scroll(page.id, content)
}
