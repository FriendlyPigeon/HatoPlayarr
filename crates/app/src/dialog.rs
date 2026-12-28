//! Modal dialogs over the whole window: adding songs to a playlist, naming a playlist, and
//! confirming a delete or what to do with a download, and an artist's settings in Lidarr. The app
//! keeps at most one open.

use iced::widget::{
    Space, button, column, container, mouse_area, opaque, row, scrollable, text, text_input,
};
use iced::{Alignment, Element, Fill};
use music_core::{DownloadItem, Playlist, PlaylistId};

use crate::app::Message;
use crate::artist_settings::{self, Window, Working};
use crate::downloads::{self, Action};
use crate::format;
use crate::icons::{Icon, tinted};
use crate::releases;
use crate::source::SongSource;
use crate::theme;
use crate::widgets;

/// The name field, focused when "New playlist" or "Rename playlist" opens.
pub const NAME_INPUT: &str = "dialog-name";
const WIDTH: f32 = 440.0;
const WIDE: f32 = 1160.0;
/// Kept free around a dialog that's as big as the window allows.
const MARGIN: f32 = 16.0;
const LIST_HEIGHT: f32 = 320.0;
/// From this many playlists on, a filter box helps find one.
const FILTER_FROM: usize = 8;

pub enum Dialog {
    AddToPlaylist {
        source: SongSource,
        /// Names what's being added ("In Rainbows", "the queue").
        what: String,
        filter: String,
        name: String,
        busy: bool,
    },
    NewPlaylist {
        name: String,
        busy: bool,
    },
    Rename {
        playlist: Playlist,
        name: String,
        busy: bool,
    },
    Delete {
        playlist: Playlist,
        busy: bool,
    },
    /// Cancel a download, or replace it with another release.
    Download {
        item: Box<DownloadItem>,
        action: Action,
        busy: bool,
    },
    /// Search for every album on the Wanted page.
    SearchWanted {
        count: usize,
        busy: bool,
    },
    /// Pick one of the releases Lidarr can find for an album.
    Releases(Box<releases::Window>),
    /// An artist's settings in Lidarr.
    Artist(Box<Window>),
}

#[derive(Debug, Clone)]
pub enum Event {
    Close,
    Filter(String),
    Name(String),
    /// Create a playlist with the typed name (holding the dialog's songs, if it has any).
    Create,
    /// Add the dialog's songs to this playlist.
    Pick(PlaylistId),
    /// Go ahead with what the dialog asked about.
    Confirm,
}

impl Dialog {
    pub fn add_to_playlist(source: SongSource, what: String) -> Self {
        Dialog::AddToPlaylist {
            source,
            what,
            filter: String::new(),
            name: String::new(),
            busy: false,
        }
    }

    /// Whether it's about typing or finding a name.
    pub fn has_field(&self) -> bool {
        matches!(
            self,
            Dialog::AddToPlaylist { .. } | Dialog::NewPlaylist { .. } | Dialog::Rename { .. }
        )
    }

    /// Mark that a request is running (or done), so buttons don't fire twice.
    pub fn set_busy(&mut self, value: bool) {
        match self {
            Dialog::AddToPlaylist { busy, .. }
            | Dialog::NewPlaylist { busy, .. }
            | Dialog::Rename { busy, .. }
            | Dialog::Delete { busy, .. }
            | Dialog::SearchWanted { busy, .. }
            | Dialog::Download { busy, .. } => *busy = value,
            // Kept by artist instead, since that goes on without the window.
            Dialog::Artist(_) => {}
            // Knows which release it is.
            Dialog::Releases(_) => {}
        }
    }
}

fn send(event: Event) -> Message {
    Message::Dialog(event)
}

