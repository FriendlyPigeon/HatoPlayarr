//! View pieces for acquisition (Lidarr): provider album cards with queue and request actions,
//! cards for artists that aren't in the library, and the "missing from your library" section.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use discovery::{LibraryArtists, group_by_release_type};
use iced::widget::{Space, button, column, container, hover, row, text};
use iced::{Alignment, Color, Element, Fill};
use music_core::{AlbumAcquisitionState, Mbid, RemoteAlbum, RemoteArtist, SimilarArtist};
use player::{Queue, When};

use crate::app::{Acquire, Message};
use crate::artist_settings::{self, Working};
use crate::downloads::Downloads;
use crate::format;
use crate::icons::{Icon, icon, tinted};
use crate::images::{self, ImageKey, Images};
use crate::menu::Target;
use crate::releases;
use crate::router::Route;
use crate::theme;
use crate::waiting::{self, Waiting};
use crate::widgets::{
    self, ArtButton, CARD_SIZE, Credit, Ink, artist_line, card_wrap, cover, line, muted_line,
    portrait,
};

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
    /// For the albums waiting in it.
    pub queue: &'a Queue,
    pub waiting: &'a Waiting,
    pub downloads: &'a Downloads,
    /// Changes to artists on their way to Lidarr.
    pub working: &'a Working,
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

