//! View pieces for acquisition (Lidarr): provider album cards with request actions, cards for
//! artists that aren't in the library, and the "missing from your library" section.

use std::collections::HashSet;

use discovery::{LibraryArtists, group_by_release_type};
use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Fill};
use music_core::{AlbumAcquisitionState, Mbid, RemoteAlbum, RemoteArtist, SimilarArtist};

use crate::app::{Acquire, Message};
use crate::icons::{Icon, icon};
use crate::images::{self, ImageKey, Images};
use crate::router::Route;
use crate::theme;
use crate::widgets::{self, card_wrap, cover, line, muted_line, portrait};

pub const CARD_SIZE: f32 = 160.0;

/// What the acquisition views need from the app.
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub images: &'a Images,
    /// Whether an acquisition provider is connected.
    pub connected: bool,
    /// Requests in flight, by MBID.
    pub pending: &'a HashSet<Mbid>,
    /// Requests made this session that succeeded, by MBID.
    pub requested: &'a HashSet<Mbid>,
    pub library: &'a LibraryArtists,
}

/// An artist (or album) as acquisition knows it, plus its discography when tracked.
#[derive(Debug, Clone, Default)]
pub struct RemoteData {
    /// `None` when the provider couldn't identify the artist.
    pub artist: Option<RemoteArtist>,
    pub discography: Vec<RemoteAlbum>,
}

/// Loading state for a page's acquisition section.
#[derive(Debug, Default)]
pub enum Section {
    /// Not loaded (no provider, or not started).
    #[default]
    Idle,
    Loading,
    Loaded(RemoteData),
    Failed(String),
}

impl Section {
    pub fn data(&self) -> Option<&RemoteData> {
        match self {
            Section::Loaded(data) => Some(data),
            _ => None,
        }
    }
}

fn state_label(state: &AlbumAcquisitionState) -> (String, iced::Color) {
    match state {
        AlbumAcquisitionState::Available => ("In Lidarr".into(), theme::SUCCESS),
        AlbumAcquisitionState::Partial { have, total } => {
            (format!("{have} of {total} tracks"), theme::WARNING)
        }
        AlbumAcquisitionState::Missing { monitored: true } => ("Wanted".into(), theme::WARNING),
        AlbumAcquisitionState::Missing { monitored: false } => ("Not wanted".into(), theme::MUTED),
        AlbumAcquisitionState::Downloading { progress } => (
            format!("Downloading {:.0}%", progress * 100.0),
            theme::ACCENT,
        ),
        AlbumAcquisitionState::NotTracked => ("Not in Lidarr".into(), theme::MUTED),
    }
}

/// The action an album card offers, if any.
fn album_action(ctx: &Ctx<'_>, album: &RemoteAlbum) -> Option<(&'static str, Option<Message>)> {
    if !ctx.connected {
        return None;
    }
    if ctx.pending.contains(&album.mbid) {
        return Some(("Working…", None));
    }
    let request = || {
        album.artist_mbid.clone().map(|artist| {
            Message::Acquire(Acquire::RequestAlbum {
                album: album.mbid.clone(),
                artist,
                title: album.title.clone(),
            })
        })
    };
    let search = || {
        Some(Message::Acquire(Acquire::SearchAlbum {
            album: album.mbid.clone(),
            title: album.title.clone(),
        }))
    };
    match album.state {
        AlbumAcquisitionState::NotTracked | AlbumAcquisitionState::Missing { monitored: false } => {
            Some(("Request", request()))
        }
        AlbumAcquisitionState::Missing { monitored: true }
        | AlbumAcquisitionState::Partial { .. } => Some(("Search", search())),
        AlbumAcquisitionState::Downloading { .. } | AlbumAcquisitionState::Available => None,
    }
}

pub fn album_card<'a>(
    ctx: &Ctx<'a>,
    album: &'a RemoteAlbum,
    with_artist: bool,
) -> Element<'a, Message> {
    let art = cover(
        ctx.images,
        album
            .cover_url
            .as_deref()
            .map(|url| ImageKey::url(url, images::THUMB)),
        CARD_SIZE,
    );
    let mut details = vec![release_type_label(album)];
    if let Some(year) = album.year {
        details.insert(0, year.to_string());
    }
    if with_artist && !album.artist_name.is_empty() {
        details.insert(0, album.artist_name.clone());
    }
    let (status, color) = state_label(&album.state);
    let status = if ctx.requested.contains(&album.mbid)
        && matches!(
            album.state,
            AlbumAcquisitionState::NotTracked | AlbumAcquisitionState::Missing { monitored: false }
        ) {
        ("Requested".to_owned(), theme::ACCENT)
    } else {
        (status, color)
    };
    let mut card = column![
        art,
        column![
            line(&album.title, 14.0),
            muted_line(details.join(" · "), 12.0),
            text(status.0).size(12).color(status.1),
        ]
        .spacing(2)
    ]
    .spacing(8)
    .width(CARD_SIZE);
    if let Some((label, message)) = album_action(ctx, album) {
        card = card.push(
            button(
                row![icon(Icon::Download, 14.0), text(label).size(13)]
                    .spacing(6)
                    .align_y(Alignment::Center),
            )
            .padding([5, 12])
            .style(theme::pill)
            .on_press_maybe(message),
        );
    }
    card.into()
}

