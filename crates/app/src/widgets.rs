//! Shared view helpers: cover art, album cards, the virtualized grid, links and states.

use std::ops::Range;
use std::time::Duration;

use iced::widget::{
    Row, Space, button, column, container, hover, image, mouse_area, opaque, responsive, row,
    scrollable, sensor, stack, text, tooltip,
};
use iced::{Alignment, Color, Element, Fill, Length, Size, Theme, mouse};
use music_core::{Album, ArtistId, ArtistRef, LibraryItemId, Song, SongId};

use crate::app::{Message, PageMessage, Placement};
use crate::drag;
use crate::icons::{Icon, icon, tinted};
use crate::images::{self, ImageKey, Images};
use crate::menu::Target;
use crate::pointer::Held;
use crate::reorder;
use crate::router::{PageId, Route};
use crate::selection::Selection;
use crate::theme;

/// The id of the page's main scrollable, used to restore scroll on Back/Forward.
pub const MAIN_SCROLL: &str = "main-scroll";

pub const PAGE_PADDING: f32 = 24.0;
/// The cover size of album cards that don't stretch to fill a grid.
pub const CARD_SIZE: f32 = 176.0;
const CARD_MIN_WIDTH: f32 = 168.0;
const CARD_GAP: f32 = 20.0;
/// Title + subtitle under each card's cover.
pub const CARD_TEXT_HEIGHT: f32 = 46.0;
/// Rows rendered above and below the visible ones, so fast scrolling doesn't flash empty.
const OVERSCAN_ROWS: usize = 2;
/// How long the pointer rests on a button before its tooltip appears.
const TOOLTIP_DELAY: Duration = Duration::from_millis(500);

/// Cover art (or a placeholder) that requests its image when scrolled into view.
pub fn cover<'a>(images: &'a Images, key: Option<ImageKey>, size: f32) -> Element<'a, Message> {
    picture(images, key, size, theme::RADIUS, Icon::Album, 1.0)
}

/// The cover of something that isn't there yet.
pub fn faded_cover<'a>(
    images: &'a Images,
    key: Option<ImageKey>,
    size: f32,
) -> Element<'a, Message> {
    picture(images, key, size, theme::RADIUS, Icon::Album, 0.35)
}

/// The artist photo on artist pages.
pub const PORTRAIT_SIZE: f32 = 200.0;

/// A picture that opens enlarged when clicked, once it has loaded. If it stands for something in
/// the library, that can be dragged by it.
pub fn enlargeable<'a>(
    images: &Images,
    key: Option<&ImageKey>,
    picture: Element<'a, Message>,
    target: Option<Target>,
) -> Element<'a, Message> {
    let enlarge = key
        .filter(|key| images.get(key).is_some())
        .map(|key| Message::ViewImage(key.clone()));
    let zoom = |picture| mouse_area(picture).interaction(mouse::Interaction::ZoomIn);
    match (enlarge, target) {
        (Some(enlarge), Some(target)) => drag::clickable(zoom(picture), target, enlarge),
        (Some(enlarge), None) => zoom(picture).on_press(enlarge).into(),
        (None, Some(target)) => drag::handle(picture, target),
        (None, None) => picture,
    }
}

/// A round artist photo (or placeholder).
pub fn portrait<'a>(images: &'a Images, key: Option<ImageKey>, size: f32) -> Element<'a, Message> {
    picture(images, key, size, size / 2.0, Icon::Artist, 1.0)
}

fn picture<'a>(
    images: &'a Images,
    key: Option<ImageKey>,
    size: f32,
    radius: f32,
    fallback: Icon,
    opacity: f32,
) -> Element<'a, Message> {
    let art: Element<'a, Message> = match key.as_ref().and_then(|key| images.get(key)) {
        Some(handle) => image(handle.clone())
            .width(size)
            .height(size)
            .content_fit(iced::ContentFit::Cover)
            .border_radius(radius)
            .opacity(opacity)
            .into(),
        None => container(tinted(
            fallback,
            (size / 3.0).clamp(12.0, 64.0),
            Some(theme::MUTED),
        ))
        .center(size)
        .style(theme::rounded_placeholder(radius))
        .into(),
    };
    match key {
        Some(key) => sensor(art)
            .key(key.clone())
            .anticipate(300.0)
            .on_show(move |_| Message::ImageWanted(key.clone()))
            .into(),
        None => art,
    }
}

