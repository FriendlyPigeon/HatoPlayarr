//! Lidarr's settings for one artist: the window that shows and changes them, and the changes on
//! their way to Lidarr. Options and names are Lidarr's own.

use std::collections::HashMap;
use std::fmt;

use iced::widget::{Space, button, column, container, pick_list, row, text, toggler};
use iced::{Alignment, Color, Element, Fill};
use music_core::{
    AcquisitionOptions, AlbumAcquisitionState, ArtistChanges, Mbid, MonitorMode, NamedOption,
    NewAlbums, RemoteAlbum, RequestOptions, TrackedArtist,
};

use crate::app::Message;
use crate::format;
use crate::icons::{Icon, icon};
use crate::screens::settings::{Choice, note, setting};
use crate::theme;
use crate::widgets;

#[derive(Debug, Clone)]
pub enum Event {
    /// Open the window for an artist.
    Open {
        artist: Mbid,
        name: String,
    },
    /// What Lidarr has for the window's artist; the number says which request it answers.
    Loaded(u64, Result<Box<Details>, String>),
    /// Change settings in the window: saved at once, or used for adding the artist.
    Set(ArtistChanges),
    /// Which albums to want of an artist being added.
    PickAlbums(MonitorMode),
    PickRootFolder(String),
    /// Whether to search for those albums once the artist is added.
    SearchNow(bool),
    Add,
    /// Save changes to an artist from their page.
    Change {
        artist: Mbid,
        name: String,
        changes: ArtistChanges,
    },
    /// Choose what to do with the existing albums, without doing it yet.
    PickExisting(ExistingChoice),
    ApplyExisting,
    /// Search for the albums that are wanted.
    Search,
    /// The work running for an artist finished. For a search, with the number of albums.
    Done(Mbid, Result<usize, String>),
}

const EXPLANATION_HEIGHT: f32 = 34.0;
/// Long paths are cut off instead of squeezing their label.
const ROOT_FOLDER_WIDTH: f32 = 260.0;

/// Something Lidarr is asked to do about an artist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Add(RequestOptions),
    Change(ArtistChanges),
    /// Set once which of the listed albums are wanted.
    Existing(MonitorMode),
    Search,
}

/// What's on its way to Lidarr for one artist. One thing at a time: Lidarr saves an artist as a
/// whole, so two at once could undo each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Work {
    pub name: String,
    pub running: Step,
    /// Changes made meanwhile, to send next.
    pub next: ArtistChanges,
}

/// The running work by artist. It goes on when the window closes.
#[derive(Debug, Default)]
pub struct Working(HashMap<Mbid, Work>);

impl Working {
    pub fn get(&self, artist: &Mbid) -> Option<&Work> {
        self.0.get(artist)
    }

    /// Take on something to do. Returns the step to run now, if any: a change waits while
    /// something else runs, anything else is dropped then.
    pub fn start(&mut self, artist: &Mbid, name: &str, step: Step) -> Option<Step> {
        if let Some(work) = self.0.get_mut(artist) {
            if let Step::Change(changes) = step {
                work.next.merge(changes);
            }
            return None;
        }
        let work = Work {
            name: name.to_owned(),
            running: step.clone(),
            next: ArtistChanges::default(),
        };
        self.0.insert(artist.clone(), work);
        Some(step)
    }

