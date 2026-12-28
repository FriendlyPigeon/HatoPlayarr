//! The playing song over the whole window, to look at from further away: its cover, large, with
//! the synced lyrics beside it. The player bar stays below, and Escape closes it.

use iced::widget::{Space, button, column, container, image, opaque, responsive, row, stack, text};
use iced::{Alignment, ContentFit, Element, Fill, Size, window};
use music_core::{LibraryItemId, Song};

use crate::app::{App, Message};
use crate::icons::Icon;
use crate::images::{self, ImageKey, Images};
use crate::lyrics;
use crate::menu::Target;
use crate::router::Route;
use crate::theme;
use crate::widgets::{self, Ink, artist_links, credits};

/// Space around the cover and the lyrics.
const PADDING: f32 = 40.0;
/// From this width on, the lyrics go beside the cover instead of below it.
const BESIDE_FROM: f32 = 820.0;
const TITLE_SIZE: f32 = 32.0;
const TITLE_LINE: f32 = TITLE_SIZE * 1.3;
/// What's below the cover, apart from the title.
const DETAILS_HEIGHT: f32 = 124.0;
const COVER: std::ops::RangeInclusive<f32> = 96.0..=960.0;

#[derive(Debug, Clone)]
pub enum Event {
    Open,
    Close,
    /// Make the window cover the whole screen, or put it back.
    WholeScreen,
    /// What the window is like now, to do the above.
    Mode(window::Id, window::Mode),
}

#[derive(Debug)]
pub struct State {
    pub open: bool,
    /// Show lyrics when there are any.
    pub lyrics: bool,
    /// The window was made to cover the screen from here, so closing puts it back.
    pub whole_screen: bool,
    /// The cover at full size, which is only kept while it's shown.
    pub cover: Option<ImageKey>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            lyrics: true,
            whole_screen: false,
            cover: None,
        }
    }
}

/// How the cover, the song's details and the lyrics share the window.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Arrangement {
    /// The lyrics are beside the cover, not below it.
    beside: bool,
    cover: f32,
    /// How wide the part with the cover is.
    width: f32,
}

impl Arrangement {
    fn fit(window: Size, lyrics: bool, title: &str) -> Self {
        let beside = lyrics && window.width >= BESIDE_FROM;
        let width = if beside {
            window.width * 0.46
        } else {
            window.width
        };
        let inner = width - 2.0 * PADDING;
        // A guess, as it depends on the font: long titles take a second line.
        let long = title.chars().count() as f32 * TITLE_SIZE * 0.6 > inner;
        let details = DETAILS_HEIGHT + if long { 2.0 } else { 1.0 } * TITLE_LINE;
        let height = if lyrics && !beside {
            window.height * 0.35
        } else {
            window.height - 2.0 * PADDING - details
        };
        Self {
            beside,
            cover: inner.min(height).clamp(*COVER.start(), *COVER.end()),
            width,
        }
    }
}

pub fn view(app: &App) -> Element<'_, Message> {
    let state = &app.now_playing;
    let playing = app
        .snapshot
        .current()
        .and_then(|item| Some((item.uid, item.song()?)));
    let tint = playing
        .and_then(|(_, song)| cover(&app.images, state, song))
        .and_then(images::mood);
    let content: Element<'_, Message> = match playing {
        Some((uid, song)) => {
            let lyrics = state.lyrics && app.lyrics.expected();
            responsive(move |size| arranged(app, uid, song, lyrics, size)).into()
        }
        None => widgets::empty("Nothing is playing."),
    };

    let (screen, tip) = if state.whole_screen {
        (Icon::ExitFullScreen, "Back to a window (F11)")
    } else {
        (Icon::FullScreen, "Fill the screen (F11)")
    };
    let event = |event| Some(Message::NowPlaying(event));
    let corner = row![
        widgets::with_tip_below(
            widgets::icon_button(screen, 20.0, event(Event::WholeScreen)),
            tip
        ),
        widgets::with_tip_below(
            widgets::icon_button(Icon::Close, 20.0, event(Event::Close)),
            "Close (Esc)"
        ),
    ]
    .spacing(4);
    opaque(
        stack![
            container(content)
                .center(Fill)
                .style(theme::now_playing(tint)),
            container(corner)
                .width(Fill)
                .align_x(Alignment::End)
                .padding(12),
        ]
        .width(Fill)
        .height(Fill),
    )
}