/// Where what a page shows is: in the library (blue, as Navidrome), or known only from Lidarr or
/// ListenBrainz (green, as Lidarr).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Library,
    /// It was added while its page from elsewhere was open.
    JustAdded,
    /// Known only from Lidarr or ListenBrainz.
    Missing,
}

/// A page's kind ("ARTIST", "ALBUM"), with where it is and, after that, a note.
pub fn kind_row<'a>(
    kind: impl text::IntoFragment<'a>,
    place: Option<Place>,
    note: Option<String>,
) -> Element<'a, Message> {
    let mut line = row![text(kind).size(12).color(theme::MUTED)]
        .spacing(10)
        .align_y(Alignment::Center);
    if let Some(place) = place {
        let (label, color) = match place {
            Place::Library => ("In your library", theme::ACCENT),
            Place::JustAdded => ("Now in your library", theme::ACCENT),
            Place::Missing => ("Not in your library", theme::SUCCESS),
        };
        line = line.push(
            container(text(label).size(12))
                .padding([2, 10])
                .style(theme::badge(color)),
        );
    }
    if let Some(note) = note {
        line = line.push(text(note).size(12).color(theme::MUTED));
    }
    line.wrap().into()
}

/// One line of text that never wraps; overflow is clipped.
pub fn line<'a>(content: impl text::IntoFragment<'a>, size: f32) -> Element<'a, Message> {
    container(text(content).size(size).wrapping(text::Wrapping::None))
        .width(Fill)
        .clip(true)
        .into()
}

pub fn muted_line<'a>(content: impl text::IntoFragment<'a>, size: f32) -> Element<'a, Message> {
    container(
        text(content)
            .size(size)
            .color(theme::MUTED)
            .wrapping(text::Wrapping::None),
    )
    .width(Fill)
    .clip(true)
    .into()
}

/// A line about something that isn't there yet: dimmer than [`muted_line`].
pub fn faint_line<'a>(content: impl text::IntoFragment<'a>, size: f32) -> Element<'a, Message> {
    container(
        text(content)
            .size(size)
            .color(theme::FAINT)
            .wrapping(text::Wrapping::None),
    )
    .width(Fill)
    .clip(true)
    .into()
}

/// An album in a grid. `here` is the artist whose page it's on, if it's on one.
pub fn album_card<'a>(
    images: &'a Images,
    album: &'a Album,
    size: f32,
    here: Option<&ArtistId>,
) -> Element<'a, Message> {
    let art = cover(
        images,
        album
            .cover_art
            .as_ref()
            .map(|id| ImageKey::cover(id, images::THUMB)),
        size,
    );
    let play = play_buttons(|placement| Message::PlayAlbum(album.id.clone(), placement));
    let controls = art_controls(size, theme::RADIUS, play, None);
    let subtitle = artist_line(
        credits(&album.artists, here),
        album.year.map(|year| year.to_string()),
        12.0,
        Ink::Muted,
    );
    let card: Element<'a, Message> = button(
        column![
            hover(art, controls),
            column![line(&album.name, 14.0), subtitle].spacing(2)
        ]
        .spacing(8)
        .width(size),
    )
    .padding(0)
    .style(theme::flat(false))
    .on_press(Message::Navigate(Route::Album(album.id.clone())))
    .into();
    item(card, Target::Album(album.clone()))
}

/// A playlist in a grid: its cover (the server's mosaic), name, size, and owner if not yours.
pub fn playlist_card<'a>(
    images: &'a Images,
    playlist: &'a music_core::Playlist,
    size: f32,
) -> Element<'a, Message> {
    let art = cover(
        images,
        playlist
            .cover_art
            .as_ref()
            .map(|id| ImageKey::cover(id, images::THUMB)),
        size,
    );
    let play = play_buttons(|placement| Message::PlayPlaylist(playlist.id.clone(), placement));
    let controls = art_controls(size, theme::RADIUS, play, None);
    let mut subtitle = crate::format::count(playlist.song_count, "song", "songs");
    if !playlist.editable
        && let Some(owner) = &playlist.owner
    {
        subtitle = format!("{subtitle} · {owner}");
    }
    let card: Element<'a, Message> = button(
        column![
            hover(art, controls),
            column![line(&playlist.name, 14.0), muted_line(subtitle, 12.0)].spacing(2)
        ]
        .spacing(8)
        .width(size),
    )
    .padding(0)
    .style(theme::flat(false))
    .on_press(Message::Navigate(Route::Playlist(playlist.id.clone())))
    .into();
    with_menu(card, Target::Playlist(playlist.clone()))
}