    /// The running step is done: returns that work, whose `next` may still have to be started.
    pub fn finish(&mut self, artist: &Mbid) -> Option<Work> {
        self.0.remove(artist)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// The artist's settings as they'll be once Lidarr has taken all changes.
    pub fn shown(&self, artist: &Mbid, saved: &TrackedArtist) -> TrackedArtist {
        let mut shown = saved.clone();
        if let Some(work) = self.get(artist) {
            if let Step::Change(changes) = &work.running {
                shown.apply(changes);
            }
            shown.apply(&work.next);
        }
        shown
    }
}

/// Everything the window shows, as read from Lidarr.
#[derive(Debug, Clone)]
pub struct Details {
    /// `None` when Lidarr doesn't have the artist (yet).
    pub tracked: Option<TrackedArtist>,
    /// Whether Lidarr can find the artist, so that they can be added.
    pub known: bool,
    pub albums: Vec<RemoteAlbum>,
    pub options: AcquisitionOptions,
}

/// The open window.
pub struct Window {
    pub artist: Mbid,
    pub name: String,
    /// The artist's page in Lidarr itself.
    pub web_url: Option<String>,
    pub details: Option<Details>,
    /// How to add the artist, if Lidarr doesn't have them yet.
    pub adding: RequestOptions,
    /// Which request for details is the latest; answers to older ones are outdated.
    check: u64,
    existing: Option<MonitorMode>,
    /// What came of the last thing done here.
    outcome: Option<Result<String, String>>,
}

impl Window {
    /// `defaults` are for adding the artist.
    pub fn new(
        artist: Mbid,
        name: String,
        web_url: Option<String>,
        defaults: RequestOptions,
    ) -> Self {
        Self {
            artist,
            name,
            web_url,
            details: None,
            adding: defaults,
            check: 0,
            existing: None,
            outcome: None,
        }
    }

    /// Start a request for details; its number goes with the answer.
    pub fn next_check(&mut self) -> u64 {
        self.check += 1;
        self.check
    }

    pub fn loaded(&mut self, check: u64, result: Result<Details, String>) {
        if check != self.check {
            return;
        }
        match result {
            Ok(details) => self.details = Some(details),
            Err(error) => self.outcome = Some(Err(format!("Couldn't reach Lidarr: {error}"))),
        }
    }

    pub fn title(&self) -> String {
        match &self.details {
            None => self.name.clone(),
            Some(details) if details.tracked.is_none() && details.known => {
                format!("Add {} to Lidarr", self.name)
            }
            Some(_) => format!("{} in Lidarr", self.name),
        }
    }

    /// Whether the window is about an artist Lidarr has.
    pub fn is_tracked(&self) -> bool {
        self.details
            .as_ref()
            .is_some_and(|details| details.tracked.is_some())
    }

    /// Use these settings for adding the artist.
    pub fn set(&mut self, changes: &ArtistChanges) {
        let adding = &mut self.adding;
        adding.monitored = changes.monitored.unwrap_or(adding.monitored);
        adding.new_albums = changes.new_albums.unwrap_or(adding.new_albums);
        adding.quality_profile_id = changes.quality_profile_id.or(adding.quality_profile_id);
        adding.metadata_profile_id = changes.metadata_profile_id.or(adding.metadata_profile_id);
    }

    /// How to add the artist, with everything that was left open filled in as shown.
    pub fn request(&self) -> Option<RequestOptions> {
        let options = &self.details.as_ref()?.options;
        let adding = &self.adding;
        let effective = options.effective(
            adding.root_folder.as_deref(),
            adding.quality_profile_id,
            adding.metadata_profile_id,
        );
        Some(RequestOptions {
            root_folder: effective.root_folder,
            quality_profile_id: effective.quality_profile_id,
            metadata_profile_id: effective.metadata_profile_id,
            ..adding.clone()
        })
    }

    pub fn pick(&mut self, mode: Option<MonitorMode>) {
        self.existing = mode;
        self.outcome = None;
    }

    pub fn picked(&self) -> Option<MonitorMode> {
        self.existing
    }

    /// Something was asked of Lidarr here.
    pub fn started(&mut self) {
        self.outcome = None;
    }