fn state_label(state: &AlbumAcquisitionState) -> (String, Color) {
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

/// Where an album stands, in a few words.
pub fn status(ctx: &Ctx<'_>, album: &RemoteAlbum) -> (String, Color) {
    if ctx.queue.waiting_album(&album.mbid).is_some() {
        return ("Waiting in your queue".to_owned(), theme::ACCENT);
    }
    if ctx.downloads.find(&album.mbid).is_some() {
        return progress(ctx, album);
    }
    let unwanted = matches!(
        album.state,
        AlbumAcquisitionState::NotTracked | AlbumAcquisitionState::Missing { monitored: false }
    );
    if unwanted && ctx.requested.contains(&album.mbid) {
        return ("Requested".to_owned(), theme::ACCENT);
    }
    if album.state == (AlbumAcquisitionState::Missing { monitored: true })
        && let Some(date) = &album.release_date
        && let today = music_core::today()
        && !album.is_released(&today)
    {
        let date = format::day(date, &today);
        return (format!("Wanted, out {date}"), theme::WARNING);
    }
    state_label(&album.state)
}

/// [`status`] for the album's own page, where there's room to say how a queued album is doing.
pub fn long_status(ctx: &Ctx<'_>, album: &RemoteAlbum) -> (String, Color) {
    let (status, color) = status(ctx, album);
    if ctx.queue.waiting_album(&album.mbid).is_none() {
        return (status, color);
    }
    let (progress, color) = progress(ctx, album);
    (format!("{status}  ·  {progress}"), color)
}

/// How far along an album is that's downloading or waiting in the queue.
fn progress(ctx: &Ctx<'_>, album: &RemoteAlbum) -> (String, Color) {
    let (status, tone) =
        ctx.waiting
            .status(&album.mbid, ctx.downloads, ctx.connected, Instant::now());
    (status, tone.color())
}

/// Getting an album without queueing it, or looking for it once more.
#[derive(Debug)]
pub struct Action {
    pub icon: Icon,
    pub label: &'static str,
    /// `None` while a request is on its way.
    pub message: Option<Message>,
}

/// What can be asked of Lidarr about an album, if anything.
pub fn album_action(ctx: &Ctx<'_>, album: &RemoteAlbum) -> Option<Action> {
    if !ctx.connected || ctx.downloads.find(&album.mbid).is_some() {
        return None;
    }
    let (icon, label, message) = match album.state {
        AlbumAcquisitionState::NotTracked | AlbumAcquisitionState::Missing { monitored: false } => {
            // Queueing it has requested it already.
            if ctx.queue.waiting_album(&album.mbid).is_some() {
                return None;
            }
            let request = Acquire::RequestAlbum {
                album: album.mbid.clone(),
                artist: album.artist_mbid.clone()?,
                title: album.title.clone(),
            };
            (Icon::Download, "Request", request)
        }
        AlbumAcquisitionState::Missing { monitored: true }
        | AlbumAcquisitionState::Partial { .. } => {
            let search = Acquire::SearchAlbum {
                album: album.mbid.clone(),
                title: album.title.clone(),
            };
            (Icon::Refresh, "Search again", search)
        }
        AlbumAcquisitionState::Downloading { .. } | AlbumAcquisitionState::Available => {
            return None;
        }
    };
    Some(if ctx.pending.contains(&album.mbid) {
        Action {
            icon,
            label: "Working…",
            message: None,
        }
    } else {
        Action {
            icon,
            label,
            message: Some(Message::Acquire(message)),
        }
    })
}

/// Picking one of an album's releases by hand. `None` when Lidarr doesn't have the album, or has
/// all of it or a download already.
pub fn choose_action(ctx: &Ctx<'_>, album: &RemoteAlbum) -> Option<Action> {
    let missing = matches!(
        album.state,
        AlbumAcquisitionState::Missing { .. } | AlbumAcquisitionState::Partial { .. }
    );
    if !ctx.connected || !missing || ctx.downloads.find(&album.mbid).is_some() {
        return None;
    }
    Some(Action {
        icon: Icon::Choose,
        label: "Choose a release…",
        message: Some(Message::Releases(releases::Event::Open {
            album: album.mbid.clone(),
            title: album.title.clone(),
        })),
    })
}

/// Everything that can be asked of Lidarr about an album.
pub fn album_actions(ctx: &Ctx<'_>, album: &RemoteAlbum) -> impl Iterator<Item = Action> {
    let actions = [
        album_action(ctx, album),
        choose_action(ctx, album),
        unwant_action(ctx, album),
    ];
    actions.into_iter().flatten()
}

/// Taking back a request: Lidarr no longer looks for the album. `None` when it isn't wanted, or
/// waits in the queue, which has its own way out.
pub fn unwant_action(ctx: &Ctx<'_>, album: &RemoteAlbum) -> Option<Action> {
    let busy = ctx.pending.contains(&album.mbid);
    let on_its_way = ctx.downloads.find(&album.mbid).is_some();
    let queued = ctx.queue.waiting_album(&album.mbid).is_some();
    if !ctx.connected || !album.is_wanted() || busy || on_its_way || queued {
        return None;
    }
    Some(Action {
        icon: Icon::NotMonitored,
        label: "Stop wanting",
        message: Some(Message::Acquire(Acquire::UnwantAlbum {
            album: album.mbid.clone(),
            title: album.title.clone(),
        })),
    })
}

/// "Play next", "play" and "add to queue", each for when the album is ready. `None` when it
/// can't be requested.
pub fn ready_buttons(ctx: &Ctx<'_>, album: &Arc<RemoteAlbum>) -> Option<[ArtButton; 3]> {
    if !ctx.connected || album.artist_mbid.is_none() {
        return None;
    }
    Some(
        [When::Next, When::Now, When::InPlace].map(|when| ArtButton {
            tip: waiting::label(when),
            message: Message::Waiting(waiting::Event::Queue {
                album: album.clone(),
                when,
            }),
        }),
    )
}

/// An album that isn't in the library: like a library album's card, with where it stands below.
pub fn album_card<'a>(
    ctx: &Ctx<'a>,
    album: &'a RemoteAlbum,
    with_artist: bool,
) -> Element<'a, Message> {
    let mut art = cover(
        ctx.images,
        album
            .cover_url
            .as_deref()
            .map(|url| ImageKey::url(url, images::THUMB)),
        CARD_SIZE,
    );
    let shared = Arc::new(album.clone());
    if let Some(ready) = ready_buttons(ctx, &shared) {
        let corner = album_action(ctx, album)
            .map(|action| widgets::corner_button(action.icon, action.label, action.message));
        let controls = widgets::art_controls(CARD_SIZE, theme::RADIUS, ready, corner);
        art = hover(art, controls);
    }
    let mut details = vec![release_type_label(album)];
    if let Some(year) = album.year {
        details.insert(0, year.to_string());
    }
    let artists = if with_artist {
        album_credits(ctx, album)
    } else {
        Vec::new()
    };
    let (status, color) = status(ctx, album);
    let card = button(
        column![
            art,
            column![
                line(&album.title, 14.0),
                artist_line(artists, Some(details.join(" · ")), 12.0, Ink::Muted),
                text(status).size(12).color(color),
            ]
            .spacing(2)
        ]
        .spacing(8)
        .width(CARD_SIZE),
    )
    .padding(0)
    .style(theme::flat(false))
    .on_press(Message::Navigate(Route::RemoteAlbum(shared.clone())));
    widgets::with_menu(card, Target::RemoteAlbum(shared))
}

/// Where to read about an artist: their library page, or the one for artists you don't have.
pub fn artist_route(library: &LibraryArtists, artist: &Mbid, name: &str) -> Route {
    match library.find(artist, name) {
        Some(id) => Route::Artist(id.clone()),
        None => Route::RemoteArtist(artist.clone()),
    }
}

