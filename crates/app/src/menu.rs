//! Right-click menus: a flat list of what can be done with a song, album, artist, queue entry
//! or playlist, opened where the click happened. The sleep timer's choices are one too.

use std::sync::Arc;

use iced::widget::{Space, button, column, container, mouse_area, opaque, pin, responsive, row};
use iced::{Alignment, Element, Fill, Point, Size};
use music_core::{Album, Artist, ArtistRef, Playlist, RemoteAlbum};

use crate::app::Message;
use crate::icons::{Icon, tinted};
use crate::router::{PageId, Route};
use crate::theme;
use crate::widgets;

const WIDTH: f32 = 250.0;
const ITEM_HEIGHT: f32 = 32.0;
const SEPARATOR_HEIGHT: f32 = 9.0;
const TITLE_HEIGHT: f32 = 28.0;
const PADDING: f32 = 6.0;
/// Keep at least this far from the window's edges.
const MARGIN: f32 = 8.0;
/// "Go to" entries for at most this many of a song's artists.
const MAX_ARTIST_LINKS: usize = 3;

/// What was right-clicked.
#[derive(Debug, Clone)]
pub enum Target {
    /// A song in a page's list, by position (as `PageMessage::QueueOne` finds it).
    PageSong {
        page: PageId,
        index: usize,
    },
    /// A queue entry, by uid, wherever it's shown.
    QueueItem(u64),
    /// Its row in the queue itself, which can be one of several that are selected.
    QueueRow(u64),
    Album(Album),
    Artist(Artist),
    Playlist(Playlist),
    /// An album that isn't in the library.
    RemoteAlbum(Arc<RemoteAlbum>),
    /// The sleep timer button, with a normal click.
    SleepTimer,
}

pub enum Entry {
    /// What the menu is about, where that isn't clear from what was clicked.
    Title(String),
    Item {
        icon: Icon,
        label: String,
        message: Box<Message>,
        danger: bool,
    },
    Separator,
}

pub struct Menu {
    /// Where the click happened, in window coordinates.
    pub at: Point,
    pub entries: Vec<Entry>,
}

/// Collects entries in groups; separators go only between non-empty groups.
#[derive(Default)]
pub struct Builder {
    entries: Vec<Entry>,
    /// A separator is due before the next item.
    split: bool,
}

impl Builder {
    pub fn title(&mut self, title: String) -> &mut Self {
        self.entries.push(Entry::Title(title));
        self
    }

    pub fn item(&mut self, icon: Icon, label: impl Into<String>, message: Message) -> &mut Self {
        self.push(icon, label.into(), message, false)
    }

    /// An item that destroys or takes something away, shown in red.
    pub fn danger(&mut self, icon: Icon, label: impl Into<String>, message: Message) -> &mut Self {
        self.push(icon, label.into(), message, true)
    }

    /// Start a new group.
    pub fn group(&mut self) -> &mut Self {
        self.split = !self.entries.is_empty();
        self
    }

    /// "Go to" entries for the artists that have pages.
    pub fn artist_links(&mut self, artists: &[ArtistRef]) -> &mut Self {
        for artist in artists
            .iter()
            .filter(|artist| artist.id.is_some())
            .take(MAX_ARTIST_LINKS)
        {
            if let Some(id) = &artist.id {
                self.item(
                    Icon::Artist,
                    format!("Go to {}", artist.name),
                    Message::Navigate(Route::Artist(id.clone())),
                );
            }
        }
        self
    }

    /// Take out of the favorites if `starred`, or add to them; `set` gives the message for either.
    pub fn favorite(&mut self, starred: bool, set: impl Fn(bool) -> Message) -> &mut Self {
        if starred {
            self.item(Icon::Heart, "Remove from favorites", set(false))
        } else {
            self.item(Icon::HeartOutline, "Add to favorites", set(true))
        }
    }

    fn push(&mut self, icon: Icon, label: String, message: Message, danger: bool) -> &mut Self {
        if std::mem::take(&mut self.split) {
            self.entries.push(Entry::Separator);
        }
        self.entries.push(Entry::Item {
            icon,
            label,
            message: Box::new(message),
            danger,
        });
        self
    }