pub fn view<'a>(
    dialog: &'a Dialog,
    playlists: &'a [Playlist],
    working: &Working,
) -> Element<'a, Message> {
    let content = match dialog {
        Dialog::AddToPlaylist {
            what,
            filter,
            name,
            busy,
            ..
        } => add_to_playlist(what, filter, name, *busy, playlists),
        Dialog::NewPlaylist { name, busy } => new_playlist(name, *busy),
        Dialog::Rename { name, busy, .. } => rename(name, *busy),
        Dialog::Delete { playlist, busy } => delete(playlist, *busy),
        Dialog::Download { item, action, busy } => download(item, *action, *busy),
        Dialog::SearchWanted { count, busy } => search_wanted(*count, *busy),
        Dialog::Releases(window) => column![
            title_bar(format!("Releases of “{}”", window.title)),
            releases::view(window),
        ]
        .spacing(12)
        .into(),
        Dialog::Artist(window) => column![
            title_bar(window.title()),
            // For when the app's window is too low for it.
            scrollable(artist_settings::view(window, working))
                .spacing(8)
                .style(theme::scrollbar),
        ]
        .spacing(12)
        .into(),
    };
    let width = match dialog {
        // A table.
        Dialog::Releases(_) => WIDE,
        _ => WIDTH,
    };
    let card = opaque(
        container(content)
            .width(Fill)
            .max_width(width)
            .padding(20)
            .style(theme::dialog),
    );
    opaque(
        mouse_area(
            container(card)
                .center(Fill)
                .padding(MARGIN)
                .style(theme::backdrop),
        )
        .on_press(send(Event::Close)),
    )
}

fn title_bar(title: impl text::IntoFragment<'static>) -> Element<'static, Message> {
    row![
        text(title).size(20).font(widgets::bold()).width(Fill),
        widgets::icon_button(Icon::Close, 16.0, Some(send(Event::Close))),
    ]
    .align_y(Alignment::Center)
    .into()
}

/// `submit` is what Enter does.
fn name_input<'a>(
    placeholder: &'a str,
    name: &'a str,
    busy: bool,
    submit: Event,
) -> Element<'a, Message> {
    let mut input = text_input(placeholder, name)
        .id(NAME_INPUT)
        .style(theme::input)
        .padding([8, 10]);
    if !busy {
        input = input
            .on_input(|name| send(Event::Name(name)))
            .on_submit(send(submit));
    }
    input.into()
}

fn create_button<'a>(name: &str, busy: bool) -> Element<'a, Message> {
    button(text("Create").size(14))
        .padding([8, 16])
        .style(theme::primary_pill)
        .on_press_maybe((!busy && !name.trim().is_empty()).then(|| send(Event::Create)))
        .into()
}

fn add_to_playlist<'a>(
    what: &'a str,
    filter: &'a str,
    name: &'a str,
    busy: bool,
    playlists: &'a [Playlist],
) -> Element<'a, Message> {
    let yours: Vec<&Playlist> = playlists.iter().filter(|p| p.editable).collect();
    let needle = filter.trim().to_lowercase();
    let shown: Vec<&Playlist> = yours
        .iter()
        .copied()
        .filter(|p| needle.is_empty() || p.name.to_lowercase().contains(&needle))
        .collect();

    let mut list = column![].spacing(2);
    for playlist in &shown {
        list = list.push(
            button(
                row![
                    tinted(Icon::Playlist, 18.0, Some(theme::MUTED)),
                    widgets::line(&playlist.name, 14.0),
                    text(format::count(playlist.song_count, "song", "songs"))
                        .size(12)
                        .color(theme::MUTED),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .width(Fill)
            .padding([8, 10])
            .style(theme::list_item)
            .on_press_maybe((!busy).then(|| send(Event::Pick(playlist.id.clone())))),
        );
    }
    let list: Element<'a, Message> = if yours.is_empty() {
        text("You have no playlists yet: name one above.")
            .size(13)
            .color(theme::MUTED)
            .into()
    } else if shown.is_empty() {
        text("No playlist matches.")
            .size(13)
            .color(theme::MUTED)
            .into()
    } else {
        container(scrollable(list).style(theme::scrollbar))
            .max_height(LIST_HEIGHT)
            .into()
    };

    let status = if busy {
        "Adding…".to_owned()
    } else {
        what.to_owned()
    };
    let mut body = column![
        title_bar("Add to playlist"),
        widgets::muted_line(status, 13.0),
        row![
            name_input("New playlist name", name, busy, Event::Create),
            create_button(name, busy)
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(12);
    if yours.len() >= FILTER_FROM {
        body = body.push(
            text_input("Filter your playlists", filter)
                .on_input(|filter| send(Event::Filter(filter)))
                .style(theme::input)
                .padding([8, 10]),
        );
    }
    body.push(list).into()
}

fn new_playlist(name: &str, busy: bool) -> Element<'_, Message> {
    column![
        title_bar("New playlist"),
        name_input("Name", name, busy, Event::Create),
        row![
            Space::new().width(Fill),
            button(text("Cancel").size(14))
                .padding([8, 16])
                .style(theme::pill)
                .on_press(send(Event::Close)),
            create_button(name, busy),
        ]
        .spacing(8),
    ]
    .spacing(16)
    .into()
}

fn rename(name: &str, busy: bool) -> Element<'_, Message> {
    column![
        title_bar("Rename playlist"),
        name_input("Name", name, busy, Event::Confirm),
        row![
            Space::new().width(Fill),
            button(text("Cancel").size(14))
                .padding([8, 16])
                .style(theme::pill)
                .on_press(send(Event::Close)),
            button(text("Save").size(14))
                .padding([8, 16])
                .style(theme::primary_pill)
                .on_press_maybe((!busy && !name.trim().is_empty()).then(|| send(Event::Confirm))),
        ]
        .spacing(8),
    ]
    .spacing(16)
    .into()
}