/// What a button over a card's art says in its tooltip, and does.
#[derive(Debug, Clone)]
pub struct ArtButton {
    pub tip: &'static str,
    pub message: Message,
}

/// "Play next", "play" and "add to queue" for something in the library.
fn play_buttons(play: impl Fn(Placement) -> Message) -> [ArtButton; 3] {
    [
        ("Play next", Placement::Next),
        ("Play", Placement::Now),
        ("Add to queue", Placement::Last),
    ]
    .map(|(tip, placement)| ArtButton {
        tip,
        message: play(placement),
    })
}

/// Feishin-style controls over a card's art while it's hovered: the art dims and "play next",
/// "play" and "add to queue" sit across its middle at a quarter, half and three quarters of the
/// width. `corner` is one more for the top right.
pub fn art_controls<'a>(
    size: f32,
    radius: f32,
    [next, now, last]: [ArtButton; 3],
    corner: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let primary = (size * 0.25).clamp(32.0, 56.0);
    let secondary = (size * 0.16).clamp(24.0, 36.0);
    let slot = |control| container(control).width(Fill).align_x(Alignment::Center);
    let buttons = row![
        slot(round_button(
            Icon::PlayNext,
            secondary,
            next.tip,
            true,
            Some(next.message)
        )),
        slot(round_button(
            Icon::Play,
            primary,
            now.tip,
            false,
            Some(now.message)
        )),
        slot(round_button(
            Icon::Add,
            secondary,
            last.tip,
            true,
            Some(last.message)
        )),
    ]
    .width(Fill)
    .align_y(Alignment::Center)
    // Three equal slots across the middle 3/4 put the centers at 25%, 50% and 75%.
    .padding([0.0, size / 8.0]);
    let middle = container(buttons)
        .center(Fill)
        .style(theme::art_overlay(radius));
    match corner {
        Some(corner) => stack![
            middle,
            container(corner)
                .width(Fill)
                .align_x(Alignment::End)
                .padding(8)
        ]
        .into(),
        None => middle.into(),
    }
}

/// The small light button for the corner of a card's art. Without a message it's dimmed, and
/// pressing it doesn't press the card behind it either.
pub fn corner_button<'a>(
    kind: Icon,
    tip: &'a str,
    message: Option<Message>,
) -> Element<'a, Message> {
    let enabled = message.is_some();
    let control = round_button(kind, 28.0, tip, true, message);
    if enabled { control } else { opaque(control) }
}

/// A round icon button with a tooltip: the accent play button, or a smaller light one.
fn round_button<'a>(
    kind: Icon,
    diameter: f32,
    tip: &'a str,
    light: bool,
    message: Option<Message>,
) -> Element<'a, Message> {
    let (style, ink): (fn(&iced::Theme, button::Status) -> button::Style, _) = if light {
        (theme::light_round, Some(theme::BACKGROUND))
    } else {
        (theme::primary_round, None)
    };
    let control = button(container(tinted(kind, (diameter * 0.55).round(), ink)).center(Fill))
        .width(diameter)
        .height(diameter)
        .padding(0)
        .style(style)
        .on_press_maybe(message);
    with_tip(control, tip)
}

/// Name something in a tooltip above it.
pub fn with_tip<'a>(
    content: impl Into<Element<'a, Message>>,
    tip: impl text::IntoFragment<'a>,
) -> Element<'a, Message> {
    tip_at(tooltip::Position::Top, content, tip)
}

/// Name something in a tooltip below it, where one above would cover what's being read.
pub fn with_tip_below<'a>(
    content: impl Into<Element<'a, Message>>,
    tip: &'a str,
) -> Element<'a, Message> {
    tip_at(tooltip::Position::Bottom, content, tip)
}

/// Explain something in a tooltip beside it: what it means, and the reasons for it.
pub fn with_reasons<'a>(
    content: impl Into<Element<'a, Message>>,
    meaning: &'a str,
    reasons: &'a [String],
) -> Element<'a, Message> {
    let reasons = reasons
        .iter()
        .map(|reason| text(reason).size(12).color(theme::MUTED).into());
    tooltip(
        content,
        container(column![text(meaning).size(12), column(reasons).spacing(2)].spacing(4))
            .max_width(360)
            .padding([6, 10])
            .style(theme::tooltip),
        tooltip::Position::Left,
    )
    .gap(6)
    .into()
}