fn arranged<'a>(
    app: &'a App,
    uid: u64,
    song: &'a Song,
    lyrics: bool,
    size: Size,
) -> Element<'a, Message> {
    let fit = Arrangement::fit(size, lyrics, &song.title);
    let art = widgets::with_menu(
        big_cover(&app.images, &app.now_playing, song, fit.cover),
        Target::QueueItem(uid),
    );
    let mut about = column![art, Space::new().height(24), details(app, song)]
        .align_x(Alignment::Center)
        .width(Fill);
    if !lyrics
        && let Some(note) = app
            .now_playing
            .lyrics
            .then(|| app.lyrics.problem())
            .flatten()
    {
        about = about.push(text(note).size(13).color(theme::FAINT));
    }
    let about = container(about).padding(PADDING).width(fit.width);
    if !lyrics {
        return about.center_y(Fill).clip(true).into();
    }
    let words = lyrics::big(&app.lyrics);
    if fit.beside {
        row![
            about.center_y(Fill).clip(true),
            // Clear of the buttons in the corner.
            container(words).padding(iced::Padding {
                top: 56.0,
                right: PADDING,
                ..iced::Padding::ZERO
            }),
        ]
        .into()
    } else {
        column![about, words].into()
    }
}

/// The song's cover, as large as it's there by now.
fn cover<'a>(images: &'a Images, state: &State, song: &Song) -> Option<&'a image::Handle> {
    let id = song.cover_art.as_ref()?;
    let full = state.cover.as_ref().and_then(|key| images.get(key));
    full.or_else(|| images.get(&ImageKey::cover(id, images::THUMB)))
        .or_else(|| images.get(&ImageKey::cover(id, images::TINY)))
}

fn big_cover<'a>(
    images: &'a Images,
    state: &State,
    song: &'a Song,
    size: f32,
) -> Element<'a, Message> {
    match cover(images, state, song) {
        Some(handle) => image(handle.clone())
            .width(size)
            .height(size)
            .content_fit(ContentFit::Contain)
            .border_radius(theme::RADIUS * 2.0)
            .into(),
        None => widgets::cover(images, None, size),
    }
}

/// Title, artists and album, centered under the cover.
fn details<'a>(app: &App, song: &'a Song) -> Element<'a, Message> {
    let title = button(
        text(&song.title)
            .size(TITLE_SIZE)
            .font(widgets::bold())
            .width(Fill)
            .align_x(Alignment::Center),
    )
    .width(Fill)
    .padding(0)
    .style(theme::link)
    .on_press_maybe(album_page(song));
    let artists = artist_links(credits(&song.artists, None), 18.0, Ink::Bright);
    let year = song.year.map(|year| year.to_string());
    let album: Vec<&str> = [song.album.as_deref(), year.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    let item = LibraryItemId::Song(song.id.clone());
    let starred = app.is_starred(&item, song.starred);
    column![
        container(title).max_height(2.0 * TITLE_LINE).clip(true),
        container(artists).center_x(Fill).clip(true),
        container(
            text(album.join("  ·  "))
                .size(14)
                .color(theme::MUTED)
                .wrapping(text::Wrapping::None)
        )
        .center_x(Fill)
        .clip(true),
        widgets::heart_button(item, starred, 22.0),
    ]
    .spacing(6)
    .align_x(Alignment::Center)
    .into()
}

pub fn album_page(song: &Song) -> Option<Message> {
    let album = song.album_id.clone()?;
    Some(Message::Navigate(Route::Album(album)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_fits() {
        let title = "Song";
        let fit = |width, height, lyrics| Arrangement::fit(Size::new(width, height), lyrics, title);
        // A 1080p screen, less the player bar.
        let wide = fit(1920.0, 992.0, true);
        assert!(wide.beside && wide.cover > 700.0, "{wide:?}");
        assert!(!fit(1920.0, 992.0, false).beside);
        assert!(!fit(700.0, 992.0, true).beside);

        for width in (320..3840).step_by(40) {
            for height in (400..2160).step_by(40) {
                let window = Size::new(width as f32, height as f32);
                for lyrics in [true, false] {
                    let fit = Arrangement::fit(window, lyrics, title);
                    assert!(
                        fit.cover + 2.0 * PADDING <= fit.width,
                        "{window:?}: {fit:?}"
                    );
                    let used = fit.cover + DETAILS_HEIGHT + TITLE_LINE + 2.0 * PADDING;
                    assert!(used <= window.height, "{window:?}: {fit:?}");
                }
            }
        }
        // A title that needs two lines leaves less for the cover.
        let long = Arrangement::fit(Size::new(1920.0, 992.0), true, &"Long title ".repeat(8));
        assert!(long.cover < wide.cover);
    }
}