    /// What was asked is done.
    pub fn done(&mut self, step: &Step, result: Result<usize, String>) {
        if let (Step::Change(changes), Ok(_), Some(details)) = (step, &result, &mut self.details)
            && let Some(tracked) = &mut details.tracked
        {
            tracked.apply(changes);
        }
        if matches!((step, &result), (Step::Existing(_), Ok(_))) {
            self.existing = None;
        }
        self.outcome = Some(match result {
            Ok(count) => Ok(done_line(step, count)),
            Err(error) => Err(failed_line(step, &error)),
        });
    }
}

/// What to say in the window once something worked.
fn done_line(step: &Step, count: usize) -> String {
    match step {
        Step::Add(_) => "Added to Lidarr".to_owned(),
        Step::Change(_) => "Saved in Lidarr".to_owned(),
        Step::Existing(_) => "Changed in Lidarr".to_owned(),
        Step::Search => searching(count),
    }
}

fn searching(count: usize) -> String {
    match count {
        0 => "There was nothing left to search for".to_owned(),
        count => format!(
            "Lidarr is searching for {}",
            format::count(count as u64, "album", "albums")
        ),
    }
}

fn failed_line(step: &Step, error: &str) -> String {
    match step {
        Step::Add(_) => format!("Lidarr didn't add them: {error}"),
        Step::Change(_) | Step::Existing(_) => format!("Lidarr didn't save that: {error}"),
        Step::Search => format!("The search didn't start: {error}"),
    }
}

/// What to say when the window isn't open.
pub fn announcement(name: &str, step: &Step, result: &Result<usize, String>) -> String {
    match (step, result) {
        (_, Err(error)) => format!("{name}: {}", failed_line(step, error)),
        (Step::Add(options), Ok(_)) => {
            if options.search_now && options.monitored && options.monitor != MonitorMode::None {
                format!("Added {name} to Lidarr, searching for the albums you want")
            } else {
                format!("Added {name} to Lidarr")
            }
        }
        (
            Step::Change(ArtistChanges {
                monitored: Some(true),
                ..
            }),
            Ok(_),
        ) => format!("Lidarr is monitoring {name} now"),
        (Step::Change(_) | Step::Existing(_), Ok(_)) => format!("Saved {name} in Lidarr"),
        (Step::Search, Ok(count)) => format!("{name}: {}", searching(*count)),
    }
}

/// "Monitor new albums" in Lidarr's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewAlbumsChoice(pub NewAlbums);

const NEW_ALBUMS: [NewAlbumsChoice; 3] = [
    NewAlbumsChoice(NewAlbums::All),
    NewAlbumsChoice(NewAlbums::New),
    NewAlbumsChoice(NewAlbums::None),
];

impl fmt::Display for NewAlbumsChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            NewAlbums::All => "All Albums",
            NewAlbums::New => "New Albums",
            NewAlbums::None => "No New Albums",
        })
    }
}

fn new_albums_note(new_albums: NewAlbums) -> &'static str {
    match new_albums {
        NewAlbums::All => "Lidarr wants every album it adds to its list, old releases too.",
        NewAlbums::New => "Lidarr wants albums that come out after the latest one it lists.",
        NewAlbums::None => "Lidarr never wants an album by itself; you pick them.",
    }
}

/// A one-time change to the existing albums, in Lidarr's words; `None` makes no change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExistingChoice(pub Option<MonitorMode>);

const EXISTING: [ExistingChoice; 8] = [
    ExistingChoice(None),
    ExistingChoice(Some(MonitorMode::All)),
    ExistingChoice(Some(MonitorMode::Future)),
    ExistingChoice(Some(MonitorMode::Missing)),
    ExistingChoice(Some(MonitorMode::Existing)),
    ExistingChoice(Some(MonitorMode::First)),
    ExistingChoice(Some(MonitorMode::Latest)),
    ExistingChoice(Some(MonitorMode::None)),
];

impl fmt::Display for ExistingChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            None => "No Change",
            Some(MonitorMode::All) => "All Albums",
            Some(MonitorMode::Future) => "Future Albums",
            Some(MonitorMode::Missing) => "Missing Albums",
            Some(MonitorMode::Existing) => "Existing Albums",
            Some(MonitorMode::First) => "First Album",
            Some(MonitorMode::Latest) => "Latest Album",
            Some(MonitorMode::None) => "None",
        })
    }
}

fn existing_meaning(mode: MonitorMode) -> &'static str {
    match mode {
        MonitorMode::All => "Every album Lidarr lists.",
        MonitorMode::Future => "Only albums that aren't out yet.",
        MonitorMode::Missing => "Only albums you have nothing of.",
        MonitorMode::Existing => "Only albums you have something of.",
        MonitorMode::First => "Only the first album.",
        MonitorMode::Latest => "Only the latest album.",
        MonitorMode::None => "No album at all. This turns off “Monitored” too.",
    }
}

/// Which albums to want of a new artist, in Lidarr's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlbumsChoice(pub MonitorMode);