fn tip_at<'a>(
    position: tooltip::Position,
    content: impl Into<Element<'a, Message>>,
    tip: impl text::IntoFragment<'a>,
) -> Element<'a, Message> {
    tooltip(
        content,
        container(text(tip).size(12))
            .padding([4, 8])
            .style(theme::tooltip),
        position,
    )
    .gap(6)
    .delay(TOOLTIP_DELAY)
    .into()
}

fn placeholder_card<'a>(size: f32) -> Element<'a, Message> {
    column![
        container(Space::new())
            .center(size)
            .style(theme::placeholder),
        container(Space::new())
            .width(size * 0.7)
            .height(12)
            .style(theme::placeholder),
    ]
    .spacing(10)
    .into()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridMetrics {
    pub columns: usize,
    pub card: f32,
    pub row_height: f32,
}

impl GridMetrics {
    pub fn for_width(width: f32) -> Self {
        let inner = (width - 2.0 * PAGE_PADDING).max(CARD_MIN_WIDTH);
        let columns = ((inner + CARD_GAP) / (CARD_MIN_WIDTH + CARD_GAP))
            .floor()
            .max(1.0) as usize;
        let card = (inner - CARD_GAP * (columns as f32 - 1.0)) / columns as f32;
        Self {
            columns,
            card,
            row_height: card + CARD_TEXT_HEIGHT + CARD_GAP,
        }
    }

    pub fn rows(&self, count: usize) -> usize {
        count.div_ceil(self.columns)
    }

    /// Rows that intersect the viewport, plus overscan.
    pub fn visible_rows(&self, count: usize, scroll: f32, height: f32) -> Range<usize> {
        let rows = self.rows(count);
        let content = rows as f32 * self.row_height + 2.0 * PAGE_PADDING;
        let scroll = reachable_scroll(scroll, content, height);
        // `as usize` saturates, so absurd offsets can't overflow; clamp before adding overscan.
        let first =
            (((scroll - PAGE_PADDING).max(0.0) / self.row_height).floor() as usize).min(rows);
        let last = (((scroll + height) / self.row_height).ceil() as usize).min(rows);
        first.saturating_sub(OVERSCAN_ROWS)..last.saturating_add(OVERSCAN_ROWS).min(rows)
    }

    /// Index just past the last item that's on screen (or about to be).
    pub fn last_visible_item(&self, count: usize, scroll: f32, height: f32) -> usize {
        (self.visible_rows(count, scroll, height).end * self.columns).min(count)
    }
}

/// The offset to window a virtualized list by: the last one its scrollable reported, clamped to
/// how far the content can actually scroll. A scrollable reports nothing while its content fits,
/// so after the content shrinks (a shorter queue, a taller window) the last report can point past
/// the end, and windowing by it would draw only the empty space above the rows.
pub fn reachable_scroll(scroll: f32, content_height: f32, viewport_height: f32) -> f32 {
    scroll.clamp(0.0, (content_height - viewport_height).max(0.0))
}

/// A grid that only builds the cards on screen: thousands of albums scroll smoothly.
/// `card(i, size)` returns `None` for items that aren't loaded yet (drawn as placeholders).
pub fn virtual_grid<'a>(
    page: PageId,
    count: usize,
    scroll: f32,
    card: impl Fn(usize, f32) -> Option<Element<'a, Message>> + 'a,
) -> Element<'a, Message> {
    responsive(move |size: Size| {
        let metrics = GridMetrics::for_width(size.width);
        let visible = metrics.visible_rows(count, scroll, size.height);
        let total_rows = metrics.rows(count);

        let mut rows = column![Space::new().height(visible.start as f32 * metrics.row_height)];
        for r in visible.clone() {
            let mut cells = row![].spacing(CARD_GAP);
            for i in r * metrics.columns..((r + 1) * metrics.columns).min(count) {
                cells = cells
                    .push(card(i, metrics.card).unwrap_or_else(|| placeholder_card(metrics.card)));
            }
            rows = rows.push(container(cells).height(metrics.row_height));
        }
        rows =
            rows.push(Space::new().height((total_rows - visible.end) as f32 * metrics.row_height));

        scrollable(container(rows).padding(PAGE_PADDING).width(Fill))
            .id(MAIN_SCROLL)
            .height(Fill)
            .style(theme::scrollbar)
            .on_scroll(move |viewport| Message::Page(page, PageMessage::Scrolled(viewport)))
            .into()
    })
    .into()
}