    pub fn build(self) -> Vec<Entry> {
        self.entries
    }
}

impl Menu {
    fn size(&self) -> Size {
        let height = self
            .entries
            .iter()
            .map(|entry| match entry {
                Entry::Title(_) => TITLE_HEIGHT,
                Entry::Item { .. } => ITEM_HEIGHT,
                Entry::Separator => SEPARATOR_HEIGHT,
            })
            .sum::<f32>();
        Size::new(WIDTH, height + 2.0 * PADDING)
    }
}

/// Where the menu's top-left corner goes: at the pointer, flipped to the pointer's left or above
/// it when it would run past the window's edge.
pub fn origin(at: Point, menu: Size, window: Size) -> Point {
    let place = |at: f32, size: f32, room: f32| {
        if at + size + MARGIN <= room {
            at
        } else {
            (at - size).clamp(MARGIN.min(room), (room - size - MARGIN).max(MARGIN))
        }
    };
    Point::new(
        place(at.x, menu.width, window.width),
        place(at.y, menu.height, window.height),
    )
}

/// The open menu over the whole window. A click, right-click or scroll anywhere else closes it.
pub fn view(menu: &Menu) -> Element<'_, Message> {
    let size = menu.size();
    let layer = responsive(move |window| {
        let mut entries = column![];
        for entry in &menu.entries {
            entries = entries.push(match entry {
                Entry::Title(title) => container(widgets::muted_line(title, 12.0))
                    .padding([0, 10])
                    .height(TITLE_HEIGHT)
                    .align_y(Alignment::Center)
                    .into(),
                Entry::Item {
                    icon,
                    label,
                    message,
                    danger,
                } => {
                    let ink = if *danger { theme::DANGER } else { theme::MUTED };
                    Element::from(
                        button(
                            row![tinted(*icon, 16.0, Some(ink)), widgets::line(label, 13.0)]
                                .spacing(10)
                                .height(Fill)
                                .align_y(Alignment::Center),
                        )
                        .width(Fill)
                        .height(ITEM_HEIGHT)
                        .padding([0, 10])
                        .style(theme::menu_item(*danger))
                        .on_press(Message::MenuPick(message.clone())),
                    )
                }
                Entry::Separator => container(
                    container(Space::new().width(Fill).height(1.0)).style(theme::separator),
                )
                .padding([4, 6])
                .height(SEPARATOR_HEIGHT)
                .into(),
            });
        }
        let card = container(entries)
            .padding(PADDING)
            .width(size.width)
            .style(theme::menu);
        let corner = origin(menu.at, size, window);
        pin(opaque(card)).x(corner.x).y(corner.y).into()
    });
    opaque(
        mouse_area(layer)
            .on_press(Message::CloseMenu)
            .on_right_press(Message::CloseMenu)
            .on_scroll(|_| Message::CloseMenu),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Size = Size::new(1600.0, 1000.0);
    const MENU: Size = Size::new(230.0, 300.0);

    #[test]
    fn opens_at_the_pointer_when_it_fits() {
        assert_eq!(
            origin(Point::new(400.0, 200.0), MENU, WINDOW),
            Point::new(400.0, 200.0)
        );
    }

    #[test]
    fn flips_away_from_the_right_and_bottom_edges() {
        assert_eq!(
            origin(Point::new(1500.0, 900.0), MENU, WINDOW),
            Point::new(1270.0, 600.0)
        );
    }

    #[test]
    fn stays_inside_a_window_too_short_to_flip() {
        let corner = origin(Point::new(100.0, 250.0), MENU, Size::new(800.0, 400.0));
        assert_eq!(corner.x, 100.0);
        assert_eq!(corner.y, MARGIN, "flipped up but kept below the top edge");
    }

    #[test]
    fn separators_only_between_groups() {
        let mut menu = Builder::default();
        menu.group()
            .item(Icon::Play, "Play", Message::CloseMenu)
            .group()
            .group()
            .item(Icon::Add, "Add", Message::CloseMenu)
            .group();
        let kinds: Vec<bool> = menu
            .build()
            .iter()
            .map(|entry| matches!(entry, Entry::Separator))
            .collect();
        assert_eq!(kinds, vec![false, true, false]);
    }
}
