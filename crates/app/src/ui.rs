//! The persistent chrome around routed pages: sidebar, player bar, the side bar with the queue,
//! lyrics and suggestions, and toasts.

use std::time::{Duration, Instant};

use iced::widget::{
    Space, button, column, container, hover, mouse_area, responsive, rich_text, row, scrollable,
    slider, span, text, text_input,
};
use iced::{Alignment, Element, Fill, Length, Size, mouse};
use music_core::{LibraryItemId, Song};
use player::{
    Content, Origin, PlaybackStatus, PlayerCommand, QueueItem, Repeat, Sleep, WaitingAlbum,
    WaitingTrack,
};

use crate::app::{Acquire, App, Message, PlaylistMessage, SEARCH_INPUT, Toast};
use crate::drag;
use crate::format;
use crate::icons::{Icon, icon, tinted};
use crate::images::{self, ImageKey};
use crate::lyrics;
use crate::menu::Target;
use crate::now_playing;
use crate::panels::{self, Panel};
use crate::reorder::{self, ListId};
use crate::router::Route;
use crate::screens::lidarr::{artist_route, credit};
use crate::screens::settings::FormMessage;
use crate::suggestions::Status;
use crate::theme;
use crate::waiting;
use crate::widgets::{self, Ink, artist_line, cover, credits, icon_button};

pub const SIDEBAR_WIDTH: f32 = 220.0;
const NAV_SPACING: f32 = 4.0;
/// A sidebar entry and the space below it.
const NAV_HEIGHT: f32 = 36.0 + NAV_SPACING;
/// About three playlists.
const PLAYLISTS_MIN_HEIGHT: f32 = 90.0;
const QUEUE_ROW_HEIGHT: f32 = 56.0;
/// Padding either side of the queue's rows.
const QUEUE_INSET: f32 = 8.0;
/// The queue list's scrollable, for auto-scrolling during a drag.
pub const QUEUE_SCROLL: &str = "queue";
/// The same, for the playlists in the sidebar.
pub const PLAYLISTS_SCROLL: &str = "playlists";

pub fn sidebar(app: &App) -> Element<'_, Message> {
    let history = row![
        icon_button(
            Icon::Back,
            18.0,
            app.router.can_go_back().then_some(Message::Back)
        ),
        icon_button(
            Icon::Forward,
            18.0,
            app.router.can_go_forward().then_some(Message::Forward)
        ),
    ]
    .spacing(4);

    let mut items = column![history, Space::new().height(8)].spacing(4);
    if app.library.is_some() {
        let search = text_input("Search  (Ctrl+K)", &app.search)
            .id(SEARCH_INPUT)
            .on_input(Message::SearchInput)
            .on_submit(Message::SearchSubmit)
            .style(theme::input)
            .padding([7, 10]);
        items = items.push(search).push(Space::new().height(8));
    }
    items = items
        .push(responsive(|size| sidebar_pages(app, size.height)))
        .push(nav(app, Icon::Settings, "Settings", Route::Settings, None));

    container(items.padding(12))
        .width(SIDEBAR_WIDTH)
        .height(Fill)
        .style(theme::sidebar)
        .into()
}

/// The pages, with the playlists' names in the space left below them.
fn sidebar_pages(app: &App, height: f32) -> Element<'_, Message> {
    let mut pages: Vec<Element<'_, Message>> = Vec::new();
    let page = |kind, label, route| nav(app, kind, label, route, None);
    if app.library.is_some() {
        pages.extend([
            page(Icon::Home, "Home", Route::Home),
            page(Icon::Album, "Albums", Route::Albums),
            page(Icon::Artist, "Artists", Route::Artists),
            page(Icon::Note, "Songs", Route::Songs),
            page(Icon::Genre, "Genres", Route::Genres),
            page(Icon::Heart, "Favorites", Route::Favorites),
        ]);
    }
    if app.lidarr.is_some() {
        pages.push(page(Icon::Monitored, "Wanted", Route::Wanted));
        pages.push(nav(
            app,
            Icon::Activity,
            "Activity",
            Route::Activity,
            downloads_badge(app),
        ));
    }
    if app.library.is_some() {
        pages.push(page(Icon::Playlist, "Playlists", Route::Playlists));
    }
    let spare = height - pages.len() as f32 * NAV_HEIGHT;
    let pages = column(pages).spacing(NAV_SPACING);
    let playlists = sidebar_playlists(app);
    let list = |content| {
        let list = scrollable(content)
            .id(PLAYLISTS_SCROLL)
            .height(Fill)
            .style(theme::scrollbar);
        drag::edges(list, carries_songs(app))
    };
    if spare >= PLAYLISTS_MIN_HEIGHT {
        column![pages, list(playlists)].spacing(NAV_SPACING).into()
    } else {
        // Too low a window for the playlists to scroll by themselves.
        list(column![pages, playlists].spacing(NAV_SPACING).into())
    }
}