/// A page body that scrolls as a whole (detail pages).
pub fn page_scroll<'a>(
    page: PageId,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    scrollable(container(content).padding(PAGE_PADDING).width(Fill))
        .id(MAIN_SCROLL)
        .height(Fill)
        .style(theme::scrollbar)
        .on_scroll(move |viewport| Message::Page(page, PageMessage::Scrolled(viewport)))
        .into()
}

/// An artist's name, and their page if there's one to open.
pub type Credit<'a> = (&'a str, Option<Route>);

/// The artists of something in the library. `here` is the artist whose page they're shown on:
/// a link to it would go nowhere.
pub fn credits<'a>(artists: &'a [ArtistRef], here: Option<&ArtistId>) -> Vec<Credit<'a>> {
    artists
        .iter()
        .map(|artist| {
            let id = artist.id.as_ref().filter(|id| Some(*id) != here);
            (artist.name.as_str(), id.cloned().map(Route::Artist))
        })
        .collect()
}

/// How strongly a line of artists stands out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    /// Names as bright as titles.
    Bright,
    Muted,
    /// For something that isn't there yet.
    Faint,
}

impl Ink {
    /// The color of everything that isn't a link.
    fn plain(self) -> Color {
        match self {
            Ink::Bright | Ink::Muted => theme::MUTED,
            Ink::Faint => theme::FAINT,
        }
    }

    fn link(self) -> fn(&iced::Theme, button::Status) -> button::Style {
        match self {
            Ink::Bright => theme::link,
            Ink::Muted => theme::muted_link,
            Ink::Faint => theme::faint_link,
        }
    }
}

/// "Artist A, Artist B" where each name links to its page.
pub fn artist_links<'a>(artists: Vec<Credit<'a>>, size: f32, ink: Ink) -> Row<'a, Message> {
    names(artists, size, ink, text::Wrapping::default())
}

/// [`artist_links`] on one line that never wraps, with `rest` (a year) after them. Works inside
/// a card or a row that does something else when clicked: a name takes its own clicks.
pub fn artist_line<'a>(
    artists: Vec<Credit<'a>>,
    rest: Option<String>,
    size: f32,
    ink: Ink,
) -> Element<'a, Message> {
    let separator = if artists.is_empty() { "" } else { " · " };
    let mut line = names(artists, size, ink, text::Wrapping::None);
    if let Some(rest) = rest {
        line = line.push(
            text(format!("{separator}{rest}"))
                .size(size)
                .color(ink.plain())
                .wrapping(text::Wrapping::None),
        );
    }
    container(line).width(Fill).clip(true).into()
}

fn names<'a>(
    artists: Vec<Credit<'a>>,
    size: f32,
    ink: Ink,
    wrapping: text::Wrapping,
) -> Row<'a, Message> {
    let mut names = row![].align_y(Alignment::Center);
    for (i, (name, page)) in artists.into_iter().enumerate() {
        if i > 0 {
            names = names.push(text(", ").size(size).color(ink.plain()).wrapping(wrapping));
        }
        let name = text(name).size(size).wrapping(wrapping);
        names = names.push(match page {
            Some(page) => button(name)
                .padding(0)
                .style(ink.link())
                .on_press(Message::Navigate(page))
                .into(),
            None => Element::from(name.color(ink.plain())),
        });
    }
    names
}

pub fn icon_button<'a>(
    icon_kind: Icon,
    size: f32,
    message: Option<Message>,
) -> Element<'a, Message> {
    button(icon(icon_kind, size))
        .padding(6)
        .style(theme::flat(false))
        .on_press_maybe(message)
        .into()
}

/// A flat icon button that names itself in a tooltip.
pub fn icon_tip<'a>(
    icon_kind: Icon,
    size: f32,
    tip: &'a str,
    message: Option<Message>,
) -> Element<'a, Message> {
    with_tip(icon_button(icon_kind, size, message), tip)
}

/// Favorite toggle: a filled accent heart when starred.
pub fn heart_button<'a>(item: LibraryItemId, starred: bool, size: f32) -> Element<'a, Message> {
    let (kind, color) = if starred {
        (Icon::Heart, theme::ACCENT)
    } else {
        (Icon::HeartOutline, theme::MUTED)
    };
    button(tinted(kind, size, Some(color)))
        .padding(6)
        .style(theme::flat(false))
        .on_press(Message::ToggleStar(item, !starred))
        .into()
}

