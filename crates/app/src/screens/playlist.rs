//! One playlist: header with cover and actions, then its songs (a windowed list, since
//! playlists can run to thousands).

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Fill};
use music_core::{PlaylistDetail, PlaylistId, Song, SongId};

use crate::app::{Message, PageMessage, Placement, PlaylistMessage};
use crate::format;
use crate::icons::{Icon, icon};
use crate::images::{self, ImageKey, Images};
use crate::reorder;
use crate::router::Page;
use crate::source::SongSource;
use crate::theme;
use crate::widgets::{
    self, SONG_ROW_HEIGHT, cover, page_scroll, song_row, virtual_list_with_header,
};

const COVER_SIZE: f32 = 200.0;
/// The cover plus room above and below it.
const HEADER_HEIGHT: f32 = COVER_SIZE + 48.0;

#[derive(Debug)]
pub struct State {
    pub id: PlaylistId,
    pub detail: Option<PlaylistDetail>,
    pub error: Option<String>,
    /// A drag-and-drop move is being saved; the next waits for it, so they land in order.
    pub moving: bool,
}

impl State {
    pub fn new(id: PlaylistId) -> Self {
        Self {
            id,
            detail: None,
            error: None,
            moving: false,
        }
    }

    pub fn songs(&self) -> &[Song] {
        self.detail.as_ref().map_or(&[], |detail| &detail.songs)
    }
}

pub fn view<'a>(
    page: &'a Page,
    state: &'a State,
    images: &'a Images,
    playing: Option<&'a SongId>,
    reorder: Option<reorder::Options>,
) -> Element<'a, Message> {
    let Some(detail) = &state.detail else {
        return match &state.error {
            Some(error) => widgets::failed(page.id, error),
            None => widgets::loading(),
        };
    };
    let id = page.id;
    if detail.songs.is_empty() {
        return page_scroll(
            id,
            column![
                header(id, detail, images),
                text("This playlist is empty. Add songs from an album or the queue.")
                    .color(theme::MUTED),
            ]
            .spacing(8),
        );
    }
    virtual_list_with_header(
        id,
        (HEADER_HEIGHT, move || Some(header(id, detail, images))),
        detail.songs.len(),
        SONG_ROW_HEIGHT,
        page.scroll,
        move |i| {
            detail
                .songs
                .get(i)
                .map(|song| song_row(images, id, i, song, playing == Some(&song.id), None))
        },
        reorder,
    )
}

fn header<'a>(
    page: crate::router::PageId,
    detail: &'a PlaylistDetail,
    images: &'a Images,
) -> Element<'a, Message> {
    let playlist = &detail.playlist;
    let has_songs = !detail.songs.is_empty();
    let action = move |message: PageMessage| has_songs.then_some(Message::Page(page, message));

    let duration = playlist
        .duration
        .unwrap_or_else(|| detail.songs.iter().filter_map(|s| s.duration).sum());
    let mut facts = Vec::new();
    if let Some(owner) = &playlist.owner {
        facts.push(owner.clone());
    }
    facts.push(format::count(detail.songs.len() as u64, "song", "songs"));
    if has_songs {
        facts.push(format::long(duration));
    }

    let mut actions = row![
        button(icon(Icon::Play, 26.0))
            .padding(14)
            .style(theme::primary_round)
            .on_press_maybe(action(PageMessage::PlayAll { shuffle: false })),
        widgets::pill_button(
            Icon::Shuffle,
            "Shuffle",
            action(PageMessage::PlayAll { shuffle: true })
        ),
        widgets::pill_button(
            Icon::PlayNext,
            "Play next",
            action(PageMessage::QueueAll(Placement::Next))
        ),
        widgets::pill_button(
            Icon::Add,
            "Add to queue",
            action(PageMessage::QueueAll(Placement::Last))
        ),
        widgets::icon_tip(
            Icon::PlaylistAdd,
            20.0,
            "Add to another playlist",
            has_songs.then(|| {
                Message::Playlist(PlaylistMessage::AddTo(
                    SongSource::Playlist(playlist.id.clone()),
                    playlist.name.clone(),
                ))
            })
        ),
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if playlist.editable {
        actions = actions.push(widgets::icon_tip(
            Icon::Edit,
            20.0,
            "Rename playlist",
            Some(Message::Playlist(PlaylistMessage::Rename(playlist.clone()))),
        ));
        actions = actions.push(widgets::icon_tip(
            Icon::Delete,
            20.0,
            "Delete playlist",
            Some(Message::Playlist(PlaylistMessage::ConfirmDelete(
                playlist.clone(),
            ))),
        ));
    }

    let mut about = column![
        text("PLAYLIST").size(12).color(theme::MUTED),
        text(&playlist.name).size(36).font(widgets::bold()),
    ]
    .spacing(6);
    if let Some(comment) = &playlist.comment {
        about = about.push(widgets::muted_line(comment, 14.0));
    }
    about = about
        .push(text(facts.join("  ·  ")).size(15).color(theme::MUTED))
        .push(Space::new().height(8))
        .push(actions);

    container(
        row![
            cover(
                images,
                playlist
                    .cover_art
                    .as_ref()
                    .map(|id| ImageKey::cover(id, images::LARGE)),
                COVER_SIZE,
            ),
            about.width(Fill),
        ]
        .spacing(28)
        .align_y(Alignment::End),
    )
    .padding([24, 0])
    .into()
}
