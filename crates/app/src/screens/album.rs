//! Album detail: header with cover and actions, then the track list.

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Fill};
use music_core::{AlbumDetail, AlbumId, LibraryItemId, Song, SongId};

use crate::app::{Message, PageMessage, Placement, PlaylistMessage};
use crate::format;
use crate::icons::{Icon, icon, tinted};
use crate::images::{self, ImageKey, Images};
use crate::menu::Target;
use crate::router::Page;
use crate::source::SongSource;
use crate::theme;
use crate::widgets::{self, artist_links, cover, page_scroll};

const COVER_SIZE: f32 = 220.0;
pub const TRACK_ROW_HEIGHT: f32 = 48.0;

#[derive(Debug)]
pub struct State {
    pub id: AlbumId,
    pub detail: Option<AlbumDetail>,
    pub error: Option<String>,
}

impl State {
    pub fn new(id: AlbumId) -> Self {
        Self {
            id,
            detail: None,
            error: None,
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
    starred: bool,
) -> Element<'a, Message> {
    let Some(detail) = &state.detail else {
        return match &state.error {
            Some(error) => widgets::failed(page.id, error),
            None => widgets::loading(),
        };
    };
    let album = &detail.album;
    let id = page.id;
    let action = move |message: PageMessage| Some(Message::Page(id, message));

    let kind = album
        .release_types
        .first()
        .map_or("ALBUM".to_owned(), |kind| kind.to_uppercase());
    let duration = album
        .duration
        .unwrap_or_else(|| detail.songs.iter().filter_map(|s| s.duration).sum());
    let mut facts = Vec::new();
    if let Some(year) = album.year {
        facts.push(year.to_string());
    }
    facts.push(format::count(detail.songs.len() as u64, "song", "songs"));
    facts.push(format::long(duration));
    if let Some(genre) = album.genres.first() {
        facts.push(genre.clone());
    }

    let actions = row![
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
        widgets::heart_button(LibraryItemId::Album(detail.album.id.clone()), starred, 22.0),
        widgets::icon_tip(
            Icon::PlaylistAdd,
            20.0,
            "Add to playlist",
            Some(Message::Playlist(PlaylistMessage::AddTo(
                SongSource::Album(album.id.clone()),
                album.name.clone(),
            )))
        ),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let header = row![
        cover(
            images,
            album
                .cover_art
                .as_ref()
                .map(|id| ImageKey::cover(id, images::LARGE)),
            COVER_SIZE,
        ),
        column![
            text(kind).size(12).color(theme::MUTED),
            text(&album.name).size(36).font(widgets::bold()),
            row![
                artist_links(&album.artists, 15.0),
                text(format!("  ·  {}", facts.join("  ·  ")))
                    .size(15)
                    .color(theme::MUTED),
            ]
            .align_y(Alignment::Center)
            .wrap(),
            Space::new().height(8),
            actions,
        ]
        .spacing(6),
    ]
    .spacing(28)
    .align_y(Alignment::End);

    let album_artists: Vec<&str> = album.artists.iter().map(|a| a.name.as_str()).collect();
    let multi_disc = detail
        .songs
        .iter()
        .filter_map(|song| song.disc)
        .any(|disc| disc > 1);

    let mut tracks = column![].spacing(2);
    let mut last_disc = None;
    for (i, song) in detail.songs.iter().enumerate() {
        if multi_disc && song.disc != last_disc {
            last_disc = song.disc;
            tracks = tracks.push(
                container(
                    text(format!("Disc {}", song.disc.unwrap_or(1)))
                        .size(13)
                        .color(theme::MUTED),
                )
                .padding([12, 12]),
            );
        }
        let is_playing = playing == Some(&song.id);
        tracks = tracks.push(track_row(id, i, song, &album_artists, is_playing));
    }

    page_scroll(
        page.id,
        column![
            container(header).padding([24, 0]),
            tracks,
            Space::new().height(24)
        ]
        .spacing(16),
    )
}

/// One row of a track list, shared by album and other song lists.
pub fn track_row<'a>(
    page: crate::router::PageId,
    index: usize,
    song: &'a Song,
    album_artists: &[&str],
    is_playing: bool,
) -> Element<'a, Message> {
    let number: Element<'a, Message> = if is_playing {
        tinted(Icon::Note, 16.0, Some(theme::ACCENT)).into()
    } else {
        text(song.track.map_or(String::new(), |n| n.to_string()))
            .size(14)
            .color(theme::MUTED)
            .into()
    };
    let differs = song.artists.len() != album_artists.len()
        || song
            .artists
            .iter()
            .zip(album_artists)
            .any(|(artist, name)| artist.name != *name);
    let mut title = column![widgets::line(&song.title, 14.0)].spacing(2);
    if differs && !song.artists.is_empty() {
        title = title.push(widgets::muted_line(song.artist_line(), 12.0));
    }
    let duration = song.duration.map_or(String::new(), format::clock);

    let main = button(
        row![
            container(number).width(36).align_x(Alignment::Center),
            container(title).width(Fill),
            text(duration).size(13).color(theme::MUTED),
        ]
        .spacing(12)
        .height(Fill)
        .align_y(Alignment::Center),
    )
    .height(TRACK_ROW_HEIGHT)
    .width(Fill)
    .padding([0, 8])
    .style(theme::row(is_playing))
    .on_press(Message::Page(page, PageMessage::PlayFrom(index)));

    let entry = row![
        main,
        widgets::icon_button(
            Icon::PlayNext,
            16.0,
            Some(Message::Page(
                page,
                PageMessage::QueueOne(index, Placement::Next)
            ))
        ),
        widgets::icon_button(
            Icon::Add,
            16.0,
            Some(Message::Page(
                page,
                PageMessage::QueueOne(index, Placement::Last)
            ))
        ),
    ]
    .spacing(2)
    .align_y(Alignment::Center);
    widgets::with_menu(entry, Target::PageSong { page, index })
}