pub fn pill_button<'a>(
    icon_kind: Icon,
    label: &'a str,
    message: Option<Message>,
) -> Element<'a, Message> {
    button(
        row![icon(icon_kind, 16.0), text(label).size(14)]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .padding([8, 16])
    .style(theme::pill)
    .on_press_maybe(message)
    .into()
}

pub fn heading<'a>(title: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    text(title).size(28).font(bold()).into()
}

/// A [`heading`] that stays on one line, for names of any length.
pub fn heading_line<'a>(title: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    let title = text(title).size(28).font(bold());
    container(title.wrapping(text::Wrapping::None))
        .width(Fill)
        .clip(true)
        .into()
}

pub fn section_title<'a>(title: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    text(title).size(18).font(bold()).into()
}

pub fn bold() -> iced::Font {
    iced::Font {
        weight: iced::font::Weight::Bold,
        ..theme::FONT
    }
}

pub fn loading<'a>() -> Element<'a, Message> {
    container(text("Loading…").color(theme::MUTED))
        .center(Fill)
        .into()
}

pub fn failed<'a>(page: PageId, error: &'a str) -> Element<'a, Message> {
    container(
        column![
            text("Something went wrong").size(18),
            text(error).color(theme::MUTED),
            button(text("Try again"))
                .style(theme::pill)
                .padding([8, 16])
                .on_press(Message::Page(page, PageMessage::Retry)),
        ]
        .spacing(12)
        .align_x(Alignment::Center),
    )
    .center(Fill)
    .into()
}

pub fn empty<'a>(message: &'a str) -> Element<'a, Message> {
    container(text(message).color(theme::MUTED).align_x(Alignment::Center))
        .center(Fill)
        .into()
}

/// Artist image for an artist: the library's artist art, else an external image URL.
pub fn artist_image_key(artist: &music_core::Artist, size: u32) -> Option<ImageKey> {
    artist
        .cover_art
        .as_ref()
        .map(|id| ImageKey::cover(id, size))
        .or_else(|| {
            artist
                .image_url
                .as_deref()
                .map(|url| ImageKey::url(url, size))
        })
}

pub fn artist_card<'a>(
    images: &'a Images,
    artist: &'a music_core::Artist,
    size: f32,
) -> Element<'a, Message> {
    let subtitle = artist.album_count.map_or(String::new(), |n| {
        crate::format::count(n, "album", "albums")
    });
    let art = portrait(images, artist_image_key(artist, images::THUMB), size);
    let play = play_buttons(|placement| Message::PlayArtist(artist.id.clone(), placement));
    let controls = art_controls(size, size / 2.0, play, None);
    let card: Element<'a, Message> = button(
        column![
            hover(art, controls),
            column![line(&artist.name, 14.0), muted_line(subtitle, 12.0)]
                .spacing(2)
                .align_x(Alignment::Center),
        ]
        .spacing(8)
        .width(size)
        .align_x(Alignment::Center),
    )
    .padding(0)
    .style(theme::flat(false))
    .on_press(Message::Navigate(Route::Artist(artist.id.clone())))
    .into();
    item(card, Target::Artist(artist.clone()))
}

/// Fixed-size cards that wrap onto new lines (artist page sections, search results).
pub fn card_wrap<'a>(
    cards: impl IntoIterator<Item = Element<'a, Message>>,
) -> Element<'a, Message> {
    row(cards)
        .spacing(CARD_GAP)
        .wrap()
        .vertical_spacing(CARD_GAP)
        .into()
}

/// A single row of cards that scrolls sideways (home page carousels).
pub fn carousel<'a>(cards: impl IntoIterator<Item = Element<'a, Message>>) -> Element<'a, Message> {
    scrollable(row(cards).spacing(CARD_GAP).padding(iced::Padding {
        bottom: 12.0,
        ..iced::Padding::ZERO
    }))
    .direction(scrollable::Direction::Horizontal(
        scrollable::Scrollbar::new().width(6).scroller_width(6),
    ))
    .style(theme::scrollbar)
    .into()
}

pub const SONG_ROW_HEIGHT: f32 = 56.0;