/// A page's entry in the sidebar.
fn nav<'a>(
    app: &App,
    kind: Icon,
    label: &'a str,
    route: Route,
    badge: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let selected = app.router.current_route().map(Route::section).as_ref() == Some(&route);
    let mut content = row![
        tinted(kind, 20.0, selected.then_some(theme::ACCENT)),
        text(label).size(14)
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if let Some(badge) = badge {
        content = content.push(Space::new().width(Fill)).push(badge);
    }
    button(content)
        .width(Fill)
        .padding([8, 12])
        .style(theme::nav(selected))
        .on_press(Message::Navigate(route))
        .into()
}

/// How many downloads there are, in orange when one needs attention.
fn downloads_badge(app: &App) -> Option<Element<'static, Message>> {
    let (count, attention) = app.downloads.count()?;
    let color = if attention {
        theme::WARNING
    } else {
        theme::ACCENT
    };
    Some(
        container(text(count).size(11))
            .padding([2, 8])
            .style(theme::badge(color))
            .into(),
    )
}

/// Whether something is being dragged that can go in a playlist or the queue.
fn carries_songs(app: &App) -> bool {
    app.drag.as_ref().is_some_and(|drag| drag.songs.is_some())
}

/// The playlists by name, for under "Playlists". Songs, albums and artists can be dropped on the
/// ones the user can change; the others are dimmed meanwhile.
fn sidebar_playlists(app: &App) -> Element<'_, Message> {
    let current = app.router.current_route();
    let dropping = carries_songs(app);
    let mut names = column![].spacing(2);
    for playlist in app.playlists.iter().flatten() {
        let route = Route::Playlist(playlist.id.clone());
        let selected = current == Some(&route);
        let takes = playlist.editable;
        let name = if dropping && !takes {
            widgets::faint_line(&playlist.name, 13.0)
        } else {
            widgets::line(&playlist.name, 13.0)
        };
        let entry = widgets::with_menu(
            button(name)
                .width(Fill)
                // Indented to line up with the nav labels, past their icons.
                .padding(iced::Padding {
                    top: 6.0,
                    right: 12.0,
                    bottom: 6.0,
                    left: 44.0,
                })
                .style(theme::nav(selected))
                // Nothing to light up for where it can't go.
                .on_press_maybe((!dropping || takes).then_some(Message::Navigate(route))),
            Target::Playlist(playlist.clone()),
        );
        names = names.push(drag::playlist(
            entry,
            playlist.id.clone(),
            dropping && takes,
        ));
    }
    names.into()
}

/// The cover in the player bar.
const COVER_SIZE: f32 = 56.0;
/// Space between the player bar's three parts.
const BAR_SPACING: f32 = 16.0;

/// What the right end of the player bar shows. Its buttons always stay; the volume slider and
/// the "Auto DJ" text make room for them in narrow windows.
#[derive(Debug, PartialEq)]
struct BarEnd {
    width: f32,
    auto_dj_text: bool,
    volume_slider: Option<f32>,
}

impl BarEnd {
    const BUTTON: f32 = 32.0;
    const AUTO_DJ: f32 = 38.0;
    /// With room to spare, as fonts differ.
    const AUTO_DJ_TEXT: f32 = 54.0;
    const SPACING: f32 = 8.0;
    const SLIDER: f32 = 110.0;
    /// Auto DJ, sleep timer, mute, lyrics and queue.
    const BUTTONS: f32 = Self::AUTO_DJ + 4.0 * (Self::SPACING + Self::BUTTON);
    /// From this width on, the volume slider gets room even if that's more than this end's share.
    const SLIDER_FROM: f32 = 800.0;