/// An artist by name, and their page if their MusicBrainz ID is known.
pub fn credit<'a>(library: &LibraryArtists, name: &'a str, artist: Option<&Mbid>) -> Credit<'a> {
    (name, artist.map(|mbid| artist_route(library, mbid, name)))
}

/// The album's artist, for a line of artists; nobody if their name isn't known.
pub fn album_credits<'a>(ctx: &Ctx<'_>, album: &'a RemoteAlbum) -> Vec<Credit<'a>> {
    let artist = credit(ctx.library, &album.artist_name, album.artist_mbid.as_ref());
    let known = !album.artist_name.is_empty();
    known.then_some(artist).into_iter().collect()
}

/// "Add to Lidarr" for an artist: opens the window with the choices for that.
pub fn add_artist_button<'a>(ctx: &Ctx<'a>, mbid: &Mbid, name: &str) -> Element<'a, Message> {
    let (label, message) = if ctx.pending.contains(mbid) || ctx.working.get(mbid).is_some() {
        ("Adding…", None)
    } else if ctx.requested.contains(mbid) {
        ("Added", None)
    } else {
        let open = artist_settings::Event::Open {
            artist: mbid.clone(),
            name: name.to_owned(),
        };
        ("Add to Lidarr", Some(Message::ArtistSettings(open)))
    };
    button(
        row![
            tinted(Icon::Add, 16.0, Some(theme::SUCCESS)),
            text(label).size(14)
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([8, 16])
    .style(theme::pill)
    .on_press_maybe(message)
    .into()
}

/// Where the artist of a page stands in Lidarr, as a button that opens their settings there, or
/// adds them.
pub fn artist_button<'a>(ctx: &Ctx<'a>, section: &'a Section) -> Option<Element<'a, Message>> {
    let artist = section.data()?.artist.as_ref()?;
    if !ctx.connected {
        return None;
    }
    Some(match &artist.tracked {
        Some(tracked) => {
            artist_settings::button_for(ctx.working, &artist.mbid, &artist.name, tracked)
        }
        None => add_artist_button(ctx, &artist.mbid, &artist.name),
    })
}

/// A warning, where Lidarr won't keep looking for albums that are wanted.
pub fn neglected_note<'a>(ctx: &Ctx<'a>, section: &'a Section) -> Option<Element<'a, Message>> {
    let data = section.data()?;
    let artist = data.artist.as_ref()?;
    if !ctx.connected {
        return None;
    }
    artist_settings::neglected_note(
        ctx.working,
        &artist.mbid,
        &artist.name,
        artist.tracked.as_ref()?,
        &data.discography,
    )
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
    let mut title = row![
        column![
            widgets::section_title("Missing from your library"),
            text("From Lidarr.").size(13).color(theme::MUTED),
        ]
        .spacing(4)
    ]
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
                "Lidarr isn't tracking {} yet. Adding the artist only downloads something if you \
                 choose albums to monitor.",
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

pub fn release_type_label(album: &RemoteAlbum) -> String {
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use player::WaitingAlbum;

    use super::*;

    fn album(state: AlbumAcquisitionState) -> RemoteAlbum {
        RemoteAlbum {
            provider_id: None,
            mbid: Mbid::new("rg"),
            title: "Album".into(),
            artist_name: "Band".into(),
            artist_mbid: Some(Mbid::new("band")),
            year: None,
            release_date: None,
            release_type: "album".into(),
            secondary_types: Vec::new(),
            cover_url: None,
            track_count: None,
            state,
            monitored: false,
            last_search: None,
        }
    }

    struct Fixture {
        images: Images,
        pending: HashSet<Mbid>,
        requested: HashSet<Mbid>,
        library: LibraryArtists,
        queue: Queue,
        waiting: Waiting,
        downloads: Downloads,
        working: Working,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                images: Images::new(PathBuf::new()),
                pending: HashSet::new(),
                requested: HashSet::new(),
                library: LibraryArtists::default(),
                queue: Queue::default(),
                waiting: Waiting::default(),
                downloads: Downloads::default(),
                working: Working::default(),
            }
        }

        fn ctx(&self) -> Ctx<'_> {
            Ctx {
                images: &self.images,
                connected: true,
                pending: &self.pending,
                requested: &self.requested,
                library: &self.library,
                queue: &self.queue,
                waiting: &self.waiting,
                downloads: &self.downloads,
                working: &self.working,
            }
        }

        fn label(&self, state: AlbumAcquisitionState) -> Option<&'static str> {
            album_action(&self.ctx(), &album(state)).map(|action| action.label)
        }
    }

    const WANTED: AlbumAcquisitionState = AlbumAcquisitionState::Missing { monitored: true };
    const UNWANTED: AlbumAcquisitionState = AlbumAcquisitionState::Missing { monitored: false };

    #[test]
    fn what_can_be_asked_depends_on_the_state() {
        let mut app = Fixture::new();
        let partial = AlbumAcquisitionState::Partial { have: 1, total: 2 };
        assert_eq!(
            app.label(AlbumAcquisitionState::NotTracked),
            Some("Request")
        );
        assert_eq!(app.label(UNWANTED), Some("Request"));
        assert_eq!(app.label(WANTED), Some("Search again"));
        assert_eq!(app.label(partial), Some("Search again"));
        assert_eq!(app.label(AlbumAcquisitionState::Available), None);
        assert_eq!(
            app.label(AlbumAcquisitionState::Downloading { progress: 0.5 }),
            None
        );

        let offline = Ctx {
            connected: false,
            ..app.ctx()
        };
        let wanted = Arc::new(album(WANTED));
        assert!(album_action(&offline, &wanted).is_none());
        assert!(ready_buttons(&offline, &wanted).is_none());
        assert!(ready_buttons(&app.ctx(), &wanted).is_some());

        app.pending.insert(Mbid::new("rg"));
        let action = album_action(&app.ctx(), &wanted).unwrap();
        assert_eq!(action.label, "Working…");
        assert!(action.message.is_none());
    }

    #[test]
    fn a_release_can_be_chosen_for_what_lidarr_lacks() {
        let app = Fixture::new();
        let offered = |state| choose_action(&app.ctx(), &album(state)).is_some();
        assert!(offered(WANTED));
        assert!(offered(UNWANTED));
        assert!(offered(AlbumAcquisitionState::Partial {
            have: 1,
            total: 2
        }));
        assert!(!offered(AlbumAcquisitionState::NotTracked));
        assert!(!offered(AlbumAcquisitionState::Available));

        let labels: Vec<_> = album_actions(&app.ctx(), &album(UNWANTED))
            .map(|action| action.label)
            .collect();
        assert_eq!(labels, ["Request", "Choose a release…"]);
    }

    #[test]
    fn a_request_can_be_taken_back() {
        let mut app = Fixture::new();
        let unwant = |app: &Fixture, state: AlbumAcquisitionState, monitored: bool| {
            let album = RemoteAlbum {
                monitored,
                ..album(state)
            };
            unwant_action(&app.ctx(), &album).map(|action| action.label)
        };
        let partial = AlbumAcquisitionState::Partial { have: 1, total: 2 };
        assert_eq!(unwant(&app, WANTED, true), Some("Stop wanting"));
        assert_eq!(unwant(&app, partial.clone(), true), Some("Stop wanting"));
        assert_eq!(unwant(&app, partial, false), None);
        assert_eq!(unwant(&app, UNWANTED, false), None);
        assert_eq!(unwant(&app, AlbumAcquisitionState::NotTracked, false), None);
        assert_eq!(unwant(&app, AlbumAcquisitionState::Available, true), None);

        app.pending.insert(Mbid::new("rg"));
        assert_eq!(unwant(&app, WANTED, true), None);
        app.pending.clear();

        // The queue still counts on it.
        app.queue.wait(WaitingAlbum {
            mbid: Mbid::new("rg"),
            artist_mbid: None,
            title: "Album".into(),
            artist: "Band".into(),
            year: None,
            when: When::InPlace,
            requested_at: 0,
        });
        assert_eq!(unwant(&app, WANTED, true), None);
    }

    #[test]
    fn a_queued_album_is_requested_already() {
        let mut app = Fixture::new();
        app.queue.wait(WaitingAlbum {
            mbid: Mbid::new("rg"),
            artist_mbid: None,
            title: "Album".into(),
            artist: "Band".into(),
            year: None,
            when: When::InPlace,
            requested_at: 0,
        });
        assert_eq!(app.label(AlbumAcquisitionState::NotTracked), None);
        assert_eq!(app.label(WANTED), Some("Search again"));
        let (short, _) = status(&app.ctx(), &album(WANTED));
        let (long, _) = long_status(&app.ctx(), &album(WANTED));
        assert_eq!(short, "Waiting in your queue");
        assert_eq!(long, "Waiting in your queue  ·  Searching");
    }
}