const ALBUMS: [AlbumsChoice; 7] = [
    AlbumsChoice(MonitorMode::All),
    AlbumsChoice(MonitorMode::Future),
    AlbumsChoice(MonitorMode::Missing),
    AlbumsChoice(MonitorMode::Existing),
    AlbumsChoice(MonitorMode::First),
    AlbumsChoice(MonitorMode::Latest),
    AlbumsChoice(MonitorMode::None),
];

impl fmt::Display for AlbumsChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        ExistingChoice(Some(self.0)).fmt(f)
    }
}

/// What monitoring only some of the existing albums would change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Effect {
    /// Incomplete albums that become wanted.
    wanted: usize,
    /// Incomplete albums that no longer are.
    dropped: usize,
    /// Complete albums that become monitored, so that better copies replace them.
    upgradable: usize,
}

fn effect(mode: MonitorMode, albums: &[RemoteAlbum], today: &str) -> Effect {
    let mut effect = Effect::default();
    for (album, monitored) in albums.iter().zip(mode.monitors(albums, today)) {
        let complete = match album.state {
            AlbumAcquisitionState::Available => true,
            // On its way already.
            AlbumAcquisitionState::Downloading { .. } => continue,
            _ => false,
        };
        match (album.monitored, monitored, complete) {
            (false, true, false) => effect.wanted += 1,
            (true, false, false) => effect.dropped += 1,
            (false, true, true) => effect.upgradable += 1,
            _ => {}
        }
    }
    effect
}

impl Effect {
    fn describe(self) -> String {
        let albums = |count: usize| format::count(count as u64, "album", "albums");
        let more_albums = |count: usize| format::count(count as u64, "more album", "more albums");
        let wanted = match (self.wanted, self.dropped) {
            (0, 0) => None,
            (more, 0) => Some(format!("You'll want {}.", more_albums(more))),
            (0, fewer) => Some(format!("You'll stop wanting {}.", albums(fewer))),
            (more, fewer) => Some(format!(
                "You'll want {}, and stop wanting {fewer}.",
                more_albums(more)
            )),
        };
        let upgradable = (self.upgradable > 0)
            .then(|| format!("Lidarr may upgrade {} you have.", albums(self.upgradable)));
        let parts: Vec<String> = [wanted, upgradable].into_iter().flatten().collect();
        if parts.is_empty() {
            "No album becomes wanted or unwanted.".to_owned()
        } else {
            parts.join(" ")
        }
    }
}

/// "12 albums in Lidarr  ·  7 complete  ·  3 wanted"
fn summary(albums: &[RemoteAlbum]) -> String {
    if albums.is_empty() {
        return "No albums in Lidarr yet".to_owned();
    }
    let complete = albums
        .iter()
        .filter(|album| album.state == AlbumAcquisitionState::Available)
        .count();
    let wanted = albums.iter().filter(|album| album.is_wanted()).count();
    format!(
        "{} in Lidarr  ·  {complete} complete  ·  {wanted} wanted",
        format::count(albums.len() as u64, "album", "albums")
    )
}

/// How many albums an artist who isn't monitored has that Lidarr won't keep looking for.
pub fn neglected(tracked: &TrackedArtist, albums: &[RemoteAlbum]) -> usize {
    if tracked.monitored {
        return 0;
    }
    albums.iter().filter(|album| album.is_wanted()).count()
}

fn send(event: Event) -> Message {
    Message::ArtistSettings(event)
}

fn profile_list(
    profiles: &[NamedOption],
    chosen: Option<i64>,
    change: impl Fn(i64) -> Message + 'static,
) -> Element<'static, Message> {
    let choices: Vec<Choice> = profiles.iter().cloned().map(Choice).collect();
    let chosen = choices
        .iter()
        .find(|choice| Some(choice.0.id) == chosen)
        .cloned();
    pick_list(choices, chosen, move |choice| change(choice.0.id)).into()
}