    /// In a player bar whose contents are `bar` wide.
    fn fit(bar: f32) -> Self {
        // The parts share the bar 3:4:3, until this one needs more.
        let least = if bar >= Self::SLIDER_FROM {
            Self::BUTTONS + Self::SPACING + 80.0
        } else {
            Self::BUTTONS
        };
        let width = ((bar - 2.0 * BAR_SPACING) * 0.3).max(least);
        let spare = width - Self::BUTTONS - Self::SPACING;
        let slider =
            |room: f32, least: f32| (room >= least).then(|| room.min(Self::SLIDER).floor());
        let beside_text = slider(spare - Self::AUTO_DJ_TEXT, 70.0);
        Self {
            width,
            auto_dj_text: beside_text.is_some(),
            volume_slider: beside_text.or_else(|| slider(spare, 40.0)),
        }
    }
}

pub fn player_bar(app: &App) -> Element<'_, Message> {
    container(responsive(|size| player_bar_contents(app, size.width)))
        .padding([10, 16])
        .height(88)
        .width(Fill)
        .style(theme::player_bar)
        .into()
}

fn player_bar_contents(app: &App, width: f32) -> Element<'_, Message> {
    let snapshot = &app.snapshot;
    let current = snapshot.current();
    let control = |command: PlayerCommand| Some(Message::Control(command));
    let has_queue = snapshot.queue.has_songs();

    // Left: what's playing, or what comes next while the large view shows what's playing.
    let now_playing: Element<'_, Message> = match current.map(|item| (item, item.song())) {
        _ if app.now_playing.open => up_next(app),
        Some((item, Some(song))) => {
            let title = button(widgets::line(&song.title, 14.0))
                .padding(0)
                .style(theme::link)
                .on_press_maybe(now_playing::album_page(song));
            let art = hover(
                bar_cover(app, song),
                widgets::with_tip(
                    mouse_area(
                        container(tinted(Icon::Enlarge, 24.0, Some(theme::TEXT)))
                            .center(COVER_SIZE)
                            .style(theme::art_overlay(theme::RADIUS)),
                    )
                    .interaction(mouse::Interaction::Pointer)
                    .on_press(Message::NowPlaying(now_playing::Event::Open)),
                    "Full-screen view (F)",
                ),
            );
            let row = row![
                art,
                column![
                    title,
                    artist_line(credits(&song.artists, None), None, 12.0, Ink::Bright)
                ]
                .spacing(4),
                widgets::heart_button(
                    LibraryItemId::Song(song.id.clone()),
                    app.is_starred(&LibraryItemId::Song(song.id.clone()), song.starred),
                    18.0,
                ),
            ]
            .spacing(12)
            .align_y(Alignment::Center);
            widgets::item(row, Target::QueueItem(item.uid))
        }
        _ => Space::new().into(),
    };

    // Center: transport and seek bar.
    let playing = snapshot.status == PlaybackStatus::Playing;
    let shuffled = snapshot.queue.is_shuffled();
    let repeat = snapshot.queue.repeat();
    let transport = row![
        button(tinted(
            Icon::Shuffle,
            18.0,
            Some(if shuffled {
                theme::ACCENT
            } else {
                theme::MUTED
            })
        ))
        .padding(6)
        .style(theme::flat(shuffled))
        .on_press(Message::Control(PlayerCommand::SetShuffle(!shuffled))),
        icon_button(
            Icon::Previous,
            22.0,
            has_queue.then_some(Message::Control(PlayerCommand::Previous))
        ),
        button(icon(if playing { Icon::Pause } else { Icon::Play }, 24.0))
            .padding(8)
            .style(theme::primary_round)
            .on_press_maybe(
                has_queue
                    .then(|| control(PlayerCommand::TogglePause))
                    .flatten()
            ),
        icon_button(
            Icon::Next,
            22.0,
            has_queue.then_some(Message::Control(PlayerCommand::Next))
        ),
        button(tinted(
            if repeat == Repeat::One {
                Icon::RepeatOne
            } else {
                Icon::Repeat
            },
            18.0,
            Some(if repeat == Repeat::Off {
                theme::MUTED
            } else {
                theme::ACCENT
            })
        ))
        .padding(6)
        .style(theme::flat(repeat != Repeat::Off))
        .on_press(Message::Control(PlayerCommand::SetRepeat(repeat.cycle()))),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let duration = app.duration.map_or(0.0, |d| d.as_secs_f32());
    let position = app
        .seek_preview
        .unwrap_or(app.position.as_secs_f32())
        .min(duration);
    let seek = row![
        text(format::clock(std::time::Duration::from_secs_f32(position)))
            .size(12)
            .color(theme::MUTED)
            .width(48)
            .align_x(Alignment::End),
        slider(0.0..=duration.max(0.1), position, Message::SeekPreview)
            .on_release(Message::SeekCommit)
            .step(0.5_f32)
            .style(theme::seek_slider),
        text(app.duration.map_or("0:00".into(), format::clock))
            .size(12)
            .color(theme::MUTED)
            .width(48),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    // Right: Auto DJ, sleep timer, volume, lyrics, queue.
    let end = BarEnd::fit(width);
    let auto_dj = snapshot.auto_dj.enabled;
    let volume = app.volume_preview.unwrap_or(snapshot.volume);
    let muted = snapshot.muted;
    let side_open = app.side_open && !app.now_playing.open;
    let lyrics_open = app.lyrics_visible();
    let extras = row![
        button(
            row![
                tinted(
                    Icon::AutoDj,
                    18.0,
                    Some(if auto_dj { theme::ACCENT } else { theme::MUTED })
                ),
                end.auto_dj_text
                    .then(|| text("Auto DJ").size(12).wrapping(text::Wrapping::None))
            ]
            .spacing(6)
            .align_y(Alignment::Center)
        )
        .padding([6, 10])
        .style(theme::flat(auto_dj))
        .on_press(Message::Settings(FormMessage::AutoDj(!auto_dj))),
        sleep_button(snapshot.sleep),
        button(tinted(
            if muted || volume == 0.0 {
                Icon::VolumeOff
            } else {
                Icon::Volume
            },
            20.0,
            None
        ))
        .padding(6)
        .style(theme::flat(false))
        .on_press(Message::Control(PlayerCommand::SetMuted(!muted))),
        end.volume_slider.map(|width| {
            slider(0.0..=1.0, volume, Message::VolumePreview)
                .on_release(Message::VolumeCommit)
                .step(0.01_f32)
                .width(width)
                .style(theme::seek_slider)
        }),
        button(tinted(
            Icon::Lyrics,
            20.0,
            Some(if lyrics_open {
                theme::ACCENT
            } else {
                theme::MUTED
            })
        ))
        .padding(6)
        .style(theme::flat(lyrics_open))
        .on_press(Message::ToggleLyrics),
        button(tinted(
            Icon::Queue,
            20.0,
            Some(if side_open {
                theme::ACCENT
            } else {
                theme::MUTED
            })
        ))
        .padding(6)
        .style(theme::flat(side_open))
        .on_press(Message::ToggleSide),
    ]
    .spacing(BarEnd::SPACING)
    .align_y(Alignment::Center);

    row![
        container(now_playing).width(Length::FillPortion(3)),
        column![transport, seek]
            .spacing(4)
            .align_x(Alignment::Center)
            .width(Length::FillPortion(4))
            .max_width(680),
        container(extras).width(end.width).align_x(Alignment::End),
    ]
    .spacing(BAR_SPACING)
    .height(Fill)
    .align_y(Alignment::Center)
    .into()
}

/// Opens the sleep timer's choices, and tells when the music stops.
fn sleep_button<'a>(sleep: Option<Sleep>) -> Element<'a, Message> {
    let tip = match sleep {
        None => "Sleep timer".to_owned(),
        Some(Sleep::EndOfSong) => "The music stops after this song".to_owned(),
        Some(Sleep::At(at)) => {
            let left = at.saturating_duration_since(Instant::now());
            format!("The music stops in {}", format::left(left))
        }
    };
    let on = sleep.is_some();
    let color = if on { theme::ACCENT } else { theme::MUTED };
    let moon = button(tinted(Icon::Moon, 18.0, Some(color)))
        .padding(7)
        .style(theme::flat(on))
        .on_press(Message::OpenMenu(Target::SleepTimer));
    widgets::with_tip(moon, tip)
}

fn bar_cover<'a>(app: &'a App, song: &Song) -> Element<'a, Message> {
    let art = song.cover_art.as_ref();
    let key = art.map(|id| ImageKey::cover(id, images::TINY));
    cover(&app.images, key, COVER_SIZE)
}

