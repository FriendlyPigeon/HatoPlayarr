//! The playlists grid: yours and the ones others share with you.

use iced::widget::{Space, column, row, text};
use iced::{Alignment, Element, Fill};
use music_core::Playlist;

use crate::app::{Message, PlaylistMessage};
use crate::format;
use crate::icons::Icon;
use crate::images::Images;
use crate::router::Page;
use crate::theme;
use crate::widgets::{self, playlist_card, virtual_grid};

/// `playlists` is `None` until the first load; `error` is the last load's failure.
pub fn view<'a>(
    page: &'a Page,
    playlists: Option<&'a [Playlist]>,
    error: Option<&'a str>,
    images: &'a Images,
) -> Element<'a, Message> {
    let count = playlists.map_or(String::new(), |list| {
        format::count(list.len() as u64, "playlist", "playlists")
    });
    let header = row![
        widgets::heading("Playlists"),
        text(count).color(theme::MUTED),
        Space::new().width(Fill),
        widgets::pill_button(
            Icon::Add,
            "New playlist",
            Some(Message::Playlist(PlaylistMessage::New))
        ),
    ]
    .spacing(16)
    .align_y(Alignment::Center)
    .padding([16.0, widgets::PAGE_PADDING]);

    let body = match (playlists, error) {
        (Some(list), _) if !list.is_empty() => {
            virtual_grid(page.id, list.len(), page.scroll, move |i, size| {
                list.get(i)
                    .map(|playlist| playlist_card(images, playlist, size))
            })
        }
        (Some(_), _) => widgets::empty("No playlists yet"),
        (None, Some(error)) => widgets::failed(page.id, error),
        (None, None) => widgets::loading(),
    };
    column![header, body].into()
}