/// What the rows of a page's songs have in common.
#[derive(Clone, Copy)]
pub struct SongRows<'a> {
    pub page: PageId,
    pub images: &'a Images,
    pub playing: Option<&'a SongId>,
    pub selection: &'a Selection,
    pub held: &'a Held,
}

impl<'a> SongRows<'a> {
    pub fn is_playing(&self, song: &Song) -> bool {
        self.playing == Some(&song.id)
    }

    /// How row `index` looks when it's playing or selected.
    pub fn style(
        &self,
        index: usize,
        song: &Song,
    ) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
        let selected = self.selection.has_song(self.page, index, &song.id);
        theme::row(self.is_playing(song), selected)
    }

    /// Row `index`, with its menu, to be dragged or selected.
    pub fn item(
        &self,
        index: usize,
        content: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let page = self.page;
        let target = Target::PageSong { page, index };
        let content = drag::pickable(content, target.clone(), self.held.clone());
        item(content, target)
    }
}

/// A song in a general list (songs page, search, top songs): cover, title, artists, album.
/// `here` is the artist whose page it's on, if it's on one.
pub fn song_row<'a>(
    rows: SongRows<'a>,
    index: usize,
    song: &'a Song,
    here: Option<&ArtistId>,
) -> Element<'a, Message> {
    let page = rows.page;
    let number: Element<'a, Message> = if rows.is_playing(song) {
        tinted(Icon::Note, 16.0, Some(theme::ACCENT)).into()
    } else {
        text(index + 1).size(13).color(theme::MUTED).into()
    };
    let album: Element<'a, Message> = match (&song.album, &song.album_id) {
        (Some(name), Some(id)) => button(muted_line(name, 13.0))
            .padding(0)
            .style(theme::muted_link)
            .on_press(Message::Navigate(Route::Album(id.clone())))
            .into(),
        (Some(name), None) => muted_line(name, 13.0),
        _ => Space::new().into(),
    };
    let main = button(
        row![
            container(number).width(36).align_x(Alignment::Center),
            cover(
                rows.images,
                song.cover_art
                    .as_ref()
                    .map(|id| ImageKey::cover(id, images::TINY)),
                40.0
            ),
            column![
                line(&song.title, 14.0),
                artist_line(credits(&song.artists, here), None, 12.0, Ink::Muted)
            ]
            .spacing(2)
            .width(Length::FillPortion(3)),
            container(album).width(Length::FillPortion(2)),
            text(song.duration.map_or(String::new(), crate::format::clock))
                .size(13)
                .color(theme::MUTED)
                .width(48),
        ]
        .spacing(12)
        .height(Fill)
        .align_y(Alignment::Center),
    )
    .height(SONG_ROW_HEIGHT)
    .width(Fill)
    .padding([0, 8])
    .style(rows.style(index, song))
    .on_press(Message::Page(page, PageMessage::PlayFrom(index)));

    let entry = row![
        main,
        icon_button(
            Icon::PlayNext,
            16.0,
            Some(Message::Page(
                page,
                PageMessage::QueueOne(index, Placement::Next)
            ))
        ),
        icon_button(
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
    rows.item(index, entry)
}

/// Right-clicking `content` opens the menu for `target`.
pub fn with_menu<'a>(
    content: impl Into<Element<'a, Message>>,
    target: Target,
) -> Element<'a, Message> {
    mouse_area(content)
        .on_right_press(Message::OpenMenu(target))
        .into()
}

/// A song, album or artist from the library: it has a menu, and can be dragged into a playlist.
pub fn item<'a>(content: impl Into<Element<'a, Message>>, target: Target) -> Element<'a, Message> {
    drag::handle(with_menu(content, target.clone()), target)
}

/// A windowed list of fixed-height rows inside the page's main scrollable.
pub fn virtual_list<'a>(
    page: PageId,
    count: usize,
    row_height: f32,
    scroll: f32,
    item: impl Fn(usize) -> Option<Element<'a, Message>> + 'a,
) -> Element<'a, Message> {
    virtual_list_with_header(page, (0.0, || None), count, row_height, scroll, item, None)
}