fn delete(playlist: &Playlist, busy: bool) -> Element<'_, Message> {
    confirm(
        format!("Delete “{}”?", playlist.name),
        "The playlist is removed from your server. Its songs stay in your library.",
        "Delete",
        busy,
    )
}

fn download(item: &DownloadItem, action: Action, busy: bool) -> Element<'_, Message> {
    let album = downloads::album_line(item);
    let several = item.albums.len() > 1;
    match action {
        Action::Remove => confirm(
            format!("Remove “{album}”?"),
            if several {
                "This cancels the download and deletes its files. Lidarr still wants the albums, \
                 so it may download them again."
            } else {
                "This cancels the download and deletes its files. Lidarr still wants the album, \
                 so it may download it again."
            },
            "Remove",
            busy,
        ),
        Action::Retry => confirm(
            format!("Find another release of “{album}”?"),
            "This cancels the download, deletes its files and blocks this release in Lidarr, \
             then searches for another one.",
            "Block and search",
            busy,
        ),
    }
}

fn search_wanted<'a>(count: usize, busy: bool) -> Element<'a, Message> {
    question(
        format!(
            "Search for {}?",
            format::count(count as u64, "wanted album", "wanted albums")
        ),
        "Lidarr asks its indexers for one album after another, which can take a while and can't \
         be stopped. It downloads what it finds.",
        "Search",
        theme::primary_pill,
        busy,
    )
}

/// A question with Cancel and a button that destroys something.
fn confirm<'a>(
    title: String,
    consequences: &'a str,
    action: &'a str,
    busy: bool,
) -> Element<'a, Message> {
    question(title, consequences, action, theme::danger_pill, busy)
}

/// A question with Cancel and a button to go ahead.
fn question<'a>(
    title: String,
    consequences: &'a str,
    action: &'a str,
    style: fn(&iced::Theme, button::Status) -> button::Style,
    busy: bool,
) -> Element<'a, Message> {
    column![
        title_bar(title),
        text(consequences).size(14).color(theme::MUTED),
        row![
            Space::new().width(Fill),
            button(text("Cancel").size(14))
                .padding([8, 16])
                .style(theme::pill)
                .on_press(send(Event::Close)),
            button(text(action).size(14))
                .padding([8, 16])
                .style(style)
                .on_press_maybe((!busy).then(|| send(Event::Confirm))),
        ]
        .spacing(8),
    ]
    .spacing(16)
    .into()
}