/// "Add to Lidarr" for an artist, reflecting pending/done state.
pub fn add_artist_button<'a>(ctx: &Ctx<'a>, mbid: &Mbid, name: &str) -> Element<'a, Message> {
    let (label, message) = if ctx.pending.contains(mbid) {
        ("Adding…", None)
    } else if ctx.requested.contains(mbid) {
        ("Added", None)
    } else {
        (
            "Add to Lidarr",
            Some(Message::Acquire(Acquire::AddArtist {
                artist: mbid.clone(),
                name: name.to_owned(),
            })),
        )
    };
    widgets::pill_button(Icon::Add, label, message)
}

/// A quiet "Open in Lidarr" for a page or section title.
pub fn open_button<'a>(url: String) -> Element<'a, Message> {
    button(
        row![icon(Icon::Open, 14.0), text("Open in Lidarr").size(13)]
            .spacing(6)
            .align_y(Alignment::Center),
    )
    .padding([4, 10])
    .style(theme::flat(false))
    .on_press(Message::OpenUrl(url))
    .into()
}

/// A card for an artist that isn't in the library; opens its acquisition page.
pub fn remote_artist_card<'a>(
    images: &'a Images,
    mbid: &Mbid,
    name: &'a str,
    subtitle: String,
    image_url: Option<&str>,
    size: f32,
) -> Element<'a, Message> {
    button(
        column![
            portrait(
                images,
                image_url.map(|url| ImageKey::url(url, images::THUMB)),
                size
            ),
            column![line(name, 14.0), muted_line(subtitle, 12.0)]
                .spacing(2)
                .align_x(Alignment::Center),
        ]
        .spacing(8)
        .width(size)
        .align_x(Alignment::Center),
    )
    .padding(0)
    .style(theme::flat(false))
    .on_press(Message::Navigate(Route::RemoteArtist(mbid.clone())))
    .into()
}

/// Similar artists not in the library, as cards.
pub fn similar_section<'a>(
    ctx: &Ctx<'a>,
    title: &'a str,
    similar: &'a [SimilarArtist],
    limit: usize,
) -> Option<Element<'a, Message>> {
    let cards: Vec<_> = similar
        .iter()
        .filter(|artist| !ctx.library.contains(&artist.mbid, &artist.name))
        .take(limit)
        .map(|artist| {
            remote_artist_card(
                ctx.images,
                &artist.mbid,
                &artist.name,
                "Not in your library".into(),
                None,
                136.0,
            )
        })
        .collect();
    if cards.is_empty() {
        return None;
    }
    Some(
        column![
            widgets::section_title(title),
            text("From ListenBrainz. Open one to hear about it or add it to Lidarr.")
                .size(13)
                .color(theme::MUTED),
            card_wrap(cards)
        ]
        .spacing(12)
        .into(),
    )
}

/// Provider albums grouped by release type, with request actions.
pub fn album_groups<'a>(ctx: &Ctx<'a>, albums: &'a [RemoteAlbum]) -> Element<'a, Message> {
    labelled_groups(ctx, group_by_release_type(albums))
}

/// Albums under their release-type labels, as cards.
pub fn labelled_groups<'a>(
    ctx: &Ctx<'a>,
    groups: Vec<(&'static str, Vec<&'a RemoteAlbum>)>,
) -> Element<'a, Message> {
    let mut content = column![].spacing(24);
    for (label, group) in groups {
        content = content.push(
            column![
                text(label).size(15).color(theme::MUTED),
                card_wrap(group.into_iter().map(|album| album_card(ctx, album, false)))
            ]
            .spacing(12),
        );
    }
    content.into()
}

/// The artist page's "missing from your library" section.
pub fn missing_section<'a>(
    ctx: &Ctx<'a>,
    section: &'a Section,
    missing: &'a [RemoteAlbum],
    web_url: Option<String>,
) -> Option<Element<'a, Message>> {
    if !ctx.connected {
        return None;
    }
    let mut title = row![widgets::section_title("Missing from your library")]
        .spacing(12)
        .align_y(Alignment::Center);
    if let Some(url) = web_url {
        title = title.push(Space::new().width(Fill)).push(open_button(url));
    }
    let body: Element<'a, Message> = match section {
        Section::Idle => return None,
        Section::Loading => text("Checking Lidarr…").color(theme::MUTED).into(),
        Section::Failed(error) => text(format!("Couldn't reach Lidarr: {error}"))
            .size(13)
            .color(theme::MUTED)
            .into(),
        Section::Loaded(RemoteData { artist: None, .. }) => {
            text("Lidarr couldn't identify this artist (no MusicBrainz match).")
                .size(13)
                .color(theme::MUTED)
                .into()
        }
        Section::Loaded(RemoteData {
            artist: Some(artist),
            ..
        }) if artist.tracked.is_none() => column![
            text(format!(
                "Lidarr isn't tracking {} yet. Adding the artist doesn't download anything; \
                 you choose the albums afterwards.",
                artist.name
            ))
            .size(13)
            .color(theme::MUTED),
            add_artist_button(ctx, &artist.mbid, &artist.name),
        ]
        .spacing(10)
        .into(),
        Section::Loaded(_) if missing.is_empty() => text("You have everything Lidarr knows about.")
            .size(13)
            .color(theme::MUTED)
            .into(),
        Section::Loaded(_) => album_groups(ctx, missing),
    };
    Some(
        container(column![title, body].spacing(14))
            .width(Fill)
            .into(),
    )
}

fn release_type_label(album: &RemoteAlbum) -> String {
    match album.release_type.as_str() {
        "ep" => "EP".to_owned(),
        other => {
            let mut chars = other.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_else(|| "Release".into())
        }
    }
}