/// The song that plays after this one.
fn up_next(app: &App) -> Element<'_, Message> {
    let queue = &app.snapshot.queue;
    let next = queue
        .peek_next(true)
        .filter(|next| Some(*next) != queue.current_index())
        .and_then(|next| queue.get(next))
        .and_then(|item| Some((item.uid, item.song()?)));
    let Some((uid, song)) = next else {
        return Space::new().into();
    };
    let about = column![
        text("Next").size(12).color(theme::MUTED),
        widgets::line(&song.title, 14.0),
        artist_line(credits(&song.artists, None), None, 12.0, Ink::Bright)
    ]
    .spacing(2);
    let row = row![bar_cover(app, song), about]
        .spacing(12)
        .align_y(Alignment::Center);
    widgets::with_menu(row, Target::QueueItem(uid))
}

/// The queue, lyrics and suggestions on top of each other, in the order the user likes.
pub fn side_panel(app: &App) -> Element<'_, Message> {
    let side = app.panels();
    let panels = panels::stack(side, app.drag.is_some(), |panel| {
        let folded = side.is_folded(panel);
        let (name, caption, content) = match panel {
            Panel::Queue => ("Queue".to_owned(), None, queue(app)),
            Panel::Lyrics => (
                "Lyrics".to_owned(),
                // While folded, lyrics don't follow what's playing.
                lyrics::caption(&app.lyrics).filter(|_| !folded),
                // Covered up by the large ones, and only one of them can follow the song.
                if app.now_playing.open {
                    Space::new().into()
                } else {
                    lyrics::view(&app.lyrics)
                },
            ),
            Panel::Suggestions => (suggestions_label(app), None, suggestions(app)),
        };
        (panel_title(name, caption, folded), content)
    });
    container(panels).height(Fill).style(theme::panel).into()
}