/// [`virtual_list`] under a header that scrolls away with the rows. The header (built by the
/// function) is given exactly its height, so where each row sits stays known.
pub fn virtual_list_with_header<'a>(
    page: PageId,
    (header_height, header): (f32, impl Fn() -> Option<Element<'a, Message>> + 'a),
    count: usize,
    row_height: f32,
    scroll: f32,
    item: impl Fn(usize) -> Option<Element<'a, Message>> + 'a,
    reorder: Option<reorder::Options>,
) -> Element<'a, Message> {
    responsive(move |size: Size| {
        let content_height = header_height + count as f32 * row_height;
        let scroll = reachable_scroll(scroll, content_height, size.height);
        // How far the viewport's top and bottom reach into the rows.
        let top = (scroll - header_height).max(0.0);
        let bottom = (scroll + size.height - header_height).max(0.0);
        let first = ((top / row_height) as usize).min(count).saturating_sub(8);
        let last = ((bottom / row_height).ceil() as usize)
            .saturating_add(8)
            .min(count);
        let first = first.min(last);
        let mut rows = column![];
        if let Some(header) = header() {
            rows = rows.push(container(header).height(header_height));
        }
        rows = rows.push(Space::new().height(first as f32 * row_height));
        for i in first..last {
            rows = rows.push(
                container(item(i).unwrap_or_else(|| {
                    container(Space::new())
                        .width(Fill)
                        .height(row_height - 16.0)
                        .style(theme::placeholder)
                        .into()
                }))
                .height(row_height)
                .align_y(Alignment::Center),
            );
        }
        rows = rows.push(Space::new().height((count - last) as f32 * row_height));
        let list = scrollable(container(rows).padding([0.0, PAGE_PADDING]).width(Fill))
            .id(MAIN_SCROLL)
            .height(Fill)
            .style(theme::scrollbar)
            .on_scroll(move |viewport| Message::Page(page, PageMessage::Scrolled(viewport)));
        match &reorder {
            Some(options) => reorder::zone(
                list,
                options.clone(),
                reorder::Geometry {
                    scroll,
                    header: header_height,
                    row_height,
                    count,
                    inset: PAGE_PADDING,
                },
            ),
            None => list.into(),
        }
    })
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_columns_fill_the_width() {
        let metrics = GridMetrics::for_width(1000.0);
        assert_eq!(metrics.columns, 5);
        let used = metrics.card * 5.0 + CARD_GAP * 4.0 + 2.0 * PAGE_PADDING;
        assert!((used - 1000.0).abs() < 0.01);
        // Narrower than one card still gives one column.
        assert_eq!(GridMetrics::for_width(100.0).columns, 1);
    }

    #[test]
    fn artists_link_to_their_pages() {
        let artist = |id: Option<&str>, name: &str| ArtistRef {
            id: id.map(ArtistId::from),
            name: name.into(),
            mbid: None,
        };
        let artists = [
            artist(Some("a"), "First"),
            artist(None, "Unknown"),
            artist(Some("b"), "Second"),
        ];
        let page = |id: &str| Some(Route::Artist(ArtistId::from(id)));
        assert_eq!(
            credits(&artists, None),
            [
                ("First", page("a")),
                ("Unknown", None),
                ("Second", page("b"))
            ]
        );
        // On First's own page, only the others lead somewhere.
        assert_eq!(
            credits(&artists, Some(&ArtistId::from("a"))),
            [("First", None), ("Unknown", None), ("Second", page("b"))]
        );
    }

    #[test]
    fn visible_rows_are_windowed() {
        let metrics = GridMetrics::for_width(1000.0);
        let count = 5000;
        let top = metrics.visible_rows(count, 0.0, 800.0);
        assert_eq!(top.start, 0);
        assert!(top.end < 10);
        let middle = metrics.visible_rows(count, metrics.row_height * 300.0, 800.0);
        assert!(middle.start >= 297 && middle.end <= 310, "{middle:?}");
        let end = metrics.visible_rows(count, f32::MAX / 2.0, 800.0);
        assert_eq!(end.end, metrics.rows(count));
    }

    #[test]
    fn stale_scroll_past_the_content_still_shows_rows() {
        // Scrolled far down, then the content shrank to fit: no new offset gets reported.
        let metrics = GridMetrics::for_width(1000.0);
        assert_eq!(metrics.visible_rows(20, 5000.0, 1200.0), 0..4);
        // Still taller than the window: window from the furthest reachable offset.
        assert_eq!(reachable_scroll(5000.0, 30.0 * 56.0, 800.0), 880.0);
        assert_eq!(reachable_scroll(5000.0, 5.0 * 56.0, 800.0), 0.0);
        assert_eq!(reachable_scroll(300.0, 30.0 * 56.0, 800.0), 300.0);
    }
}