/// The window's content, under its title.
pub fn view<'a>(window: &'a Window, working: &Working) -> Element<'a, Message> {
    let work = working.get(&window.artist);
    let status = status(window, work);
    let Some(details) = &window.details else {
        // An error takes the place of the loading line.
        return status.unwrap_or_else(|| note("Asking Lidarr…"));
    };
    // Always there, so that the window doesn't move under the pointer.
    let status = status.unwrap_or_else(|| note(" "));
    let free = work.is_none();
    match &details.tracked {
        Some(saved) => {
            let tracked = working.shown(&window.artist, saved);
            let today = music_core::today();
            let albums = &details.albums;
            column![
                note(summary(albums)),
                settings(
                    &details.options,
                    tracked.monitored,
                    tracked.new_albums,
                    tracked.quality_profile_id,
                    tracked.metadata_profile_id,
                ),
                separator(),
                existing(window, albums, &today, free),
                separator(),
                search_row(window, albums, &today, free),
                status,
            ]
            .spacing(16)
            .into()
        }
        None if details.known => add_form(window, &details.options, free, status),
        None => note(format!("Lidarr doesn't know {}.", window.name)),
    }
}

/// The settings an artist has in Lidarr, or will have.
fn settings<'a>(
    options: &AcquisitionOptions,
    monitored: bool,
    new_albums: NewAlbums,
    quality: Option<i64>,
    metadata: Option<i64>,
) -> Element<'a, Message> {
    let set = |changes: ArtistChanges| send(Event::Set(changes));
    column![
        column![
            setting(
                "Monitored",
                toggler(monitored)
                    .on_toggle(move |on| set(ArtistChanges {
                        monitored: Some(on),
                        ..ArtistChanges::default()
                    }))
                    .into(),
            ),
            note(if monitored {
                "Lidarr keeps looking for the albums you want."
            } else {
                "Lidarr doesn't look for anything by this artist on its own."
            }),
        ]
        .spacing(4),
        column![
            setting(
                "Monitor new albums",
                pick_list(
                    NEW_ALBUMS,
                    Some(NewAlbumsChoice(new_albums)),
                    move |choice| set(ArtistChanges {
                        new_albums: Some(choice.0),
                        ..ArtistChanges::default()
                    }),
                )
                .into(),
            ),
            note(new_albums_note(new_albums)),
        ]
        .spacing(4),
        setting(
            "Quality profile",
            profile_list(&options.quality_profiles, quality, move |id| set(
                ArtistChanges {
                    quality_profile_id: Some(id),
                    ..ArtistChanges::default()
                }
            )),
        ),
        column![
            setting(
                "Metadata profile",
                profile_list(&options.metadata_profiles, metadata, move |id| set(
                    ArtistChanges {
                        metadata_profile_id: Some(id),
                        ..ArtistChanges::default()
                    }
                )),
            ),
            note("Decides which kinds of releases Lidarr lists."),
        ]
        .spacing(4),
    ]
    .spacing(16)
    .into()
}

/// The choices for an artist Lidarr doesn't have yet.
fn add_form<'a>(
    window: &'a Window,
    options: &AcquisitionOptions,
    free: bool,
    status: Element<'a, Message>,
) -> Element<'a, Message> {
    let Some(request) = window.request() else {
        return status;
    };
    let mode = request.monitor;
    let roots: Vec<String> = options
        .root_folders
        .iter()
        .map(|root| root.path.clone())
        .collect();
    let root = container(pick_list(roots, request.root_folder, |path| {
        send(Event::PickRootFolder(path))
    }))
    .max_width(ROOT_FOLDER_WIDTH);
    let mut search = toggler(request.search_now && mode != MonitorMode::None);
    if mode != MonitorMode::None {
        search = search.on_toggle(|on| send(Event::SearchNow(on)));
    }
    let add = button(text(if free { "Add" } else { "Adding…" }).size(14))
        .padding([8, 20])
        .style(theme::primary_pill)
        .on_press_maybe(free.then(|| send(Event::Add)));
    column![
        settings(
            options,
            request.monitored,
            request.new_albums,
            request.quality_profile_id,
            request.metadata_profile_id,
        ),
        setting("Root folder", root.into()),
        separator(),
        column![
            setting(
                "Existing albums",
                pick_list(ALBUMS, Some(AlbumsChoice(mode)), |choice| {
                    send(Event::PickAlbums(choice.0))
                })
                .into(),
            ),
            note(match mode {
                MonitorMode::None => "None yet: you pick them after adding the artist.",
                mode => existing_meaning(mode),
            }),
        ]
        .spacing(4),
        setting("Search for them right away", search.into()),
        separator(),
        row![container(status).width(Fill), add]
            .spacing(16)
            .align_y(Alignment::Center),
    ]
    .spacing(16)
    .into()
}