fn panel_title<'a>(name: String, caption: Option<String>, folded: bool) -> Element<'a, Message> {
    let arrow = if folded { Icon::Folded } else { Icon::Unfolded };
    let caption = text(caption.unwrap_or_default())
        .size(12)
        .color(theme::MUTED)
        .wrapping(text::Wrapping::None);
    container(
        row![
            tinted(arrow, 18.0, Some(theme::MUTED)),
            text(name).size(14).wrapping(text::Wrapping::None),
            container(caption)
                .width(Fill)
                .align_x(Alignment::End)
                .clip(true),
            tinted(Icon::Grip, 16.0, Some(theme::FAINT)),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([0, 10])
    .center_y(Fill)
    .into()
}

/// What's queued, under a line with what's left and the clear actions.
fn queue(app: &App) -> Element<'_, Message> {
    let queue = &app.snapshot.queue;
    if queue.is_empty() {
        let hint = "Nothing queued. Play an album or song to start, or drag one here.";
        return queue_zone(app, widgets::empty(hint), 0.0);
    }
    let upcoming_dj = queue
        .items()
        .iter()
        .skip(queue.current_index().map_or(0, |i| i + 1))
        .any(|item| item.origin == Origin::AutoDj);

    let remaining: Duration = queue
        .items()
        .iter()
        .skip(queue.current_index().unwrap_or(0))
        .filter_map(|item| item.song()?.duration)
        .sum();
    let mut summary = Vec::new();
    if queue.has_songs() {
        let songs = queue.songs().count() as u64;
        summary.push(format::count(songs, "song", "songs"));
        summary.push(format!("{} left", format::long(remaining)));
    }
    if !queue.waiting().is_empty() {
        let albums = queue.waiting().len() as u64;
        summary.push(format!(
            "{} on the way",
            format::count(albums, "album", "albums")
        ));
    }
    let action = |label, message| {
        button(text(label).size(12))
            .padding([4, 8])
            .style(theme::flat(false))
            .on_press_maybe(message)
    };
    let actions = row![
        upcoming_dj.then(|| {
            action(
                "Clear Auto DJ",
                Some(Message::Control(PlayerCommand::ClearAutoDj)),
            )
        }),
        action(
            "Save as playlist",
            queue
                .has_songs()
                .then_some(Message::Playlist(PlaylistMessage::SaveQueue)),
        ),
        action("Clear", Some(Message::Control(PlayerCommand::Clear))),
    ]
    .spacing(4);
    // The actions go on a line of their own when they don't fit beside the summary.
    let header = row![
        text(summary.join(" · ")).size(12).color(theme::MUTED),
        actions
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .wrap();
    mouse_area(column![container(header).padding([8, 12]), queue_list(app)])
        .on_enter(Message::OverQueue(true))
        .on_exit(Message::OverQueue(false))
        .into()
}

fn queue_list(app: &App) -> Element<'_, Message> {
    let queue = &app.snapshot.queue;
    let current = queue.current_index();
    let scroll = app.queue_scroll;
    responsive(move |size: Size| {
        let count = queue.len();
        let scroll =
            widgets::reachable_scroll(scroll, count as f32 * QUEUE_ROW_HEIGHT, size.height);
        let first = ((scroll / QUEUE_ROW_HEIGHT).floor() as usize).saturating_sub(4);
        let last = (((scroll + size.height) / QUEUE_ROW_HEIGHT).ceil() as usize + 4).min(count);
        let first = first.min(last);

        let mut rows = column![Space::new().height(first as f32 * QUEUE_ROW_HEIGHT)];
        for (index, item) in queue.items()[first..last].iter().enumerate() {
            let index = first + index;
            let is_current = Some(index) == current;
            let played = current.is_some_and(|c| index < c);
            let song = match &item.content {
                Content::Song(song) => song,
                Content::Waiting(track) => {
                    if let Some(album) = queue.waiting_album(&track.album) {
                        let first = index == 0
                            || queue
                                .get(index - 1)
                                .and_then(QueueItem::waiting)
                                .is_none_or(|before| before.album != track.album);
                        rows = rows.push(waiting_row(app, item, track, album, first));
                    }
                    continue;
                }
            };

            let title = if played {
                widgets::muted_line(&song.title, 13.0)
            } else {
                widgets::line(&song.title, 13.0)
            };
            let details = column![
                title,
                artist_line(credits(&song.artists, None), None, 12.0, Ink::Muted),
            ]
            .spacing(2)
            .width(Fill);
            let mut line = row![
                cover(
                    &app.images,
                    song.cover_art
                        .as_ref()
                        .map(|id| ImageKey::cover(id, images::TINY)),
                    40.0
                ),
                details
            ]
            .spacing(10)
            .height(Fill)
            .align_y(Alignment::Center);
            if item.origin == Origin::AutoDj {
                line = line.push(
                    container(text("DJ").size(10))
                        .padding([2, 6])
                        .style(theme::badge(theme::ACCENT)),
                );
            }
            line = line.push(
                text(song.duration.map_or(String::new(), format::clock))
                    .size(12)
                    .color(theme::MUTED),
            );
            let selected = app.selection.has_item(item.uid);
            let entry = row![
                button(line)
                    .width(Fill)
                    .height(QUEUE_ROW_HEIGHT)
                    .padding([0, 8])
                    .style(theme::row(is_current, selected))
                    .on_press(Message::Control(PlayerCommand::JumpTo(item.uid))),
                icon_button(
                    Icon::Close,
                    14.0,
                    Some(Message::Control(PlayerCommand::Remove(vec![item.uid])))
                ),
            ]
            .align_y(Alignment::Center);
            rows = rows.push(queue_row(app, item.uid, entry));
        }
        rows = rows.push(Space::new().height((count - last) as f32 * QUEUE_ROW_HEIGHT));

        let list = scrollable(container(rows).padding([0.0, QUEUE_INSET]))
            .id(QUEUE_SCROLL)
            .height(Fill)
            .style(theme::scrollbar)
            .on_scroll(Message::QueueScrolled);
        queue_zone(app, list, scroll)
    })
    .into()
}

/// A row of the queue, with its menu, to be selected. The list takes care of dragging it.
fn queue_row<'a>(
    app: &App,
    uid: u64,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let target = Target::QueueRow(uid);
    let content = drag::pickable(content, target.clone(), app.held.clone());
    widgets::with_menu(content, target)
}

