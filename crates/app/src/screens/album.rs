//! Album detail: header with cover and actions, then the track list.

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Color, Element, Fill};
use music_core::{AlbumDetail, AlbumId, LibraryItemId, Song, SongId};

use crate::app::{Message, PageMessage, Placement, PlaylistMessage};
use crate::format;
use crate::icons::{Icon, icon, tinted};
use crate::images::{self, ImageKey, Images};
use crate::menu::Target;
use crate::router::Page;
use crate::screens::genres;
use crate::source::SongSource;
use crate::theme;
use crate::widgets::{self, Ink, artist_line, artist_links, cover, credits, page_scroll};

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

    /// A page for an album that's loaded already.
    pub fn loaded(detail: AlbumDetail) -> Self {
        Self {
            id: detail.album.id.clone(),
            detail: Some(detail),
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

    let header = header(
        images,
        Header {
            kind,
            place: None,
            title: &album.name,
            cover: album
                .cover_art
                .as_ref()
                .map(|id| ImageKey::cover(id, images::LARGE)),
            target: Some(Target::Album(album.clone())),
            artists: artist_links(credits(&album.artists, None), 15.0, Ink::Bright).into(),
            facts,
            genres: &album.genres,
            status: None,
            actions: Some(actions.wrap().vertical_spacing(8).into()),
        },
    );

    let album_artists: Vec<&str> = album.artists.iter().map(|a| a.name.as_str()).collect();
    let tracks = track_list(
        &detail.songs,
        |song| song.disc,
        |i, song| track_row(id, i, song, &album_artists, playing == Some(&song.id)),
    );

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

/// What an album's page says above its songs.
pub struct Header<'a> {
    pub kind: String,
    /// Where the album is, for one that isn't simply in the library.
    pub place: Option<widgets::Place>,
    pub title: &'a str,
    pub cover: Option<ImageKey>,
    /// What dragging the cover carries.
    pub target: Option<Target>,
    pub artists: Element<'a, Message>,
    pub facts: Vec<String>,
    /// From the library, so there's a page for each.
    pub genres: &'a [String],
    /// Where the album stands, if it isn't simply there.
    pub status: Option<(String, Color)>,
    pub actions: Option<Element<'a, Message>>,
}

/// The top of an album's page, whether it's in the library or not.
pub fn header<'a>(images: &'a Images, header: Header<'a>) -> Element<'a, Message> {
    let mut line = row![header.artists].align_y(Alignment::Center);
    if !header.facts.is_empty() {
        line = line.push(
            text(format!("  ·  {}", header.facts.join("  ·  ")))
                .size(15)
                .color(theme::MUTED),
        );
    }
    let mut about = column![
        widgets::kind_row(header.kind, header.place, None),
        text(header.title).size(36).font(widgets::bold()),
        line.wrap(),
    ]
    .spacing(6);
    if !header.genres.is_empty() {
        about = about.push(genres::links(header.genres));
    }
    if let Some((status, color)) = header.status {
        about = about.push(text(status).size(14).color(color));
    }
    if let Some(actions) = header.actions {
        about = about.push(Space::new().height(8)).push(actions);
    }
    let picture = widgets::enlargeable(
        images,
        header.cover.as_ref(),
        cover(images, header.cover.clone(), COVER_SIZE),
        header.target,
    );
    row![picture, about]
        .spacing(28)
        .align_y(Alignment::End)
        .into()
}

/// An album's songs, under disc headings if there's more than one disc.
pub fn track_list<'a, T>(
    songs: &'a [T],
    disc: impl Fn(&T) -> Option<u32>,
    row: impl Fn(usize, &'a T) -> Element<'a, Message>,
) -> Element<'a, Message> {
    let headings = disc_headings(&songs.iter().map(disc).collect::<Vec<_>>());
    let mut list = column![].spacing(2);
    for (i, (song, heading)) in songs.iter().zip(headings).enumerate() {
        if let Some(disc) = heading {
            list = list.push(
                container(text(format!("Disc {disc}")).size(13).color(theme::MUTED))
                    .padding([12, 12]),
            );
        }
        list = list.push(row(i, song));
    }
    list.into()
}

/// The disc to announce above each song, if any.
fn disc_headings(discs: &[Option<u32>]) -> Vec<Option<u32>> {
    let several = discs.iter().flatten().any(|disc| *disc > 1);
    let mut last = None;
    discs
        .iter()
        .map(|&disc| {
            let starts = several && disc != last;
            last = disc;
            starts.then_some(disc.unwrap_or(1))
        })
        .collect()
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
        title = title.push(artist_line(
            credits(&song.artists, None),
            None,
            12.0,
            Ink::Muted,
        ));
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
    widgets::item(entry, Target::PageSong { page, index })
}

#[cfg(test)]
mod tests {
    use super::disc_headings;

    #[test]
    fn headings_only_with_several_discs() {
        assert_eq!(disc_headings(&[Some(1), Some(1)]), [None, None]);
        assert_eq!(disc_headings(&[None, None]), [None, None]);
        assert_eq!(
            disc_headings(&[Some(1), Some(1), Some(2), Some(2), Some(3)]),
            [Some(1), None, Some(2), None, Some(3)]
        );
    }
}