fn separator<'a>() -> Element<'a, Message> {
    container(Space::new().height(1).width(Fill))
        .style(theme::separator)
        .into()
}

fn existing<'a>(
    window: &Window,
    albums: &[RemoteAlbum],
    today: &str,
    free: bool,
) -> Element<'a, Message> {
    let explanation = match window.existing {
        None => "A one-time change to the albums Lidarr lists now.".to_owned(),
        Some(mode) => format!(
            "{} {}",
            existing_meaning(mode),
            effect(mode, albums, today).describe()
        ),
    };
    let apply = (free && window.existing.is_some()).then(|| send(Event::ApplyExisting));
    let control = row![
        pick_list(EXISTING, Some(ExistingChoice(window.existing)), |choice| {
            send(Event::PickExisting(choice))
        }),
        button(text("Apply").size(14))
            .padding([6, 14])
            .style(theme::pill)
            .on_press_maybe(apply),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    column![
        setting("Existing albums", control.into()),
        // Room for two lines, for the same reason.
        container(note(explanation)).height(EXPLANATION_HEIGHT),
    ]
    .spacing(4)
    .into()
}

fn search_row<'a>(
    window: &Window,
    albums: &[RemoteAlbum],
    today: &str,
    free: bool,
) -> Element<'a, Message> {
    let count = albums
        .iter()
        .filter(|album| album.is_findable(today))
        .count();
    let label = match count {
        0 => "Nothing to search for".to_owned(),
        count => format!(
            "Search for {}",
            format::count(count as u64, "wanted album", "wanted albums")
        ),
    };
    let search = button(
        row![icon(Icon::Refresh, 16.0), text(label).size(14)]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .padding([8, 16])
    .style(theme::pill)
    .on_press_maybe((free && count > 0).then(|| send(Event::Search)));
    let open = window
        .web_url
        .clone()
        .map(crate::screens::lidarr::open_button);
    row![search, Space::new().width(Fill)]
        .push(open)
        .align_y(Alignment::Center)
        .into()
}

/// What's going on with Lidarr, or what came of it.
fn status<'a>(window: &Window, work: Option<&Work>) -> Option<Element<'a, Message>> {
    let line = |message: String, color: Color| Some(text(message).size(13).color(color).into());
    if let Some(work) = work {
        let doing = match work.running {
            Step::Add(_) => "Adding to Lidarr…",
            Step::Change(_) | Step::Existing(_) => "Saving in Lidarr…",
            Step::Search => "Starting the search…",
        };
        return line(doing.to_owned(), theme::MUTED);
    }
    match window.outcome.clone()? {
        Ok(message) => line(message, theme::SUCCESS),
        Err(message) => line(message, theme::DANGER),
    }
}