/// Songs in the queue can be dragged elsewhere in it, and others dropped between them.
fn queue_zone<'a>(
    app: &App,
    list: impl Into<Element<'a, Message>>,
    scroll: f32,
) -> Element<'a, Message> {
    let own = app
        .drag
        .as_ref()
        .is_some_and(|drag| drag.is_in(ListId::Queue));
    reorder::zone(
        list,
        reorder::Options {
            list: ListId::Queue,
            enabled: true,
            moving: app.moving_rows(ListId::Queue),
            accepts: carries_songs(app) && !own,
        },
        reorder::Geometry {
            scroll,
            header: 0.0,
            row_height: QUEUE_ROW_HEIGHT,
            count: app.snapshot.queue.len(),
            inset: QUEUE_INSET,
        },
    )
}

/// A track of an album that isn't in the library yet. The album's first row says how far along
/// it is and can take the album out of the queue.
fn waiting_row<'a>(
    app: &'a App,
    item: &'a QueueItem,
    track: &'a WaitingTrack,
    album: &'a WaitingAlbum,
    first: bool,
) -> Element<'a, Message> {
    let second: Element<'a, Message> = if first {
        let (status, tone) = app.waiting.status(
            &album.mbid,
            &app.downloads,
            app.lidarr.is_some(),
            Instant::now(),
        );
        container(
            text(status)
                .size(12)
                .color(tone.color())
                .wrapping(text::Wrapping::None),
        )
        .width(Fill)
        .clip(true)
        .into()
    } else {
        let artist = credit(
            &app.library_artists,
            &album.artist,
            album.artist_mbid.as_ref(),
        );
        artist_line(vec![artist], None, 12.0, Ink::Faint)
    };
    let cover_url = app.waiting.cover_url(&album.mbid);
    let line = row![
        widgets::faded_cover(
            &app.images,
            cover_url.map(|url| ImageKey::url(url, images::THUMB)),
            40.0
        ),
        column![
            widgets::faint_line(track.title.as_ref().unwrap_or(&album.title), 13.0),
            second
        ]
        .spacing(2)
        .width(Fill),
        text(track.duration.map_or(String::new(), format::clock))
            .size(12)
            .color(theme::FAINT),
    ]
    .spacing(10)
    .height(Fill)
    .align_y(Alignment::Center);
    let remove: Element<'a, Message> = if first {
        icon_button(
            Icon::Close,
            14.0,
            Some(Message::Waiting(waiting::Event::Remove(album.mbid.clone()))),
        )
    } else {
        // As wide as the button, so the durations line up.
        Space::new().width(26).into()
    };
    let selected = app.selection.has_item(item.uid);
    let entry = row![
        container(line)
            .width(Fill)
            .height(QUEUE_ROW_HEIGHT)
            .padding([0, 8])
            .style(theme::waiting_row(selected)),
        remove,
    ]
    .align_y(Alignment::Center);
    queue_row(app, item.uid, entry)
}

fn suggestions(app: &App) -> Element<'_, Message> {
    let Some(open) = &app.suggestions else {
        return widgets::empty("Play something to see similar artists you don't have yet.");
    };
    let artist = &open.artist;
    let note = match &open.status {
        Status::Off => Some(format!(
            "Turn on ListenBrainz in Settings to see artists similar to {artist} that you don't \
             have yet."
        )),
        Status::NoMbid { searched: true } => Some(format!(
            "Couldn't identify {artist} on MusicBrainz: your library has no ID for them, and \
             Lidarr's search found no single artist with that name."
        )),
        Status::NoMbid { searched: false } => Some(format!(
            "{artist} has no MusicBrainz ID in your library, so similar artists can't be looked \
             up. With Lidarr connected in Settings, the app can find it by name."
        )),
        Status::Loading => Some(format!("Looking up artists similar to {artist}…")),
        Status::Failed(error) => Some(format!(
            "Couldn't look up artists similar to {artist}: {error}"
        )),
        Status::Loaded(similar) if similar.is_empty() => Some(format!(
            "ListenBrainz doesn't know any artists similar to {artist}."
        )),
        Status::Loaded(_) => None,
    };
    let missing: Vec<_> = open.missing(&app.library_artists).collect();
    let note = note.or_else(|| {
        missing.is_empty().then(|| {
            format!("You already have every artist ListenBrainz lists as similar to {artist}.")
        })
    });
    if let Some(note) = note {
        return container(text(note).color(theme::MUTED).center())
            .padding(24)
            .center(Fill)
            .into();
    }
    let connected = app.lidarr.is_some();
    let page = open
        .mbid
        .as_ref()
        .map(|mbid| artist_route(&app.library_artists, mbid, artist));
    let caption = rich_text![
        span("Similar to "),
        span(artist)
            .color_maybe(page.is_some().then_some(theme::TEXT))
            .link_maybe(page),
        span(if connected {
            " and not in your library."
        } else {
            " and not in your library. Connect Lidarr in Settings to add them."
        }),
    ]
    .size(12)
    .color(theme::MUTED)
    .on_link_click(Message::Navigate);
    let mut list = column![container(caption).padding([4, 12])].spacing(2);
    for artist in missing {
        let mut entry = row![
            button(
                row![
                    tinted(Icon::Artist, 20.0, Some(theme::MUTED)),
                    widgets::line(&artist.name, 14.0),
                ]
                .spacing(10)
                .align_y(Alignment::Center)
            )
            .padding([8, 4])
            .width(Fill)
            .style(theme::flat(false))
            .on_press(Message::Navigate(Route::RemoteArtist(artist.mbid.clone()))),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        if connected {
            entry = entry.push(if app.pending.contains(&artist.mbid) {
                Element::from(text("Adding…").size(12).color(theme::MUTED))
            } else if app.requested.contains(&artist.mbid) {
                Element::from(text("Added").size(12).color(theme::SUCCESS))
            } else {
                widgets::icon_button(
                    Icon::Add,
                    18.0,
                    Some(Message::Acquire(Acquire::AddArtist {
                        artist: artist.mbid.clone(),
                        name: artist.name.clone(),
                    })),
                )
            });
        }
        list = list.push(container(entry).padding([0, 8]));
    }
    scrollable(container(list).padding([0, 8]))
        .height(Fill)
        .style(theme::scrollbar)
        .into()
}