/// The artist page's button: where the artist stands in Lidarr. Opens the window.
pub fn button_for<'a>(
    working: &Working,
    artist: &Mbid,
    name: &str,
    saved: &TrackedArtist,
) -> Element<'a, Message> {
    let monitored = working.shown(artist, saved).monitored;
    let (kind, label) = if monitored {
        (Icon::Monitored, "Monitored")
    } else {
        (Icon::NotMonitored, "Not monitored")
    };
    let pill = button(
        row![
            crate::icons::tinted(kind, 16.0, Some(theme::SUCCESS)),
            text(label).size(14)
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([8, 16])
    .style(if monitored {
        theme::lidarr_pill
    } else {
        theme::pill
    })
    .on_press(send(Event::Open {
        artist: artist.clone(),
        name: name.to_owned(),
    }));
    widgets::with_tip(pill, "Lidarr's settings for this artist")
}

/// A warning for the artist page when wanted albums aren't being looked for.
pub fn neglected_note<'a>(
    working: &Working,
    artist: &Mbid,
    name: &'a str,
    saved: &TrackedArtist,
    albums: &[RemoteAlbum],
) -> Option<Element<'a, Message>> {
    let count = neglected(&working.shown(artist, saved), albums);
    if count == 0 {
        return None;
    }
    let what = match count {
        1 => "the album you want".to_owned(),
        count => format!("the {count} albums you want"),
    };
    let monitor = send(Event::Change {
        artist: artist.clone(),
        name: name.to_owned(),
        changes: ArtistChanges {
            monitored: Some(true),
            ..ArtistChanges::default()
        },
    });
    Some(
        container(
            row![
                text(format!(
                    "Lidarr isn't monitoring {name}, so it won't keep looking for {what}."
                ))
                .size(14)
                .width(Fill),
                widgets::pill_button(Icon::Monitored, "Monitor", Some(monitor)),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        )
        .padding([12, 16])
        .max_width(860)
        .style(theme::card)
        .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: &str = "2026-12-26";

    fn tracked(monitored: bool) -> TrackedArtist {
        TrackedArtist {
            provider_id: "5".into(),
            monitored,
            new_albums: NewAlbums::None,
            quality_profile_id: Some(1),
            metadata_profile_id: Some(1),
            album_count: None,
            track_file_count: None,
        }
    }

    fn album(have: u32, monitored: bool, date: &str) -> RemoteAlbum {
        RemoteAlbum {
            provider_id: Some("1".into()),
            mbid: Mbid::new("rg"),
            title: "Album".into(),
            artist_name: "Band".into(),
            artist_mbid: None,
            year: None,
            release_date: Some(date.into()),
            release_type: "album".into(),
            secondary_types: Vec::new(),
            cover_url: None,
            track_count: Some(10),
            state: match have {
                0 => AlbumAcquisitionState::Missing { monitored },
                10 => AlbumAcquisitionState::Available,
                have => AlbumAcquisitionState::Partial { have, total: 10 },
            },
            monitored,
            last_search: None,
        }
    }

    fn monitored(on: bool) -> ArtistChanges {
        ArtistChanges {
            monitored: Some(on),
            ..ArtistChanges::default()
        }
    }

    fn quality(id: i64) -> ArtistChanges {
        ArtistChanges {
            quality_profile_id: Some(id),
            ..ArtistChanges::default()
        }
    }

    #[test]
    fn changes_go_to_lidarr_one_at_a_time() {
        let band = Mbid::new("band");
        let saved = tracked(false);
        let mut working = Working::default();
        assert_eq!(
            working.start(&band, "Band", Step::Change(monitored(true))),
            Some(Step::Change(monitored(true)))
        );
        // These wait, and show already.
        assert_eq!(working.start(&band, "Band", Step::Change(quality(2))), None);
        assert_eq!(working.start(&band, "Band", Step::Change(quality(3))), None);
        let shown = working.shown(&band, &saved);
        assert!(shown.monitored);
        assert_eq!(shown.quality_profile_id, Some(3));
        // A search doesn't.
        assert_eq!(working.start(&band, "Band", Step::Search), None);
        // Another artist doesn't have to wait.
        let other = Mbid::new("other");
        assert!(working.start(&other, "Other", Step::Search).is_some());

        let work = working.finish(&band).unwrap();
        assert_eq!(work.running, Step::Change(monitored(true)));
        assert_eq!(work.next, quality(3), "in one go");
        assert_eq!(working.shown(&band, &saved), saved);
        assert!(working.finish(&band).is_none());
    }

    #[test]
    fn a_refused_change_shows_the_old_value_and_why() {
        let mut window = Window::new(
            Mbid::new("band"),
            "Band".into(),
            None,
            RequestOptions::default(),
        );
        let check = window.next_check();
        let details = |saved: TrackedArtist| Details {
            tracked: Some(saved),
            known: true,
            albums: Vec::new(),
            options: AcquisitionOptions::default(),
        };
        window.loaded(check, Ok(details(tracked(false))));

        let step = Step::Change(monitored(true));
        window.done(&step, Err("No such profile".into()));
        let saved = |window: &Window| window.details.clone().unwrap().tracked.unwrap();
        assert!(!saved(&window).monitored);
        assert_eq!(
            window.outcome,
            Some(Err("Lidarr didn't save that: No such profile".into()))
        );

        window.done(&step, Ok(0));
        assert!(saved(&window).monitored);

        // An answer that was asked for before the change doesn't bring the old value back.
        let current = window.next_check();
        window.loaded(check, Ok(details(tracked(false))));
        assert!(saved(&window).monitored);
        window.loaded(current, Ok(details(tracked(false))));
        assert!(!saved(&window).monitored);
    }

    #[test]
    fn adding_uses_what_the_window_shows() {
        let named = |id: i64| NamedOption {
            id,
            name: format!("#{id}"),
        };
        let root = |path: &str| music_core::RootFolder {
            path: path.into(),
            default_quality_profile_id: Some(2),
            default_metadata_profile_id: None,
        };
        // The settings name a quality profile that's gone.
        let defaults = RequestOptions {
            root_folder: Some("/b".into()),
            quality_profile_id: Some(9),
            search_now: true,
            ..RequestOptions::default()
        };
        let mut window = Window::new(Mbid::new("band"), "Band".into(), None, defaults);
        assert_eq!(window.request(), None, "still loading");
        let check = window.next_check();
        let details = Details {
            tracked: None,
            known: true,
            albums: Vec::new(),
            options: AcquisitionOptions {
                root_folders: vec![root("/a"), root("/b")],
                quality_profiles: vec![named(1), named(2)],
                metadata_profiles: vec![named(4), named(5)],
            },
        };
        window.loaded(check, Ok(details));
        assert!(!window.is_tracked());
        assert_eq!(window.title(), "Add Band to Lidarr");

        window.set(&monitored(false));
        window.set(&ArtistChanges {
            metadata_profile_id: Some(5),
            new_albums: Some(NewAlbums::New),
            ..ArtistChanges::default()
        });
        assert_eq!(
            window.request(),
            Some(RequestOptions {
                root_folder: Some("/b".into()),
                quality_profile_id: Some(2),
                metadata_profile_id: Some(5),
                monitored: false,
                monitor: MonitorMode::None,
                new_albums: NewAlbums::New,
                search_now: true,
            })
        );
    }

    #[test]
    fn the_effect_on_existing_albums_is_told_beforehand() {
        let albums = [
            album(10, false, "2001-01-01"),
            album(0, false, "2005-01-01"),
            album(4, false, "2010-01-01"),
            album(0, true, "2015-01-01"),
            album(0, true, "2030-01-01"),
        ];
        let describe = |mode| effect(mode, &albums, TODAY).describe();
        assert_eq!(
            describe(MonitorMode::All),
            "You'll want 2 more albums. Lidarr may upgrade 1 album you have."
        );
        assert_eq!(
            describe(MonitorMode::Future),
            "You'll stop wanting 1 album."
        );
        assert_eq!(
            describe(MonitorMode::First),
            "You'll stop wanting 2 albums. Lidarr may upgrade 1 album you have."
        );
        assert_eq!(describe(MonitorMode::Missing), "You'll want 1 more album.");
        assert_eq!(
            describe(MonitorMode::Latest),
            "You'll stop wanting 1 album."
        );
        assert_eq!(
            effect(MonitorMode::Existing, &albums, TODAY),
            Effect {
                wanted: 1,
                dropped: 1,
                upgradable: 1
            }
        );
        assert_eq!(
            effect(MonitorMode::Latest, &albums[..1], TODAY).describe(),
            "Lidarr may upgrade 1 album you have."
        );
        assert_eq!(
            effect(MonitorMode::None, &albums[..1], TODAY).describe(),
            "No album becomes wanted or unwanted."
        );
        let downloading = RemoteAlbum {
            state: AlbumAcquisitionState::Downloading { progress: 0.5 },
            ..album(0, false, "2005-01-01")
        };
        assert_eq!(
            effect(MonitorMode::All, &[downloading], TODAY),
            Effect::default()
        );
        assert_eq!(
            summary(&albums),
            "5 albums in Lidarr  ·  1 complete  ·  2 wanted"
        );
    }

    #[test]
    fn only_unmonitored_artists_have_neglected_albums() {
        let albums = [
            album(0, true, "2015-01-01"),
            album(4, true, "2015-01-01"),
            album(10, true, "2015-01-01"),
            album(0, false, "2015-01-01"),
        ];
        assert_eq!(neglected(&tracked(false), &albums), 2);
        assert_eq!(neglected(&tracked(true), &albums), 0);
        assert_eq!(neglected(&tracked(false), &albums[2..]), 0);
    }
}