pub fn toasts(app: &App) -> Element<'_, Message> {
    let mut stack = column![].spacing(8).align_x(Alignment::End);
    for toast in &app.toasts {
        stack = stack.push(toast_view(toast));
    }
    container(stack)
        .width(Fill)
        .height(Fill)
        .align_x(Alignment::End)
        .align_y(Alignment::End)
        .padding(iced::Padding {
            top: 0.0,
            right: 24.0,
            bottom: 104.0,
            left: 0.0,
        })
        .into()
}

fn toast_view(toast: &Toast) -> Element<'_, Message> {
    container(
        row![text(&toast.text).size(14).width(Fill)]
            .push(toast.action.as_ref().map(|(label, _)| {
                button(text(*label).size(14).font(widgets::bold()))
                    .padding([2, 6])
                    .style(theme::accent_link)
                    .on_press(Message::ToastAction(toast.id))
            }))
            .push(icon_button(
                Icon::Close,
                14.0,
                Some(Message::DismissToast(toast.id)),
            ))
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .padding([8, 8])
    .padding(iced::Padding {
        top: 8.0,
        right: 8.0,
        bottom: 8.0,
        left: 16.0,
    })
    .max_width(420)
    .style(theme::toast(toast.error))
    .into()
}

/// "Suggestions", with how many there are once they're in.
fn suggestions_label(app: &App) -> String {
    let count = app
        .suggestions
        .as_ref()
        .map_or(0, |open| open.missing(&app.library_artists).count());
    if count == 0 {
        "Suggestions".into()
    } else {
        format!("Suggestions · {count}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_bar_makes_room_for_its_buttons() {
        let wide = BarEnd::fit(1568.0);
        assert_eq!((wide.auto_dj_text, wide.volume_slider), (true, Some(110.0)));
        // Half of a 1080p screen: no text, but still a slider.
        let half = BarEnd::fit(928.0);
        assert_eq!(
            (half.auto_dj_text, half.volume_slider),
            (false, Some(80.0)),
            "{half:?}"
        );

        for bar in (0..3000).map(|bar| bar as f32) {
            let end = BarEnd::fit(bar);
            let text = if end.auto_dj_text {
                BarEnd::AUTO_DJ_TEXT
            } else {
                0.0
            };
            let slider = end.volume_slider.map_or(0.0, |w| w + BarEnd::SPACING);
            assert!(BarEnd::BUTTONS + text + slider <= end.width, "{end:?}");
        }
        assert_eq!(BarEnd::fit(300.0).volume_slider, None);
    }
}
