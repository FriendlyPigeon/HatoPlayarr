//! Application state, messages and the top-level update/view.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use audio_engine::{MpvMeter, PlaybackEngine};
use discovery::{HistoryCursor, ImportWatcher, LibraryArtists};
use iced::widget::image::Handle;
use iced::widget::operation::{focus, scroll_by, scroll_to, select_all};
use iced::widget::scrollable::{AbsoluteOffset, Viewport};
use iced::widget::{Stack, column, container, row, stack};
use iced::{Element, Fill, Point, Size, Subscription, Task, Theme, event, keyboard, mouse, window};
use music_core::text::normalize_name;
use music_core::{
    AcquisitionProvider, Album, AlbumAcquisitionState, AlbumDetail, AlbumId, AlbumSort, Artist,
    ArtistId, ArtistInfo, ArtistProfile, ArtistProfileProvider, DownloadItem, FailedItem, Genre,
    ImportedItem, LibraryItemId, LibraryProvider, LyricsProvider, Mbid, Page as ResultPage,
    Playlist, PlaylistDetail, PlaylistId, ProviderError, RemoteAlbum, RemoteArtist, RemoteTrack,
    RequestTarget, SearchLimits, SearchResults, SimilarArtist, SimilarityProvider, Song, SongId,
    SongSort, StreamOptions,
};
use player::{
    Gap, LevelStore, Levels, PlaybackStatus, PlayerCommand, PlayerConfig, PlayerEvent,
    PlayerHandle, PlayerSnapshot, SleepTimer, Taken, WaitingAlbum, When,
};
use rand::seq::SliceRandom;
use souvlaki::{MediaControlEvent, MediaPosition, SeekDirection};

use crate::artist_settings::{self, Step, Window, Working};
use crate::dialog::{self, Dialog};
use crate::downloads::{self, Downloads};
use crate::drag::{self, Drag, Speeds};
use crate::icons::Icon;
use crate::images::{self, ImageKey, ImageSource, Images};
use crate::lyrics;
use crate::media_controls::{self, Mpris};
use crate::menu::{self, Menu, Target};
use crate::now_playing;
use crate::panels::{self, Panel, SidePanel};
use crate::persist::{self, Session};
use crate::player_bridge;
use crate::pointer::{self, Held};
use crate::presence;
use crate::releases;
use crate::reorder::{self, ListId, Moving};
use crate::router::{Page, PageId, Route, Router};
use crate::screens::albums::SortChoice;
use crate::screens::lidarr::{Ctx, RemoteData, Section, album_actions, artist_route};
use crate::screens::profile::Profile;
use crate::screens::search::RemoteResults;
use crate::screens::settings::{self as settings_screen, Form, FormMessage, Status};
use crate::screens::{
    Screen, activity, album, albums, artist, artists, favorites, genres, home, playlist, playlists,
    remote_album, remote_artist, search, songs, wanted,
};
use crate::selection::{self, Action, Reach, Row, Selection};
use crate::services::{self, Connection, LidarrConnection, describe};
use crate::settings::{self, NavidromeSettings, Paths, Settings};
use crate::source::{self, Added, Removed, SongSource};
use crate::suggestions::{self, Suggestions};
use crate::theme;
use crate::ui;
use crate::viewer::{self, Viewer};
use crate::waiting::{self, Waiting};
use crate::widgets::{self, MAIN_SCROLL, SongRows};

const TOAST_TIMEOUT: Duration = Duration::from_secs(5);
/// For a message with a button.
const TOAST_ACTION_TIMEOUT: Duration = Duration::from_secs(10);
const SAVE_INTERVAL: Duration = Duration::from_secs(5);
/// How often new loudness measurements are saved: a big file, and cheap to lose a few of.
const SAVE_LEVELS_INTERVAL: Duration = Duration::from_secs(30);
const MEDIA_KEY_SEEK: Duration = Duration::from_secs(10);
/// How many times Ctrl+Up goes from silent to full volume.
const VOLUME_STEPS: f32 = 20.0;
/// The sleep timer's choices, in minutes.
const SLEEP_TIMES: [(u64, &str); 5] = [
    (15, "15 minutes"),
    (30, "30 minutes"),
    (45, "45 minutes"),
    (60, "1 hour"),
    (120, "2 hours"),
];
/// How often to look for finished imports (to rescan the library) and failed downloads.
const HISTORY_CHECK: Duration = Duration::from_secs(60);
/// Lidarr fetches a new artist's albums in the background; look again after this long.
const ARTIST_REFRESH_DELAY: Duration = Duration::from_secs(6);
/// Most similar artists fetched for an artist page.
const SIMILAR_ARTISTS: u32 = 40;
/// Position reports come every 250 ms; a lyric line starting sooner than this gets its own wake-up.
const LYRICS_TICK_WITHIN: Duration = Duration::from_millis(300);
pub const SEARCH_INPUT: &str = "search-input";
const NO_PLAYBACK: &str = "Audio playback isn't available (libmpv failed to start)";

#[derive(Debug, Clone)]
pub enum Message {
    Navigate(Route),
    Back,
    Forward,
    Page(PageId, PageMessage),
    /// Open the album grid with a specific sort ("See all" on Home).
    OpenAlbums(SortChoice),
    SearchInput(String),
    SearchSubmit,

    Connected(Result<Connection, String>),
    LidarrConnected(Result<LidarrConnection, String>),
    LibraryArtistsLoaded(Result<Vec<Artist>, String>),
    /// Similar artists for the Suggestions panel, for the artist with this MBID.
    SuggestionsLoaded(Mbid, Result<Vec<SimilarArtist>, String>),
    /// Lidarr's search for an artist's MusicBrainz ID by (normalized) name finished.
    ArtistMbidFound {
        name: String,
        result: Result<Option<Mbid>, String>,
    },
    Settings(FormMessage),

    /// Request music through the acquisition provider.
    Acquire(Acquire),
    /// Re-check acquisition state on the current page (after a request).
    RefreshAcquisition,
    OpenUrl(String),
    HistoryTick,
    HistoryChecked {
        imported: Result<Vec<ImportedItem>, String>,
        failed: Result<Vec<FailedItem>, String>,
    },
    Rescanned(Result<(), String>),
    ReloadLibraryArtists,

    /// Time to check the download queue.
    DownloadsTick,
    /// A numbered check of the download queue finished.
    DownloadsChecked(u64, Result<Vec<DownloadItem>, String>),
    /// Lidarr was asked to get fresh progress from its download clients.
    DownloadsRefreshed(Result<(), String>),
    /// Ask before removing or replacing a download.
    Releases(releases::Event),
    /// Ask before searching for everything on the Wanted page.
    AskSearchWanted,
    WantedSearched(Result<(), String>),
    AskDownload {
        item: Box<DownloadItem>,
        action: downloads::Action,
    },
    /// What came of removing or replacing one.
    DownloadChanged(Result<String, String>),

    /// Lidarr's settings for an artist.
    ArtistSettings(artist_settings::Event),

    /// Albums queued before they're in the library.
    Waiting(waiting::Event),

    /// Star or unstar (optimistic; reverted if the server refuses).
    ToggleStar(LibraryItemId, bool),
    /// What came of it: the first refusal, and all it left as they were.
    Starred(bool, Result<(), (Vec<LibraryItemId>, String)>),

    Playlist(PlaylistMessage),
    Dialog(dialog::Event),

    /// A press somewhere in the window (reported before whatever it opens).
    PointerAt(Point),
    /// A drag in the queue or a playlist.
    Reorder(reorder::Event),
    /// Something being dragged into a playlist or the queue.
    Drag(drag::Event),
    /// The pointer moved during a drag.
    DragMoved(Point),
    /// Auto-scroll what's under the drag by one frame's worth.
    DragFrame,
    /// The left button was let go after moving, which ends any drag.
    DragReleased,
    /// A song's row was clicked with Ctrl or Shift held.
    Pick(Target, Reach),
    /// Do something with everything that's selected.
    Selected(Action),
    /// The pointer entered or left the queue.
    OverQueue(bool),
    OpenMenu(Target),
    /// An entry was chosen: close the menu and do it.
    MenuPick(Box<Message>),
    CloseMenu,

    ImageWanted(ImageKey),
    /// Enlarge a picture that's on screen.
    ViewImage(ImageKey),
    CloseImage,
    ImageLoaded(ImageKey, Result<Handle, String>),

    Player(PlayerEvent),
    Control(PlayerCommand),
    /// Fetch an album's songs, then play or queue them.
    PlayAlbum(AlbumId, Placement),
    /// Fetch an artist's songs (discography order), then play or queue them.
    PlayArtist(ArtistId, Placement),
    /// Fetch a playlist's songs, then play or queue them.
    PlayPlaylist(PlaylistId, Placement),
    ShuffleGenre(String),
    /// Play a song, and songs from the library that go well with it.
    StartRadio(Box<Song>),
    /// The same, starting with one of the artist's songs.
    StartArtistRadio(ArtistId, String),
    /// The song for the radio with this name to start with.
    RadioSeedFound(String, Result<Option<Song>, String>),
    Enqueue(Result<Vec<Song>, String>, Placement),
    SeekPreview(f32),
    SeekCommit,
    VolumePreview(f32),
    VolumeCommit,
    MediaKey(MediaControlEvent),

    /// The large view of what's playing.
    NowPlaying(now_playing::Event),
    /// Open or close the side bar with the queue, lyrics and suggestions.
    ToggleSide,
    Panels(panels::Event),
    /// Fold the lyrics, or unfold them, opening the side bar if need be.
    ToggleLyrics,
    Lyrics(lyrics::Event),
    Presence(presence::Event),
    QueueScrolled(Viewport),
    DismissToast(u64),
    /// The button in a message was clicked.
    ToastAction(u64),
    /// Take songs out of the queue again that were just dropped there.
    TakeOut(Vec<u64>),
    /// Put songs back in the queue that were just removed.
    PutBack(Box<Taken>),
    Keyboard(keyboard::Event),
    /// Escape was pressed in a text field, which keeps the key to itself.
    LeftField,
    SaveTick,
    Saved(Result<(), String>),
    CloseRequested(window::Id),
    WindowResized,
    /// Only sent where media keys need the window, see [`media_controls::NEEDS_WINDOW`].
    WindowOpened(window::Id),
    WindowHandle(Option<isize>),
}

/// Messages for one routed page, addressed by its id so late responses can't hit the wrong page.
#[derive(Debug, Clone)]
pub enum PageMessage {
    Scrolled(Viewport),
    Retry,
    Filter(String),
    HomeLoaded(AlbumSort, Result<Vec<Album>, String>),
    AlbumsLoaded {
        generation: u64,
        result: Result<ResultPage<Album>, String>,
    },
    AlbumsSort(AlbumSort),
    AlbumLoaded(Result<AlbumDetail, String>),
    ArtistsLoaded(Result<Vec<Artist>, String>),
    GenresLoaded(Result<Vec<Genre>, String>),
    ArtistLoaded(Result<Artist, String>),
    ArtistAlbumsLoaded(Result<Vec<Album>, String>),
    ArtistInfoLoaded(Result<ArtistInfo, String>),
    TopSongsLoaded(Result<Vec<Song>, String>),
    ToggleBio,
    PlayArtist {
        shuffle: bool,
    },
    SongsLoaded {
        generation: u64,
        result: Result<ResultPage<Song>, String>,
    },
    SongsSort(SongSort),
    FavoritesLoaded(Result<SearchResults, String>),
    SearchLoaded(Result<SearchResults, String>),
    PlaylistLoaded(Result<PlaylistDetail, String>),
    /// Play the page's song list starting at this index.
    PlayFrom(usize),
    PlayAll {
        shuffle: bool,
    },
    QueueAll(Placement),
    QueueOne(usize, Placement),
    RemoteLoaded(Result<RemoteData, String>),
    SimilarLoaded(Result<Vec<SimilarArtist>, String>),
    ProfileLoaded(Result<Option<ArtistProfile>, String>),
    /// What Lidarr says about an album that isn't in the library.
    RemoteAlbumLoaded(Result<Option<RemoteAlbum>, String>),
    RemoteSongsLoaded(Result<Vec<RemoteTrack>, String>),
    /// Show or hide singles, live releases, compilations and other releases.
    ToggleReleases,
    RemoteSearchLoaded(Result<RemoteResults, String>),
    /// Recent imports and failures for the Activity page.
    ActivityLoaded(Result<(Vec<ImportedItem>, Vec<FailedItem>), String>),
    WantedListed(wanted::Range, Result<wanted::Listed, String>),
}

/// Playlists: loading the list, opening dialogs, and what came of changes.
#[derive(Debug, Clone)]
pub enum PlaylistMessage {
    Loaded(Result<Vec<Playlist>, String>),
    /// Open "Add to playlist" for these songs; the text names them for the dialog.
    AddTo(SongSource, String),
    /// Open "Add to playlist" for everything in the queue.
    SaveQueue,
    /// Open "New playlist".
    New,
    /// Ask before deleting.
    ConfirmDelete(Playlist),
    /// Take songs out of a playlist, given where they are, from top to bottom.
    Remove(PlaylistId, Vec<(usize, SongId)>),
    Created {
        result: Result<Playlist, String>,
        /// Open its page (an empty playlist, made from the Playlists page).
        open: bool,
    },
    Added {
        result: Result<Added, String>,
        /// Picked in the dialog, not dropped in the sidebar.
        dialog: bool,
    },
    /// Take songs out again that were just added.
    Undo(Added),
    /// Open "Rename playlist".
    Rename(Playlist),
    Renamed {
        id: PlaylistId,
        name: String,
        result: Result<(), String>,
    },
    Deleted(Playlist, Result<(), String>),
    Removed(PlaylistId, Result<Removed, String>),
    /// Put songs back that were just removed.
    PutBack(Removed),
    ArePutBack(PlaylistId, Result<Removed, String>),
    /// Dragged songs were saved at their new place (or not).
    Moved {
        page: PageId,
        playlist: PlaylistId,
        result: Result<(), String>,
    },
}

#[derive(Debug, Clone)]
pub enum Acquire {
    /// Want an album and search for it (adds it, and its artist, if needed).
    RequestAlbum {
        album: Mbid,
        artist: Mbid,
        title: String,
    },
    /// Add an artist without wanting any of its albums.
    AddArtist { artist: Mbid, name: String },
    /// Search indexers for an album that's already wanted.
    SearchAlbum { album: Mbid, title: String },
    /// Take back a request: the album isn't wanted any more.
    UnwantAlbum { album: Mbid, title: String },
    Done {
        key: Mbid,
        outcome: Result<String, String>,
        change: Acquired,
    },
}

/// What a request to Lidarr changes when it succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Acquired {
    Requested,
    ArtistAdded,
    Unwanted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Replace the queue and start playing.
    Now,
    /// Right after the current song.
    Next,
    /// At the end of the queue.
    Last,
    /// Where it was dropped in the queue.
    At(Gap),
}

pub struct Toast {
    pub id: u64,
    pub text: String,
    pub error: bool,
    /// A button in it, and what that does.
    pub action: Option<(&'static str, Message)>,
}

pub struct App {
    paths: Option<Paths>,
    settings: Settings,
    form: Form,
    engine: Option<Arc<dyn PlaybackEngine>>,
    pub library: Option<Arc<dyn LibraryProvider>>,
    player: Option<PlayerHandle>,
    mpris: Option<Mpris>,
    mpris_cover: Option<ImageKey>,

    pub snapshot: Arc<PlayerSnapshot>,
    pub position: Duration,
    /// When `position` was reported, to tell where playback is in between reports.
    position_at: Instant,
    pub duration: Option<Duration>,
    pub seek_preview: Option<f32>,
    pub volume_preview: Option<f32>,
    session_dirty: bool,
    /// The volume was changed by key or from outside, and is yet to be saved.
    volume_dirty: bool,
    saved_position: Duration,
    /// How loud songs are.
    levels: LevelStore,
    /// The server that `levels` are from.
    levels_server: String,
    levels_saved: Instant,

    pub router: Router,
    pub images: Images,
    pub search: String,
    /// The side bar with the queue, lyrics and suggestions is showing.
    pub side_open: bool,
    pub queue_scroll: f32,
    pub toasts: Vec<Toast>,
    next_toast: u64,
    /// Artists similar to the playing one that aren't in the library (a panel in the side bar).
    pub suggestions: Option<Suggestions>,
    /// MusicBrainz IDs Lidarr found by artist name (normalized) for artists the library has none
    /// for; `None` when it found no single match.
    artist_mbids: HashMap<String, Option<Mbid>>,

    pub lidarr: Option<LidarrConnection>,
    similarity: Option<Arc<dyn SimilarityProvider>>,
    /// Genres, links and releases for artist pages.
    profiles: Option<Arc<dyn ArtistProfileProvider>>,
    online_lyrics: Option<Arc<dyn LyricsProvider>>,
    pub lyrics: lyrics::State,
    presence: presence::State,
    pub library_artists: LibraryArtists,
    pub pending: HashSet<Mbid>,
    pub requested: HashSet<Mbid>,
    pub downloads: Downloads,
    pub waiting: Waiting,
    /// Changes to artists on their way to Lidarr.
    pub working: Working,
    /// Counts searches for an album's releases.
    release_searches: u64,
    imports: ImportWatcher,
    /// Failures have a cursor of their own: the two histories aren't read at the same instant,
    /// so a shared one could skip an entry.
    failures: HistoryCursor,
    history_checking: bool,
    /// Favorites changed this session, over what the loaded data says.
    starred: std::collections::HashMap<LibraryItemId, bool>,
    /// The library's playlists, `None` until first loaded.
    pub playlists: Option<Vec<Playlist>>,
    pub playlists_error: Option<String>,
    pub dialog: Option<Dialog>,
    /// A picture enlarged over the window.
    pub viewer: Option<Viewer>,
    pub now_playing: now_playing::State,
    /// Where the last press happened, for placing its menu.
    pointer: Point,
    pub menu: Option<Menu>,
    /// What's being dragged into a playlist or the queue, or to a new place in its list.
    pub drag: Option<Drag>,
    pub selection: Selection,
    /// The keys that make a click select something.
    pub held: Held,
    /// The pointer is over the queue.
    over_queue: bool,
    /// Held while adding songs to a playlist or taking them out again. One after the other, so
    /// each sees what's there already.
    changing_playlist: Arc<tokio::sync::Mutex<()>>,
}

impl App {
    pub fn boot() -> (Self, Task<Message>) {
        let mut problems = Vec::new();
        if let Err(error) = settings::move_old_folders() {
            problems.push(format!("Couldn't bring your old settings along: {error:#}"));
        }
        let paths = Paths::new()
            .inspect_err(|error| problems.push(format!("Settings won't be saved: {error:#}")))
            .ok();
        let settings = match &paths {
            Some(paths) => Settings::load(paths).unwrap_or_else(|error| {
                problems.push(format!("Couldn't read settings: {error:#}"));
                Settings::default()
            }),
            None => Settings::default(),
        };
        let cover_cache = paths.as_ref().map_or_else(
            || std::env::temp_dir().join("hatoplayarr-covers"),
            |paths| paths.cover_cache.clone(),
        );
        let engine = services::create_engine(&settings.playback)
            .inspect_err(|error| problems.push(error.clone()))
            .ok();
        let mpris = if media_controls::NEEDS_WINDOW {
            None
        } else {
            start_media_keys(None)
        };

        let mut app = Self {
            paths,
            form: Form::from_settings(&settings),
            settings,
            engine,
            library: None,
            player: None,
            mpris,
            mpris_cover: None,
            snapshot: Arc::default(),
            position: Duration::ZERO,
            position_at: Instant::now(),
            duration: None,
            seek_preview: None,
            volume_preview: None,
            session_dirty: false,
            volume_dirty: false,
            saved_position: Duration::ZERO,
            levels: LevelStore::default(),
            levels_server: String::new(),
            levels_saved: Instant::now(),
            router: Router::default(),
            images: Images::new(cover_cache),
            search: String::new(),
            side_open: false,
            queue_scroll: 0.0,
            toasts: Vec::new(),
            next_toast: 0,
            suggestions: None,
            artist_mbids: HashMap::new(),
            lidarr: None,
            similarity: None,
            profiles: None,
            online_lyrics: None,
            lyrics: lyrics::State::new(),
            presence: presence::State::default(),
            library_artists: LibraryArtists::default(),
            pending: HashSet::new(),
            requested: HashSet::new(),
            downloads: Downloads::default(),
            waiting: Waiting::default(),
            working: Working::default(),
            release_searches: 0,
            imports: ImportWatcher::new(),
            failures: HistoryCursor::default(),
            history_checking: false,
            starred: std::collections::HashMap::new(),
            playlists: None,
            playlists_error: None,
            dialog: None,
            viewer: None,
            now_playing: now_playing::State::default(),
            pointer: Point::ORIGIN,
            menu: None,
            drag: None,
            selection: Selection::default(),
            held: Held::default(),
            over_queue: false,
            changing_playlist: Arc::default(),
        };
        app.similarity = services::similarity(app.settings.discovery.listenbrainz);
        app.profiles = services::artist_profiles(app.settings.discovery.listenbrainz);
        app.online_lyrics = services::online_lyrics(app.settings.lyrics.lrclib);
        app.presence.service = services::presence(app.settings.discord.show_playing);

        let mut tasks: Vec<_> = problems
            .into_iter()
            .map(|problem| app.toast(problem, true))
            .collect();
        if app.settings.navidrome.is_configured() {
            app.form.status = Status::Connecting;
            tasks.push(Task::perform(
                services::connect(app.settings.navidrome.clone()),
                Message::Connected,
            ));
        } else {
            tasks.push(app.navigate(Route::Settings));
        }
        if app.settings.lidarr.is_configured() {
            app.form.lidarr_status = Status::Connecting;
            tasks.push(Task::perform(
                services::connect_lidarr(
                    app.settings.lidarr.url.clone(),
                    app.settings.lidarr.api_key.clone(),
                ),
                Message::LidarrConnected,
            ));
        }
        (app, Task::batch(tasks))
    }

    pub fn title(&self) -> String {
        match self.snapshot.current_song() {
            Some(song) => format!("{} — {}", song.title, song.artist_line()),
            None => "HatoPlayarr".into(),
        }
    }

    pub fn theme(&self) -> Theme {
        theme::theme()
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            keyboard::listen().map(Message::Keyboard),
            // Side buttons go back/forward like in a browser, wherever the pointer is.
            event::listen_with(|event, status, _window| match event {
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Back)) => {
                    Some(Message::Back)
                }
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Forward)) => {
                    Some(Message::Forward)
                }
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(keyboard::key::Named::Escape),
                    ..
                }) if status == event::Status::Captured => Some(Message::LeftField),
                _ => None,
            }),
            window::close_requests().map(Message::CloseRequested),
        ];
        if let Some(player) = &self.player {
            subscriptions.push(player_bridge::events(player).map(Message::Player));
            subscriptions.push(iced::time::every(SAVE_INTERVAL).map(|_| Message::SaveTick));
        }
        if let Some(mpris) = &self.mpris {
            subscriptions.push(mpris.events().map(Message::MediaKey));
        } else if media_controls::NEEDS_WINDOW {
            subscriptions.push(window::open_events().map(Message::WindowOpened));
        }
        if self.lyrics_visible() {
            subscriptions.push(window::resize_events().map(|_| Message::WindowResized));
        }
        if self.lyrics.animating() {
            subscriptions
                .push(window::frames().map(|at| Message::Lyrics(lyrics::Event::Frame(at))));
        }
        if self.drag.as_ref().is_some_and(Drag::scrolls) {
            subscriptions.push(window::frames().map(|_| Message::DragFrame));
        }
        if self.lidarr.is_some() {
            // An album waiting in the queue should play soon after it's there.
            let waiting = self.snapshot.queue.waiting();
            let arriving = waiting
                .iter()
                .any(|album| self.downloads.find(&album.mbid).is_some());
            let (history, downloads) = match (arriving, waiting.is_empty()) {
                (true, _) => (downloads::CHECK_OPEN, downloads::CHECK_OPEN),
                (false, false) => (waiting::CHECK, waiting::CHECK),
                (false, true) => (HISTORY_CHECK, downloads::CHECK),
            };
            let downloads = if self.watching_downloads() {
                downloads::CHECK_OPEN
            } else {
                downloads
            };
            subscriptions.push(iced::time::every(history).map(|_| Message::HistoryTick));
            subscriptions.push(iced::time::every(downloads).map(|_| Message::DownloadsTick));
            if !waiting.is_empty() {
                subscriptions.push(
                    iced::time::every(self.waiting.interval())
                        .map(|_| Message::Waiting(waiting::Event::Tick)),
                );
            }
        }
        Subscription::batch(subscriptions)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.handle(message);
        self.check_selection();
        task
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        if matches!(
            message,
            Message::Navigate(_) | Message::Back | Message::Forward | Message::Dialog(_)
        ) {
            // What the menu was about is gone or covered up.
            self.menu = None;
        }
        if matches!(
            message,
            Message::Navigate(_) | Message::Back | Message::Forward
        ) {
            self.drag = None;
        }
        if matches!(
            message,
            Message::Page(_, PageMessage::PlayFrom(_)) | Message::Control(PlayerCommand::JumpTo(_))
        ) {
            // A song was clicked without a key held.
            self.selection.clear();
        }
        match message {
            Message::PointerAt(point) => {
                self.pointer = point;
                // Whatever was dragged was let go without this window hearing of it.
                self.drag = None;
                Task::none()
            }
            Message::OpenMenu(target) => {
                let entries = if self.about_selection(&target) {
                    self.selection_entries()
                } else {
                    self.menu_entries(&target)
                };
                self.menu = (!entries.is_empty()).then(|| Menu {
                    at: self.pointer,
                    entries,
                });
                Task::none()
            }
            Message::MenuPick(message) => {
                self.menu = None;
                self.update(*message)
            }
            Message::CloseMenu => {
                self.menu = None;
                Task::none()
            }
            Message::Pick(target, reach) => {
                self.pick(&target, reach);
                Task::none()
            }
            Message::Selected(action) => self.selected_action(action),
            Message::OverQueue(over) => {
                self.over_queue = over;
                Task::none()
            }
            Message::Reorder(event) => self.reorder_event(event),
            Message::Drag(event) => self.drag_event(event),
            Message::DragMoved(at) => {
                if let Some(drag) = &mut self.drag {
                    drag.at = at;
                }
                Task::none()
            }
            Message::DragFrame => {
                let Some(drag) = &self.drag else {
                    return Task::none();
                };
                let speeds = drag.speeds;
                let lists = [
                    (ui::PLAYLISTS_SCROLL, speeds.playlists),
                    (ui::QUEUE_SCROLL, speeds.queue),
                    (MAIN_SCROLL, speeds.page),
                ];
                Task::batch(
                    lists
                        .into_iter()
                        .filter(|(_, y)| *y != 0.0)
                        .map(|(list, y)| scroll_by(list, AbsoluteOffset { x: 0.0, y })),
                )
            }
            Message::DragReleased => {
                self.drag = None;
                Task::none()
            }
            Message::Navigate(route) => {
                let closed = self.close_now_playing();
                Task::batch([closed, self.navigate(route)])
            }
            Message::Back if self.now_playing.open => self.close_now_playing(),
            Message::Forward if self.now_playing.open => Task::none(),
            Message::Back => {
                self.close_viewer();
                if self.router.back() {
                    Task::batch([self.restore_scroll(), self.load_current()])
                } else {
                    Task::none()
                }
            }
            Message::Forward => {
                self.close_viewer();
                if self.router.forward() {
                    Task::batch([self.restore_scroll(), self.load_current()])
                } else {
                    Task::none()
                }
            }
            Message::Page(id, message) => self.update_page(id, message),
            Message::OpenAlbums(SortChoice(sort)) => {
                let open = self.navigate(Route::Albums);
                let Some(page) = self.router.current_mut() else {
                    return open;
                };
                let Screen::Albums(state) = &mut page.screen else {
                    return open;
                };
                if state.sort == sort {
                    return open;
                }
                state.set_sort(sort);
                page.scroll = 0.0;
                let id = page.id;
                Task::batch([open, self.load_page(id), scroll_to_top()])
            }
            Message::SearchInput(text) => {
                self.search = text;
                Task::none()
            }
            Message::SearchSubmit => {
                let term = self.search.trim().to_owned();
                if term.is_empty() {
                    return Task::none();
                }
                self.navigate(Route::Search(term))
            }

            Message::Connected(result) => self.connected(result),
            Message::LidarrConnected(result) => self.lidarr_connected(result),
            Message::LibraryArtistsLoaded(result) => {
                match result {
                    Ok(artists) => self.library_artists = LibraryArtists::new(&artists),
                    Err(error) => tracing::warn!(%error, "couldn't list library artists"),
                }
                // The playing artist may only now have a MusicBrainz ID to look up.
                self.refresh_suggestions(false)
            }
            Message::SuggestionsLoaded(mbid, result) => {
                if let Some(open) = &mut self.suggestions
                    && open.mbid.as_ref() == Some(&mbid)
                {
                    open.status = match result {
                        Ok(similar) => suggestions::Status::Loaded(similar),
                        Err(error) => suggestions::Status::Failed(error),
                    };
                }
                Task::none()
            }
            Message::ArtistMbidFound { name, result } => match result {
                Ok(mbid) => {
                    self.artist_mbids.insert(name.clone(), mbid);
                    let still_playing = self
                        .suggestions
                        .as_ref()
                        .is_some_and(|open| normalize_name(&open.artist) == name);
                    if still_playing {
                        self.refresh_suggestions(true)
                    } else {
                        Task::none()
                    }
                }
                Err(error) => {
                    // Not remembered, so the next song by them tries again.
                    if let Some(open) = &mut self.suggestions
                        && normalize_name(&open.artist) == name
                    {
                        open.status = suggestions::Status::Failed(error);
                    }
                    Task::none()
                }
            },
            Message::Settings(message) => self.update_settings(message),

            Message::Acquire(action) => self.acquire(action),
            Message::RefreshAcquisition => {
                Task::batch([self.refresh_acquisition(), self.load_artist_settings()])
            }
            Message::OpenUrl(url) => match services::open_url(&url) {
                Ok(()) => Task::none(),
                Err(error) => self.toast(format!("Couldn't open the browser: {error}"), true),
            },
            Message::HistoryTick => self.check_history(),
            Message::HistoryChecked { imported, failed } => self.history_checked(imported, failed),
            Message::Rescanned(result) => {
                if let Err(error) = result {
                    tracing::warn!(%error, "library rescan failed");
                    return Task::none();
                }
                // Give the scan a moment, then pick up new artists for "in library" checks.
                Task::perform(tokio::time::sleep(Duration::from_secs(30)), |()| {
                    Message::ReloadLibraryArtists
                })
            }
            Message::ReloadLibraryArtists => self.load_library_artists(),
            // The Activity page also loads its history here, if it's missing or outdated.
            Message::DownloadsTick if self.watching_downloads() => self.load_current(),
            Message::DownloadsTick => self.check_downloads(false),
            Message::DownloadsChecked(check, result) => self.downloads_checked(check, result),
            Message::DownloadsRefreshed(result) => {
                if let Err(error) = result {
                    tracing::warn!(%error, "couldn't ask Lidarr for fresh download progress");
                }
                Task::none()
            }
            Message::AskDownload { item, action } => {
                self.dialog = Some(Dialog::Download {
                    item,
                    action,
                    busy: false,
                });
                Task::none()
            }
            Message::Releases(event) => self.releases_event(event),
            Message::AskSearchWanted => {
                if let Some(Screen::Wanted(state)) = self.router.current().map(|page| &page.screen)
                {
                    self.dialog = Some(Dialog::SearchWanted {
                        count: state.count(),
                        busy: false,
                    });
                }
                Task::none()
            }
            Message::WantedSearched(result) => {
                if matches!(self.dialog, Some(Dialog::SearchWanted { .. })) {
                    self.dialog = None;
                }
                match result {
                    Ok(()) => self.toast("Lidarr is searching for all wanted albums", false),
                    Err(error) => self.toast(format!("Couldn't start the search: {error}"), true),
                }
            }
            Message::DownloadChanged(result) => {
                if matches!(self.dialog, Some(Dialog::Download { .. })) {
                    self.dialog = None;
                }
                let toast = match result {
                    Ok(done) => self.toast(done, false),
                    Err(error) => self.toast(error, true),
                };
                // Even a failure may have changed the queue, or been about an outdated one.
                Task::batch([toast, self.check_downloads(true)])
            }

            Message::ArtistSettings(event) => self.artist_settings_event(event),
            Message::Waiting(event) => self.waiting_event(event),

            Message::ToggleStar(item, starred) => self.star(vec![item], starred),
            Message::Starred(starred, result) => {
                let toast = match result {
                    Ok(()) => Task::none(),
                    Err((items, error)) => {
                        let undone = items.into_iter().map(|item| (item, !starred));
                        self.starred.extend(undone);
                        self.toast(format!("Couldn't update favorites: {error}"), true)
                    }
                };
                for page in self.router.pages_mut() {
                    if let Screen::Favorites(state) = &mut page.screen {
                        state.stale = true;
                    }
                }
                let refresh = match self.router.current_route() {
                    Some(Route::Favorites) => self.load_current(),
                    _ => Task::none(),
                };
                Task::batch([toast, refresh])
            }
            Message::Playlist(message) => self.playlist_message(message),
            Message::Dialog(event) => self.dialog_event(event),
            Message::ImageWanted(key) => self.load_image(key),
            Message::ViewImage(key) => {
                self.close_viewer();
                let viewer = Viewer::new(key);
                let load = self.load_image(viewer.full().clone());
                self.viewer = Some(viewer);
                load
            }
            Message::CloseImage => {
                self.close_viewer();
                Task::none()
            }
            Message::ImageLoaded(key, result) => {
                // A full-size picture is only kept while it's open.
                if key.size == images::FULL
                    && self.viewer.as_ref().map(Viewer::full) != Some(&key)
                    && self.now_playing.cover.as_ref() != Some(&key)
                {
                    return Task::none();
                }
                let refresh_mpris = self.mpris_cover.as_ref() == Some(&key);
                self.images.loaded(key, result);
                if refresh_mpris {
                    self.update_mpris();
                }
                Task::none()
            }

            Message::Player(event) => self.player_event(event),
            Message::Control(command) => {
                self.send(command);
                Task::none()
            }
            Message::PlayAlbum(id, placement) => {
                self.play_source(SongSource::Album(id), false, placement)
            }
            Message::PlayArtist(id, placement) => {
                self.play_source(SongSource::Artist(id), false, placement)
            }
            Message::ShuffleGenre(genre) => {
                self.play_source(SongSource::Genre(genre), true, Placement::Now)
            }
            Message::StartRadio(song) => {
                let name = format!("“{}”", song.title);
                self.start_radio(name, *song)
            }
            Message::StartArtistRadio(artist, name) => match self.library.clone() {
                Some(library) => Task::perform(source::radio_seed(library, artist), move |seed| {
                    Message::RadioSeedFound(name.clone(), seed)
                }),
                None => Task::none(),
            },
            Message::RadioSeedFound(name, seed) => match seed {
                Ok(Some(song)) => self.start_radio(name, song),
                Ok(None) => self.toast(format!("Found no songs by {name}"), true),
                Err(error) => self.toast(format!("Couldn't start {name} radio: {error}"), true),
            },
            Message::PlayPlaylist(id, placement) => {
                self.play_source(SongSource::Playlist(id), false, placement)
            }
            Message::Enqueue(result, placement) => match result {
                Ok(songs) => self.enqueue(songs, placement, 0),
                Err(error) => self.toast(error, true),
            },
            Message::SeekPreview(seconds) => {
                self.seek_preview = Some(seconds);
                Task::none()
            }
            Message::SeekCommit => {
                if let Some(seconds) = self.seek_preview.take() {
                    self.seek_to(Duration::from_secs_f32(seconds.max(0.0)));
                }
                Task::none()
            }
            Message::VolumePreview(volume) => {
                self.volume_preview = Some(volume);
                if self.snapshot.muted && volume > 0.0 {
                    self.send(PlayerCommand::SetMuted(false));
                }
                self.send(PlayerCommand::SetVolume(volume));
                Task::none()
            }
            Message::VolumeCommit => {
                if let Some(volume) = self.volume_preview.take() {
                    self.settings.playback.volume = volume;
                    return self.save_settings();
                }
                Task::none()
            }
            Message::MediaKey(event) => self.media_key(event),

            Message::WindowResized => self.lyrics_rewrapped(),
            Message::NowPlaying(event) => self.now_playing_event(event),
            // Covered up, so this means the queue rather than the side bar.
            Message::ToggleSide if self.now_playing.open => {
                self.side_open = true;
                let closed = self.close_now_playing();
                let queue = self.fold_panel(Panel::Queue, false);
                Task::batch([closed, queue, self.side_changed()])
            }
            Message::ToggleSide => {
                self.side_open = !self.side_open;
                self.side_changed()
            }
            Message::ToggleLyrics if self.now_playing.open => {
                self.now_playing.lyrics = !self.now_playing.lyrics;
                self.lyrics_shown()
            }
            Message::ToggleLyrics => {
                let show = !self.lyrics_visible();
                self.side_open = true;
                self.fold_panel(Panel::Lyrics, !show)
            }
            Message::Panels(event) => self.panels_event(event),
            Message::Lyrics(event) => self.lyrics_event(event),
            Message::Presence(presence::Event::AlbumFound(album, ids)) => {
                self.presence.albums.insert(album, ids);
                self.update_presence()
            }
            Message::QueueScrolled(viewport) => {
                self.queue_scroll = viewport.absolute_offset().y;
                Task::none()
            }
            Message::ToastAction(id) => {
                let Some(at) = self.toasts.iter().position(|toast| toast.id == id) else {
                    return Task::none();
                };
                match self.toasts.remove(at).action {
                    Some((_, message)) => self.update(message),
                    None => Task::none(),
                }
            }
            Message::DismissToast(id) => {
                self.toasts.retain(|toast| toast.id != id);
                Task::none()
            }
            Message::Keyboard(event) => self.keyboard(event),
            Message::TakeOut(mut uids) => {
                // Not the one that's playing by now: that would skip it.
                let playing = self.snapshot.current().map(|item| item.uid);
                uids.retain(|uid| Some(*uid) != playing);
                self.send(PlayerCommand::Remove(uids));
                Task::none()
            }
            Message::PutBack(taken) => {
                self.send(PlayerCommand::PutBack(taken));
                Task::none()
            }
            Message::LeftField => {
                // Its window should go at once, not only on a second press.
                if self.dialog.as_ref().is_some_and(Dialog::has_field) {
                    self.dialog = None;
                }
                Task::none()
            }
            Message::SaveTick => {
                let volume = if self.volume_dirty {
                    self.save_settings()
                } else {
                    Task::none()
                };
                let session = self.save_session(false);
                if self.levels_saved.elapsed() < SAVE_LEVELS_INTERVAL {
                    return Task::batch([volume, session]);
                }
                Task::batch([volume, session, self.save_levels()])
            }
            Message::Saved(result) => match result {
                Ok(()) => Task::none(),
                Err(error) => {
                    tracing::warn!(%error, "couldn't save the queue or how loud songs are");
                    Task::none()
                }
            },
            Message::WindowOpened(id) => {
                window::run(id, media_controls::window_handle).map(Message::WindowHandle)
            }
            Message::WindowHandle(handle) => {
                self.mpris = start_media_keys(handle);
                self.update_mpris();
                Task::none()
            }
            Message::CloseRequested(id) => {
                // Save synchronously: the process is about to exit.
                if let Some(session) = self.session()
                    && let Some(paths) = &self.paths
                    && let Ok(json) = serde_json::to_string(&session)
                    && let Err(error) = crate::settings::write_file(&paths.queue, &json, false)
                {
                    tracing::warn!(%error, "couldn't save the queue on exit");
                }
                if self.volume_dirty {
                    let _ = self.save_settings();
                }
                self.save_levels_now();
                window::close(id)
            }
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let ctx = self.acquire_ctx();
        let song_rows = |page: &Page| SongRows {
            page: page.id,
            images: &self.images,
            playing: self.snapshot.current_song().map(|song| &song.id),
            selection: &self.selection,
            held: &self.held,
        };
        let content: Element<'_, Message> = match self.router.current() {
            None if self.form.status == Status::Connecting => {
                widgets::empty("Connecting to your library…")
            }
            None => widgets::empty(""),
            Some(page) => match &page.screen {
                Screen::Home(state) => home::view(page, state, &self.images),
                Screen::Albums(state) => albums::view(page, state, &self.images),
                Screen::Album(state) => {
                    let starred = state.detail.as_ref().is_some_and(|detail| {
                        self.is_starred(
                            &LibraryItemId::Album(detail.album.id.clone()),
                            detail.album.starred,
                        )
                    });
                    album::view(page, state, song_rows(page), starred)
                }
                Screen::Artists(state) => artists::view(page, state, &self.images),
                Screen::Artist(state) => {
                    let tracked = state
                        .remote
                        .data()
                        .and_then(|data| data.artist.as_ref())
                        .filter(|artist| artist.tracked.is_some());
                    let web_url = tracked.and_then(|artist| self.web_url(&artist.mbid));
                    let starred = state.artist.as_ref().is_some_and(|artist| {
                        self.is_starred(&LibraryItemId::Artist(artist.id.clone()), artist.starred)
                    });
                    artist::view(page, state, &ctx, song_rows(page), web_url, starred)
                }
                Screen::Songs(state) => songs::view(page, state, song_rows(page)),
                Screen::Favorites(state) => favorites::view(page, state, song_rows(page)),
                Screen::Genres(state) => genres::view(page, state),
                Screen::Playlists => playlists::view(
                    page,
                    self.playlists.as_deref(),
                    self.playlists_error.as_deref(),
                    &self.images,
                ),
                Screen::Playlist(state) => {
                    let reorder = self.playlist_reorder(page.id, state);
                    playlist::view(page, state, song_rows(page), reorder)
                }
                Screen::Search(state) => search::view(page, state, &ctx, song_rows(page)),
                Screen::Settings => settings_screen::view(
                    page.id,
                    &self.form,
                    &self.settings,
                    self.player.is_some().then_some(&self.levels),
                    self.lidarr.as_ref().map(|lidarr| &lidarr.options),
                    self.presence.status(),
                ),
                Screen::RemoteArtist(state) => remote_artist::view(
                    page,
                    state,
                    &ctx,
                    self.web_url(&state.mbid),
                    self.profiles.is_some(),
                ),
                Screen::RemoteAlbum(state) => {
                    let album = &state.album;
                    let lidarr = self.lidarr.as_ref().map(|lidarr| &lidarr.provider);
                    let web_url = lidarr
                        .filter(|_| album.state != AlbumAcquisitionState::NotTracked)
                        .and_then(|provider| provider.web_url_for_album(&album.mbid));
                    remote_album::view(page, state, &ctx, web_url, self.profiles.is_some())
                }
                Screen::Activity(state) => {
                    let provider = self.lidarr.as_ref().map(|lidarr| activity::Provider {
                        manage: lidarr.provider.capabilities().manage_downloads,
                        web_url: lidarr.provider.web_url_for_downloads(),
                    });
                    activity::view(
                        page,
                        state,
                        &self.downloads,
                        provider,
                        &self.library_artists,
                    )
                }
                Screen::Wanted(state) => {
                    let lidarr = self.lidarr.as_ref();
                    let web_url = lidarr.and_then(|lidarr| lidarr.provider.web_url_for_wanted());
                    wanted::view(page, state, ctx, web_url)
                }
            },
        };

        let mut main = row![
            ui::sidebar(self),
            container(content).width(Fill).height(Fill)
        ];
        if self.side_open {
            main = main.push(ui::side_panel(self));
        }
        // Over the page rather than in its place, so the page is as it was afterwards.
        let mut main = stack![main.height(Fill)];
        if self.now_playing.open {
            main = main.push(now_playing::view(self));
        }
        let layout = column![main.height(Fill), ui::player_bar(self)];
        let mut layers: Vec<Element<'_, Message>> = vec![layout.into()];
        if let Some(open) = &self.dialog {
            layers.push(dialog::view(
                open,
                self.playlists.as_deref().unwrap_or_default(),
                &self.working,
            ));
        }
        if let Some(open) = &self.menu {
            layers.push(menu::view(open));
        }
        if let Some(open) = &self.viewer {
            layers.push(viewer::view(open, &self.images));
        }
        if let Some(drag) = &self.drag {
            layers.push(drag::label(drag));
        }
        layers.push(ui::toasts(self));
        pointer::track(
            Stack::with_children(layers),
            self.held.clone(),
            Message::PointerAt,
            self.drag.is_some().then_some(Message::DragMoved),
            Message::DragReleased,
        )
    }

    // --- Navigation ---

    fn navigate(&mut self, route: Route) -> Task<Message> {
        self.close_viewer();
        // An artist the library has opens on their library page.
        let route = match route {
            Route::RemoteArtist(mbid) => match self.library_artists.id_of(&mbid) {
                Some(id) => Route::Artist(id.clone()),
                None => Route::RemoteArtist(mbid),
            },
            other => other,
        };
        if self.router.current_route() == Some(&route) {
            return Task::none();
        }
        let screen = match &route {
            Route::Home => Screen::Home(home::State::new()),
            Route::Albums => Screen::Albums(albums::State::new(AlbumSort::RecentlyAdded)),
            Route::Album(id) => Screen::Album(album::State::new(id.clone())),
            Route::Artists => Screen::Artists(artists::State::default()),
            Route::Artist(id) => Screen::Artist(Box::new(artist::State::new(id.clone()))),
            Route::Songs => Screen::Songs(songs::State::new(SongSort::RecentlyAdded)),
            Route::Genres => Screen::Genres(genres::State::default()),
            Route::Genre(genre) => Screen::Albums(albums::State::of_genre(genre.clone())),
            Route::Favorites => Screen::Favorites(favorites::State::default()),
            Route::Playlists => Screen::Playlists,
            Route::Playlist(id) => Screen::Playlist(playlist::State::new(id.clone())),
            Route::Search(term) => Screen::Search(search::State::new(term.clone())),
            Route::Settings => Screen::Settings,
            Route::RemoteArtist(mbid) => {
                Screen::RemoteArtist(remote_artist::State::new(mbid.clone()))
            }
            Route::RemoteAlbum(album) => {
                Screen::RemoteAlbum(remote_album::State::new(album.clone()))
            }
            Route::Activity => Screen::Activity(activity::State::default()),
            Route::Wanted => Screen::Wanted(wanted::State::default()),
        };
        // Refining a search replaces the results page instead of piling up history.
        let page = if matches!(route, Route::Search(_))
            && matches!(self.router.current_route(), Some(Route::Search(_)))
        {
            self.router.replace(route, screen)
        } else {
            self.router.push(route, screen)
        };
        Task::batch([self.load_page(page), scroll_to_top()])
    }

    fn restore_scroll(&self) -> Task<Message> {
        let y = self.router.current().map_or(0.0, |page| page.scroll);
        scroll_to(MAIN_SCROLL, AbsoluteOffset { x: 0.0, y })
    }

    /// Start whatever loading the page needs next (first load, next page, retry).
    fn load_page(&mut self, id: PageId) -> Task<Message> {
        if let Some(page) = self.router.page_mut(id)
            && matches!(page.screen, Screen::Settings)
        {
            return self.find_devices();
        }
        let library = self.load_library_page(id, false);
        Task::batch([library, self.load_remote(id, false)])
    }

    /// `reload` also loads again what an album that was just added may change: search results
    /// and an artist's albums.
    fn load_library_page(&mut self, id: PageId, reload: bool) -> Task<Message> {
        let Some(library) = self.library.clone() else {
            return Task::none();
        };
        let Some(page) = self.router.page_mut(id) else {
            return Task::none();
        };
        let to_page = move |message: PageMessage| Message::Page(id, message);
        match &mut page.screen {
            Screen::Home(state) => Task::batch(
                state
                    .sections
                    .iter()
                    .filter(|section| section.albums.is_none())
                    .map(|section| {
                        let library = library.clone();
                        let sort = section.sort;
                        let mut query = music_core::AlbumQuery::new(sort, 0, home::SECTION_SIZE);
                        query.descending = false;
                        Task::perform(
                            async move {
                                library
                                    .albums(&query)
                                    .await
                                    .map(|page| page.items)
                                    .map_err(|e| describe(&e))
                            },
                            move |result| to_page(PageMessage::HomeLoaded(sort, result)),
                        )
                    }),
            ),
            Screen::Albums(state) => {
                if !state.wants_more(page.scroll) {
                    return Task::none();
                }
                state.loading = true;
                let query = state.next_query();
                let generation = state.generation;
                Task::perform(
                    async move { library.albums(&query).await.map_err(|e| describe(&e)) },
                    move |result| to_page(PageMessage::AlbumsLoaded { generation, result }),
                )
            }
            Screen::Album(state) => {
                if state.detail.is_some() {
                    return Task::none();
                }
                state.error = None;
                let album = state.id.clone();
                Task::perform(
                    async move { library.album(&album).await.map_err(|e| describe(&e)) },
                    move |result| to_page(PageMessage::AlbumLoaded(result)),
                )
            }
            Screen::Artists(state) => {
                if state.artists.is_some() {
                    return Task::none();
                }
                state.error = None;
                Task::perform(
                    async move { library.artists().await.map_err(|e| describe(&e)) },
                    move |result| to_page(PageMessage::ArtistsLoaded(result)),
                )
            }
            Screen::Genres(state) => {
                if state.genres.is_some() {
                    return Task::none();
                }
                state.error = None;
                Task::perform(
                    async move { library.genres().await.map_err(|e| describe(&e)) },
                    move |result| to_page(PageMessage::GenresLoaded(result)),
                )
            }
            Screen::Artist(state) => {
                state.error = None;
                let mut tasks = Vec::new();
                if state.artist.is_none() {
                    let (library, artist) = (library.clone(), state.id.clone());
                    tasks.push(Task::perform(
                        async move { library.artist(&artist).await.map_err(|e| describe(&e)) },
                        move |result| to_page(PageMessage::ArtistLoaded(result)),
                    ));
                }
                if state.albums.is_none() || reload {
                    let (library, artist) = (library.clone(), state.id.clone());
                    tasks.push(Task::perform(
                        async move {
                            library
                                .artist_albums(&artist)
                                .await
                                .map_err(|e| describe(&e))
                        },
                        move |result| to_page(PageMessage::ArtistAlbumsLoaded(result)),
                    ));
                }
                if state.info.is_none() {
                    let artist = state.id.clone();
                    tasks.push(Task::perform(
                        async move { library.artist_info(&artist).await.map_err(|e| describe(&e)) },
                        move |result| to_page(PageMessage::ArtistInfoLoaded(result)),
                    ));
                }
                Task::batch(tasks)
            }
            Screen::Songs(state) => {
                if !state.wants_more(page.scroll) {
                    return Task::none();
                }
                state.loading = true;
                let query = state.next_query();
                let generation = state.generation;
                Task::perform(
                    async move { library.songs(&query).await.map_err(|e| describe(&e)) },
                    move |result| to_page(PageMessage::SongsLoaded { generation, result }),
                )
            }
            Screen::Favorites(state) => {
                if state.found.is_some() && !state.stale && !reload {
                    return Task::none();
                }
                state.error = None;
                state.stale = false;
                Task::perform(
                    async move { library.starred().await.map_err(|e| describe(&e)) },
                    move |result| to_page(PageMessage::FavoritesLoaded(result)),
                )
            }
            Screen::Search(state) => {
                if state.results.is_some() && !reload {
                    return Task::none();
                }
                state.error = None;
                let term = state.term.clone();
                let limits = SearchLimits {
                    artists: 12,
                    albums: 24,
                    songs: 30,
                };
                Task::perform(
                    async move {
                        library
                            .search(&term, limits)
                            .await
                            .map_err(|e| describe(&e))
                    },
                    move |result| to_page(PageMessage::SearchLoaded(result)),
                )
            }
            Screen::Playlists => Task::perform(
                async move { library.playlists().await.map_err(|e| describe(&e)) },
                |result| Message::Playlist(PlaylistMessage::Loaded(result)),
            ),
            Screen::Playlist(state) => {
                if state.detail.is_some() {
                    return Task::none();
                }
                state.error = None;
                let playlist = state.id.clone();
                Task::perform(
                    async move { library.playlist(&playlist).await.map_err(|e| describe(&e)) },
                    move |result| to_page(PageMessage::PlaylistLoaded(result)),
                )
            }
            Screen::Settings
            | Screen::RemoteArtist(_)
            | Screen::RemoteAlbum(_)
            | Screen::Activity(_)
            | Screen::Wanted(_) => Task::none(),
        }
    }

    fn update_page(&mut self, id: PageId, message: PageMessage) -> Task<Message> {
        let Some(page) = self.router.page_mut(id) else {
            return Task::none();
        };
        match (message, &mut page.screen) {
            (PageMessage::Scrolled(viewport), screen) => {
                page.scroll = viewport.absolute_offset().y;
                let bounds = viewport.bounds();
                let size = Some(Size::new(bounds.width, bounds.height));
                match screen {
                    Screen::Albums(state) => state.viewport = size,
                    Screen::Songs(state) => state.viewport = size,
                    Screen::Wanted(state) => state.viewport_height = Some(bounds.height),
                    _ => return Task::none(),
                }
                self.load_page(id)
            }
            (PageMessage::Retry, screen) => {
                match screen {
                    Screen::Home(state) => {
                        for section in &mut state.sections {
                            if matches!(section.albums, Some(Err(_))) {
                                section.albums = None;
                            }
                        }
                    }
                    Screen::Albums(state) => state.error = None,
                    Screen::Album(state) => state.error = None,
                    Screen::Artists(state) => state.error = None,
                    Screen::Artist(state) => state.error = None,
                    Screen::Songs(state) => state.error = None,
                    Screen::Genres(state) => state.error = None,
                    Screen::Favorites(state) => state.error = None,
                    Screen::Playlists => {}
                    Screen::Playlist(state) => state.error = None,
                    Screen::Search(state) => {
                        state.error = None;
                        if matches!(state.remote, Some(Err(_))) {
                            state.remote = None;
                            state.remote_started = false;
                        }
                    }
                    Screen::Settings => {}
                    Screen::RemoteArtist(_) | Screen::RemoteAlbum(_) => {
                        return self.load_remote(id, true);
                    }
                    Screen::Activity(state) => state.error = None,
                    Screen::Wanted(state) => state.outdated(),
                }
                if let Screen::Artist(state) = screen {
                    if matches!(state.remote, Section::Failed(_)) {
                        state.remote = Section::Idle;
                    }
                    if matches!(state.profile, Profile::Failed(_)) {
                        state.profile = Profile::Idle;
                    }
                }
                self.load_page(id)
            }
            (PageMessage::Filter(filter), Screen::Artists(state)) => {
                state.set_filter(filter);
                page.scroll = 0.0;
                scroll_to_top()
            }
            (PageMessage::Filter(filter), Screen::Genres(state)) => {
                state.set_filter(filter);
                page.scroll = 0.0;
                scroll_to_top()
            }
            (PageMessage::GenresLoaded(result), Screen::Genres(state)) => {
                state.loaded(result);
                Task::none()
            }
            (PageMessage::HomeLoaded(sort, result), Screen::Home(state)) => {
                state.loaded(sort, result);
                Task::none()
            }
            (PageMessage::AlbumsLoaded { generation, result }, Screen::Albums(state)) => {
                state.loaded(generation, result);
                self.load_page(id)
            }
            (PageMessage::AlbumsSort(sort), Screen::Albums(state)) => {
                state.set_sort(sort);
                page.scroll = 0.0;
                Task::batch([self.load_page(id), scroll_to_top()])
            }
            (PageMessage::AlbumLoaded(result), Screen::Album(state)) => {
                match result {
                    Ok(detail) => state.detail = Some(detail),
                    Err(error) => state.error = Some(error),
                }
                Task::none()
            }
            (PageMessage::ArtistsLoaded(result), Screen::Artists(state)) => {
                state.loaded(result);
                Task::none()
            }
            (PageMessage::ArtistLoaded(result), Screen::Artist(state)) => match result {
                Ok(artist) => {
                    state.artist = Some(artist.clone());
                    let top_songs = match self.library.clone() {
                        Some(library) if library.capabilities().top_songs => Task::perform(
                            async move {
                                library
                                    .top_songs(&artist, artist::TOP_SONGS)
                                    .await
                                    .map_err(|e| describe(&e))
                            },
                            move |result| Message::Page(id, PageMessage::TopSongsLoaded(result)),
                        ),
                        _ => Task::none(),
                    };
                    Task::batch([top_songs, self.load_remote(id, false)])
                }
                Err(error) => {
                    state.error = Some(error);
                    Task::none()
                }
            },
            (PageMessage::ArtistAlbumsLoaded(result), Screen::Artist(state)) => {
                // A failed discography still leaves the rest of the page useful.
                state.albums = Some(result.unwrap_or_default());
                state.refresh_missing();
                Task::none()
            }
            (PageMessage::RemoteLoaded(result), Screen::Artist(state)) => {
                // With no MusicBrainz ID from the library, Lidarr's match (found by name) is the
                // artist to show similar artists and the profile for.
                let library_name = state
                    .artist
                    .as_ref()
                    .filter(|artist| artist.mbid.is_none())
                    .map(|artist| normalize_name(&artist.name));
                let found = match (&result, library_name) {
                    (Ok(data), Some(name)) => {
                        let mbid = data.artist.as_ref().map(|artist| artist.mbid.clone());
                        self.artist_mbids.insert(name, mbid.clone());
                        mbid.and_then(suggestions::usable)
                    }
                    _ => None,
                };
                state.remote = match result {
                    Ok(data) => Section::Loaded(data),
                    Err(error) => Section::Failed(error),
                };
                state.refresh_missing();
                if found.is_some() {
                    state.found_mbid = found;
                }
                self.load_remote(id, false)
            }
            (PageMessage::RemoteLoaded(result), Screen::RemoteArtist(state)) => {
                // A failed refresh keeps what was already shown.
                match result {
                    Ok(data) => state.remote = Section::Loaded(data),
                    Err(error) if state.remote.data().is_none() => {
                        state.remote = Section::Failed(error)
                    }
                    Err(error) => tracing::warn!(%error, "couldn't refresh the Lidarr artist"),
                }
                Task::none()
            }
            (PageMessage::SimilarLoaded(result), Screen::Artist(state)) => {
                state.similar = Some(result.unwrap_or_default());
                Task::none()
            }
            (PageMessage::SimilarLoaded(result), Screen::RemoteArtist(state)) => {
                state.similar = Some(result.unwrap_or_default());
                Task::none()
            }
            (PageMessage::ProfileLoaded(result), Screen::RemoteArtist(state)) => {
                state.profile = match result {
                    Ok(profile) => Profile::Loaded(profile.map(Box::new)),
                    Err(error) => Profile::Failed(error),
                };
                Task::none()
            }
            (PageMessage::RemoteAlbumLoaded(result), Screen::RemoteAlbum(state)) => {
                match result {
                    Ok(found) => state.found(found),
                    Err(error) => tracing::warn!(%error, "couldn't ask Lidarr about an album"),
                }
                Task::none()
            }
            (PageMessage::RemoteSongsLoaded(result), Screen::RemoteAlbum(state)) => {
                state.songs_found(result);
                Task::none()
            }
            (PageMessage::ToggleReleases, Screen::RemoteArtist(state)) => {
                state.all_releases = !state.all_releases;
                Task::none()
            }
            (PageMessage::RemoteSearchLoaded(result), Screen::Search(state)) => {
                state.remote = Some(result);
                Task::none()
            }
            (PageMessage::ActivityLoaded(result), Screen::Activity(state)) => {
                state.loaded(result);
                Task::none()
            }
            (PageMessage::WantedListed(range, result), Screen::Wanted(state)) => {
                state.listed(range, result);
                self.load_remote(id, false)
            }
            (PageMessage::ToggleBio, Screen::RemoteArtist(state)) => {
                state.overview_expanded = !state.overview_expanded;
                Task::none()
            }
            (PageMessage::ArtistInfoLoaded(result), Screen::Artist(state)) => {
                state.info = Some(result.unwrap_or_default());
                // It may name the MusicBrainz ID the library lacks.
                self.load_remote(id, false)
            }
            (PageMessage::ProfileLoaded(result), Screen::Artist(state)) => {
                state.profile = match result {
                    Ok(profile) => Profile::Loaded(profile.map(Box::new)),
                    Err(error) => {
                        tracing::warn!(%error, "couldn't load the artist's profile");
                        Profile::Failed(error)
                    }
                };
                Task::none()
            }
            (PageMessage::TopSongsLoaded(result), Screen::Artist(state)) => {
                state.top_songs = result.unwrap_or_default();
                Task::none()
            }
            (PageMessage::ToggleBio, Screen::Artist(state)) => {
                state.bio_expanded = !state.bio_expanded;
                Task::none()
            }
            // The whole discography, like an artist card's play button; a top song plays the top
            // songs from there.
            (PageMessage::PlayArtist { shuffle }, Screen::Artist(state)) => {
                let artist = state.id.clone();
                self.play_source(SongSource::Artist(artist), shuffle, Placement::Now)
            }
            (PageMessage::SongsLoaded { generation, result }, Screen::Songs(state)) => {
                state.loaded(generation, result);
                self.load_page(id)
            }
            (PageMessage::SongsSort(sort), Screen::Songs(state)) => {
                state.set_sort(sort);
                page.scroll = 0.0;
                Task::batch([self.load_page(id), scroll_to_top()])
            }
            (PageMessage::FavoritesLoaded(result), Screen::Favorites(state)) => {
                state.loaded(result);
                // The server may have answered before the latest click got there.
                state.retain(|item| self.starred.get(item).copied().unwrap_or(true));
                Task::none()
            }
            (PageMessage::PlaylistLoaded(result), Screen::Playlist(state)) => {
                match result {
                    Ok(detail) => {
                        state.detail = Some(detail);
                        state.error = None;
                    }
                    // A refresh that failed keeps showing what was there.
                    Err(error) if state.detail.is_none() => state.error = Some(error),
                    Err(error) => tracing::warn!(%error, "couldn't refresh a playlist"),
                }
                Task::none()
            }
            (PageMessage::SearchLoaded(result), Screen::Search(state)) => {
                match result {
                    Ok(results) => state.results = Some(results),
                    Err(error) => state.error = Some(error),
                }
                Task::none()
            }
            (PageMessage::PlayFrom(index), screen) => {
                let songs = page_songs(screen);
                self.enqueue(songs, Placement::Now, index)
            }
            (PageMessage::PlayAll { shuffle }, screen) => {
                let mut songs = page_songs(screen);
                if shuffle {
                    songs.shuffle(&mut rand::rng());
                }
                self.enqueue(songs, Placement::Now, 0)
            }
            (PageMessage::QueueAll(placement), screen) => {
                let songs = page_songs(screen);
                self.enqueue(songs, placement, 0)
            }
            (PageMessage::QueueOne(index, placement), screen) => {
                let songs = page_songs(screen).into_iter().skip(index).take(1).collect();
                self.enqueue(songs, placement, 0)
            }
            // A response for a page whose screen changed type: ignore.
            _ => Task::none(),
        }
    }

    // --- Connection and settings ---

    fn connected(&mut self, result: Result<Connection, String>) -> Task<Message> {
        let connection = match result {
            Ok(connection) => connection,
            Err(error) => {
                self.form.status = Status::Failed(error);
                return if self.router.current().is_none() {
                    self.navigate(Route::Settings)
                } else {
                    Task::none()
                };
            }
        };

        let previous = self.settings.navidrome.clone();
        self.settings.navidrome = NavidromeSettings {
            url: self.form.url.trim().to_owned(),
            username: self.form.username.trim().to_owned(),
            password: self.form.password.clone(),
        };
        let same_server = self.library.is_some()
            && previous.url == self.settings.navidrome.url
            && previous.username == self.settings.navidrome.username;
        self.form.status = Status::Connected(connection.server.clone());
        let save = self.save_settings();

        let library = connection.library;
        self.library = Some(library.clone());
        if !same_server {
            // Song IDs belong to the server.
            self.lyrics.clear();
            self.save_levels_now();
            self.levels_server = self.server_key();
            let levels = self.paths.as_ref().map_or_else(Levels::default, |paths| {
                persist::load_levels(&paths.loudness, &self.levels_server)
            });
            self.levels = LevelStore::new(levels);
        }
        match &self.player {
            Some(player) => {
                if !same_server {
                    player.send(PlayerCommand::Clear);
                }
                player.send(PlayerCommand::SetLibrary {
                    library,
                    levels: self.levels.clone(),
                });
            }
            None => {
                if let Some(engine) = &self.engine {
                    let player = player::spawn(
                        engine.clone(),
                        Arc::new(MpvMeter),
                        library,
                        self.similarity.clone(),
                        self.player_config(),
                    );
                    // Pick up where the last session left off (paused).
                    if let Some(session) = self.paths.as_ref().and_then(|p| persist::load(&p.queue))
                        && session.server == self.server_key()
                    {
                        self.saved_position = session.position();
                        player.send(PlayerCommand::Restore {
                            position: session.position(),
                            queue: session.queue,
                        });
                    }
                    self.player = Some(player);
                }
            }
        }

        let artists = self.load_library_artists();
        if same_server {
            let playlists = self.load_playlists();
            return Task::batch([save, artists, playlists]);
        }
        // Every ID from the old server is meaningless now.
        self.images.clear();
        self.presence.albums.clear();
        self.suggestions = None;
        self.library_artists = LibraryArtists::default();
        self.playlists = None;
        self.playlists_error = None;
        self.dialog = None;
        self.viewer = None;
        let was_on_settings = matches!(self.router.current_route(), Some(Route::Settings));
        self.router.clear();
        let open = if was_on_settings && previous.is_configured() {
            self.navigate(Route::Settings)
        } else {
            self.navigate(Route::Home)
        };
        let playlists = self.load_playlists();
        Task::batch([save, open, artists, playlists])
    }

    fn update_settings(&mut self, message: FormMessage) -> Task<Message> {
        let form = &mut self.form;
        let edited = |status: &mut Status| {
            if *status != Status::Connecting {
                *status = Status::Idle;
            }
        };
        match message {
            FormMessage::Url(url) => {
                form.url = url;
                edited(&mut form.status);
                Task::none()
            }
            FormMessage::Username(username) => {
                form.username = username;
                edited(&mut form.status);
                Task::none()
            }
            FormMessage::Password(password) => {
                form.password = password;
                edited(&mut form.status);
                Task::none()
            }
            FormMessage::Connect => {
                if form.status == Status::Connecting {
                    return Task::none();
                }
                if let Err(error) = services::parse_server_url(&form.url) {
                    form.status = Status::Failed(error);
                    return Task::none();
                }
                form.status = Status::Connecting;
                let navidrome = NavidromeSettings {
                    url: form.url.clone(),
                    username: form.username.clone(),
                    password: form.password.clone(),
                };
                Task::perform(services::connect(navidrome), Message::Connected)
            }
            FormMessage::EvenVolume(on) => {
                self.settings.playback.even_volume = on;
                self.send(PlayerCommand::SetEvenVolume(on));
                self.save_settings()
            }
            FormMessage::MeasureLibrary(on) => {
                self.send(PlayerCommand::MeasureLibrary(on));
                Task::none()
            }
            FormMessage::Crossfade(on) => {
                self.settings.playback.crossfade = on;
                self.apply_crossfade()
            }
            FormMessage::CrossfadeSeconds(seconds) => {
                // Applied once the slider is let go.
                self.settings.playback.crossfade_seconds = seconds;
                Task::none()
            }
            FormMessage::CrossfadeCommit => self.apply_crossfade(),
            FormMessage::CrossfadeAlbums(on) => {
                self.settings.playback.crossfade_albums = on;
                self.apply_crossfade()
            }
            FormMessage::Output(output) => {
                self.settings.playback.audio_device = output.name;
                self.settings.playback.audio_device_label = output.label;
                Task::batch([self.save_settings(), self.use_output()])
            }
            FormMessage::OutputChanged(Ok(())) => Task::none(),
            FormMessage::OutputChanged(Err(error)) => {
                self.toast(format!("Couldn't change the sound device: {error}"), true)
            }
            FormMessage::FindDevices => self.find_devices(),
            FormMessage::DevicesFound(Ok(devices)) => {
                form.devices = Some(devices);
                Task::none()
            }
            FormMessage::DevicesFound(Err(error)) => {
                self.toast(format!("Couldn't look up the sound devices: {error}"), true)
            }
            FormMessage::Bitrate(bitrate) => {
                self.settings.playback.max_bitrate_kbps = bitrate.0;
                self.send(PlayerCommand::SetStreamOptions(self.stream_options()));
                self.save_settings()
            }
            FormMessage::Scrobble(on) => {
                self.settings.playback.scrobble = on;
                self.send(PlayerCommand::SetScrobbling(on));
                self.save_settings()
            }
            FormMessage::AutoDj(on) => self.update_auto_dj(|dj| dj.enabled = on),
            FormMessage::AutoDjStrategy(strategy) => {
                self.update_auto_dj(|dj| dj.strategy = strategy)
            }
            FormMessage::AutoDjMode(mode) => self.update_auto_dj(|dj| dj.mode = mode),
            FormMessage::AutoDjCount(count) => self.update_auto_dj(|dj| dj.item_count = count),
            FormMessage::AutoDjOnlySimilar(on) => self.update_auto_dj(|dj| dj.only_similar = on),
            FormMessage::LidarrUrl(url) => {
                form.lidarr_url = url;
                edited(&mut form.lidarr_status);
                Task::none()
            }
            FormMessage::LidarrKey(key) => {
                form.lidarr_key = key;
                edited(&mut form.lidarr_status);
                Task::none()
            }
            FormMessage::LidarrConnect => {
                if form.lidarr_status == Status::Connecting {
                    return Task::none();
                }
                if form.lidarr_url.trim().is_empty() {
                    // Clearing the address disconnects Lidarr.
                    form.lidarr_key.clear();
                    form.lidarr_status = Status::Idle;
                    self.lidarr = None;
                    self.reset_acquisition();
                    self.settings.lidarr.url.clear();
                    self.settings.lidarr.api_key.clear();
                    return self.save_settings();
                }
                if let Err(error) = services::parse_server_url(&form.lidarr_url) {
                    form.lidarr_status = Status::Failed(error);
                    return Task::none();
                }
                form.lidarr_status = Status::Connecting;
                Task::perform(
                    services::connect_lidarr(form.lidarr_url.clone(), form.lidarr_key.clone()),
                    Message::LidarrConnected,
                )
            }
            FormMessage::LidarrRootFolder(path) => {
                self.settings.lidarr.root_folder = Some(path);
                self.save_settings()
            }
            FormMessage::LidarrQuality(choice) => {
                self.settings.lidarr.quality_profile_id = Some(choice.0.id);
                self.save_settings()
            }
            FormMessage::LidarrMetadata(choice) => {
                self.settings.lidarr.metadata_profile_id = Some(choice.0.id);
                self.save_settings()
            }
            FormMessage::LidarrSearchNow(on) => {
                self.settings.lidarr.search_on_request = on;
                self.save_settings()
            }
            FormMessage::ListenBrainz(on) => {
                self.settings.discovery.listenbrainz = on;
                self.similarity = services::similarity(on);
                self.profiles = services::artist_profiles(on);
                self.send(PlayerCommand::SetSimilarity(self.similarity.clone()));
                Task::batch([self.save_settings(), self.refresh_suggestions(true)])
            }
            FormMessage::LrcLib(on) => {
                self.settings.lyrics.lrclib = on;
                self.online_lyrics = services::online_lyrics(on);
                self.lyrics.clear();
                Task::batch([self.save_settings(), self.refresh_lyrics()])
            }
            FormMessage::Discord(on) => {
                self.settings.discord.show_playing = on;
                self.presence.service = services::presence(on);
                Task::batch([self.save_settings(), self.update_presence()])
            }
        }
    }

    fn update_auto_dj(
        &mut self,
        change: impl FnOnce(&mut player::AutoDjSettings),
    ) -> Task<Message> {
        change(&mut self.settings.auto_dj);
        self.send(PlayerCommand::SetAutoDj(self.settings.auto_dj.clone()));
        self.save_settings()
    }

    fn save_settings(&mut self) -> Task<Message> {
        self.volume_dirty = false;
        let Some(paths) = &self.paths else {
            return Task::none();
        };
        match self.settings.save(paths) {
            Ok(()) => Task::none(),
            Err(error) => self.toast(format!("Couldn't save settings: {error:#}"), true),
        }
    }

    fn server_key(&self) -> String {
        persist::server_key(
            &self.settings.navidrome.url,
            &self.settings.navidrome.username,
        )
    }

    fn stream_options(&self) -> StreamOptions {
        StreamOptions {
            max_bitrate_kbps: self.settings.playback.max_bitrate_kbps,
            ..StreamOptions::default()
        }
    }

    fn apply_crossfade(&mut self) -> Task<Message> {
        self.send(PlayerCommand::SetCrossfade(
            self.settings.playback.crossfade(),
        ));
        self.save_settings()
    }

    /// Play through the chosen sound device.
    fn use_output(&mut self) -> Task<Message> {
        let Some(engine) = self.engine.clone() else {
            return Task::none();
        };
        let name = self.settings.playback.audio_device.clone();
        // Off the UI thread, as opening a device can take a moment.
        Task::perform(
            tokio::task::spawn_blocking(move || engine.set_device(name.as_deref())),
            |done| {
                let done = done.map_err(|error| error.to_string());
                let done = done.and_then(|done| done.map_err(|error| error.to_string()));
                Message::Settings(FormMessage::OutputChanged(done))
            },
        )
    }

    fn find_devices(&self) -> Task<Message> {
        let Some(engine) = self.engine.clone() else {
            return Task::none();
        };
        Task::perform(
            tokio::task::spawn_blocking(move || engine.devices()),
            |found| {
                let found = found.map_err(|error| error.to_string());
                let found = found.and_then(|found| found.map_err(|error| error.to_string()));
                Message::Settings(FormMessage::DevicesFound(found))
            },
        )
    }

    fn player_config(&self) -> PlayerConfig {
        PlayerConfig {
            stream: self.stream_options(),
            volume: self.settings.playback.volume,
            even_volume: self.settings.playback.even_volume,
            levels: self.levels.clone(),
            crossfade: self.settings.playback.crossfade(),
            scrobble: self.settings.playback.scrobble,
            auto_dj: self.settings.auto_dj.clone(),
        }
    }

    // --- Acquisition (Lidarr) and similarity ---

    /// Whether an item is a favorite, counting changes made this session.
    pub fn is_starred(&self, item: &LibraryItemId, loaded: bool) -> bool {
        self.starred.get(item).copied().unwrap_or(loaded)
    }

    pub fn acquire_ctx(&self) -> Ctx<'_> {
        Ctx {
            images: &self.images,
            connected: self.lidarr.is_some(),
            pending: &self.pending,
            requested: &self.requested,
            library: &self.library_artists,
            queue: &self.snapshot.queue,
            waiting: &self.waiting,
            downloads: &self.downloads,
            working: &self.working,
        }
    }

    fn web_url(&self, artist: &Mbid) -> Option<String> {
        self.lidarr.as_ref()?.provider.web_url_for_artist(artist)
    }

    fn acquisition(&self) -> Option<Arc<dyn AcquisitionProvider>> {
        self.lidarr.as_ref().map(|lidarr| lidarr.provider.clone())
    }

    /// Start the acquisition and similarity loads a page needs. `force` re-fetches loaded data
    /// (after a request, or on a timer) without blanking what's shown.
    fn load_remote(&mut self, id: PageId, force: bool) -> Task<Message> {
        let acquisition = self.acquisition();
        let similarity = self.similarity.clone();
        let profiles = self.profiles.clone();
        let Some(page) = self.router.page_mut(id) else {
            return Task::none();
        };
        let to_page = move |message: PageMessage| Message::Page(id, message);
        let mut tasks = Vec::new();
        let similar_task = |similarity, mbid| similar_for_page(similarity, mbid, id);
        let wants = |section: &Section| force || matches!(section, Section::Idle);
        match &mut page.screen {
            Screen::Artist(state) => {
                let Some(artist) = state.artist.clone() else {
                    return Task::none();
                };
                if let Some(acquisition) = acquisition
                    && wants(&state.remote)
                {
                    if state.remote.data().is_none() {
                        state.remote = Section::Loading;
                    }
                    let artist = artist.clone();
                    tasks.push(Task::perform(
                        async move {
                            let remote = discovery::resolve_artist(&artist, acquisition.as_ref())
                                .await
                                .map_err(|e| describe(&e))?;
                            with_discography(acquisition, remote).await
                        },
                        move |result| to_page(PageMessage::RemoteLoaded(result)),
                    ));
                }
                let mbid = state.known_mbid();
                if let Some(similarity) = similarity
                    && state.similar.is_none()
                    && let Some(mbid) = mbid.clone()
                {
                    state.similar = Some(Vec::new());
                    tasks.push(similar_task(similarity, mbid));
                }
                if let Some(profiles) = profiles
                    && let Some(mbid) = mbid
                    && state.profile.wanted(force)
                {
                    state.profile = Profile::Loading;
                    tasks.push(Task::perform(
                        async move {
                            profiles
                                .artist_profile(&mbid)
                                .await
                                .map_err(|e| describe(&e))
                        },
                        move |result| to_page(PageMessage::ProfileLoaded(result)),
                    ));
                }
            }
            Screen::RemoteArtist(state) => {
                if let Some(acquisition) = acquisition
                    && wants(&state.remote)
                {
                    if state.remote.data().is_none() {
                        state.remote = Section::Loading;
                    }
                    let mbid = state.mbid.clone();
                    tasks.push(Task::perform(
                        async move {
                            let remote =
                                acquisition.artist(&mbid).await.map_err(|e| describe(&e))?;
                            with_discography(acquisition, remote).await
                        },
                        move |result| to_page(PageMessage::RemoteLoaded(result)),
                    ));
                }
                if let Some(similarity) = similarity
                    && state.similar.is_none()
                {
                    state.similar = Some(Vec::new());
                    tasks.push(similar_task(similarity, state.mbid.clone()));
                }
                if let Some(profiles) = profiles
                    && state.profile.wanted(force)
                {
                    state.profile = Profile::Loading;
                    let mbid = state.mbid.clone();
                    tasks.push(Task::perform(
                        async move {
                            profiles
                                .artist_profile(&mbid)
                                .await
                                .map_err(|e| describe(&e))
                        },
                        move |result| to_page(PageMessage::ProfileLoaded(result)),
                    ));
                }
            }
            Screen::RemoteAlbum(state) => {
                if (acquisition.is_some() || profiles.is_some()) && (force || state.wants_songs()) {
                    if state.songs().is_empty() {
                        state.songs = remote_album::Songs::Loading;
                    }
                    let mbid = state.album.mbid.clone();
                    let acquisition = acquisition.clone();
                    tasks.push(Task::perform(
                        async move { remote_album::find_songs(&mbid, acquisition, profiles).await },
                        move |result| to_page(PageMessage::RemoteSongsLoaded(result)),
                    ));
                }
                if let Some(acquisition) = acquisition
                    && (force || !state.looked_up)
                {
                    state.looked_up = true;
                    let mbid = state.album.mbid.clone();
                    tasks.push(Task::perform(
                        async move { acquisition.album(&mbid).await.map_err(|e| describe(&e)) },
                        move |result| to_page(PageMessage::RemoteAlbumLoaded(result)),
                    ));
                }
            }
            Screen::Search(state) => {
                if let Some(acquisition) = acquisition
                    && (force || !state.remote_started)
                {
                    state.remote_started = true;
                    let term = state.term.clone();
                    tasks.push(Task::perform(
                        async move {
                            // Lookups hit Lidarr's metadata server and can be slow; run both at once.
                            let (artists, albums) = tokio::join!(
                                acquisition.search_artists(&term),
                                acquisition.search_albums(&term)
                            );
                            Ok(RemoteResults {
                                artists: artists.map_err(|e| describe(&e))?,
                                albums: albums.map_err(|e| describe(&e))?,
                            })
                        },
                        move |result| to_page(PageMessage::RemoteSearchLoaded(result)),
                    ));
                }
            }
            Screen::Activity(state) => {
                if let Some(acquisition) = acquisition
                    && !state.loading
                    && (force || state.stale)
                {
                    state.loading = true;
                    state.stale = false;
                    tasks.push(Task::perform(
                        async move {
                            let (imported, failed) = tokio::join!(
                                acquisition.recent_imports(None),
                                acquisition.recent_failures(None)
                            );
                            Ok((
                                imported.map_err(|e| describe(&e))?,
                                failed.map_err(|e| describe(&e))?,
                            ))
                        },
                        move |result| to_page(PageMessage::ActivityLoaded(result)),
                    ));
                }
                // The queue may be from half a minute ago.
                tasks.push(self.check_downloads(force));
            }
            Screen::Wanted(state) => {
                if force {
                    state.outdated();
                }
                if let Some(acquisition) = acquisition
                    && let Some(range) = state.start(page.scroll)
                {
                    tasks.push(Task::perform(
                        async move { list_wanted(acquisition, range).await },
                        move |result| to_page(PageMessage::WantedListed(range, result)),
                    ));
                }
            }
            _ => {}
        }
        Task::batch(tasks)
    }

    /// Start loads the current page never got (say, a source turned on since it opened).
    fn load_current(&mut self) -> Task<Message> {
        match self.router.current() {
            Some(page) => {
                let id = page.id;
                // The other library pages keep what they loaded.
                let favorites = if matches!(page.screen, Screen::Favorites(_)) {
                    self.load_library_page(id, false)
                } else {
                    Task::none()
                };
                Task::batch([favorites, self.load_remote(id, false)])
            }
            None => Task::none(),
        }
    }

    /// Re-check acquisition state on the current page, and on others once they're shown again.
    fn refresh_acquisition(&mut self) -> Task<Message> {
        for page in self.router.pages_mut() {
            if let Screen::Wanted(state) = &mut page.screen {
                state.outdated();
            }
        }
        match self.router.current() {
            Some(page) => {
                let id = page.id;
                self.load_remote(id, true)
            }
            None => Task::none(),
        }
    }

    fn acquire(&mut self, action: Acquire) -> Task<Message> {
        if let Acquire::Done {
            key,
            outcome,
            change,
        } = action
        {
            self.pending.remove(&key);
            return match outcome {
                Ok(message) => {
                    if change == Acquired::Unwanted {
                        self.requested.remove(&key);
                        for page in self.router.pages_mut() {
                            if let Screen::Wanted(state) = &mut page.screen {
                                state.remove(&key);
                            }
                        }
                    } else {
                        self.requested.insert(key);
                    }
                    let toast = self.toast(message, false);
                    let refresh = self.refresh_acquisition();
                    let downloads = self.check_downloads(true);
                    // A new artist's albums arrive from Lidarr's metadata server a bit later.
                    let later = if change == Acquired::ArtistAdded {
                        Task::perform(tokio::time::sleep(ARTIST_REFRESH_DELAY), |()| {
                            Message::RefreshAcquisition
                        })
                    } else {
                        Task::none()
                    };
                    Task::batch([toast, refresh, downloads, later])
                }
                Err(error) => self.toast(error, true),
            };
        }

        let Some(acquisition) = self.acquisition() else {
            return self.toast("Connect Lidarr in Settings first", true);
        };
        let options = self.settings.lidarr.request_options();
        let (key, change) = match &action {
            Acquire::RequestAlbum { album, .. } | Acquire::SearchAlbum { album, .. } => {
                (album.clone(), Acquired::Requested)
            }
            Acquire::UnwantAlbum { album, .. } => (album.clone(), Acquired::Unwanted),
            Acquire::AddArtist { artist, .. } => (artist.clone(), Acquired::ArtistAdded),
            Acquire::Done { .. } => unreachable!("handled above"),
        };
        if !self.pending.insert(key.clone()) {
            return Task::none();
        }
        Task::perform(
            async move {
                match action {
                    Acquire::RequestAlbum {
                        album,
                        artist,
                        title,
                    } => {
                        let target = RequestTarget::Album {
                            mbid: album,
                            artist_mbid: artist,
                        };
                        acquisition
                            .request(&target, &options)
                            .await
                            .map(|()| {
                                if options.search_now {
                                    format!("Requested “{title}”, searching for it now")
                                } else {
                                    format!("Requested “{title}”")
                                }
                            })
                            .map_err(|e| format!("Couldn't request “{title}”: {}", describe(&e)))
                    }
                    Acquire::AddArtist { artist, name } => acquisition
                        .request(&RequestTarget::Artist { mbid: artist }, &options)
                        .await
                        .map(|()| format!("Added {name} to Lidarr"))
                        .map_err(|e| format!("Couldn't add {name}: {}", describe(&e))),
                    Acquire::SearchAlbum { album, title } => acquisition
                        .search_album_now(&album)
                        .await
                        .map(|()| format!("Searching for “{title}”"))
                        .map_err(|e| format!("Couldn't search for “{title}”: {}", describe(&e))),
                    Acquire::UnwantAlbum { album, title } => acquisition
                        .set_album_monitored(&album, false)
                        .await
                        .map(|()| format!("Lidarr no longer looks for “{title}”"))
                        .map_err(|e| format!("Couldn't change “{title}”: {}", describe(&e))),
                    Acquire::Done { .. } => unreachable!("handled above"),
                }
            },
            move |outcome| {
                Message::Acquire(Acquire::Done {
                    key,
                    outcome,
                    change,
                })
            },
        )
    }

    fn artist_settings_event(&mut self, event: artist_settings::Event) -> Task<Message> {
        use artist_settings::Event;
        match event {
            Event::Open { artist, name } => {
                let url = self.web_url(&artist);
                let defaults = self.settings.lidarr.request_options();
                let window = Window::new(artist, name, url, defaults);
                self.dialog = Some(Dialog::Artist(Box::new(window)));
                self.load_artist_settings()
            }
            Event::Loaded(check, result) => {
                if let Some(Dialog::Artist(window)) = &mut self.dialog {
                    window.loaded(check, result.map(|details| *details));
                }
                Task::none()
            }
            Event::Change {
                artist,
                name,
                changes,
            } => self.change_artist(&artist, &name, Step::Change(changes)),
            Event::Set(changes) => {
                let Some(Dialog::Artist(window)) = &mut self.dialog else {
                    return Task::none();
                };
                if !window.is_tracked() {
                    window.set(&changes);
                    return Task::none();
                }
                let (artist, name) = (window.artist.clone(), window.name.clone());
                self.change_artist(&artist, &name, Step::Change(changes))
            }
            Event::PickAlbums(mode) => {
                if let Some(Dialog::Artist(window)) = &mut self.dialog {
                    window.adding.monitor = mode;
                }
                Task::none()
            }
            Event::PickRootFolder(path) => {
                if let Some(Dialog::Artist(window)) = &mut self.dialog {
                    window.adding.root_folder = Some(path);
                }
                Task::none()
            }
            Event::SearchNow(on) => {
                if let Some(Dialog::Artist(window)) = &mut self.dialog {
                    window.adding.search_now = on;
                }
                Task::none()
            }
            Event::Add => {
                let Some(Dialog::Artist(window)) = &self.dialog else {
                    return Task::none();
                };
                let Some(request) = window.request() else {
                    return Task::none();
                };
                let (artist, name) = (window.artist.clone(), window.name.clone());
                self.change_artist(&artist, &name, Step::Add(request))
            }
            Event::PickExisting(choice) => {
                if let Some(Dialog::Artist(window)) = &mut self.dialog {
                    window.pick(choice.0);
                }
                Task::none()
            }
            Event::ApplyExisting => {
                let Some(Dialog::Artist(window)) = &self.dialog else {
                    return Task::none();
                };
                let Some(mode) = window.picked() else {
                    return Task::none();
                };
                let (artist, name) = (window.artist.clone(), window.name.clone());
                self.change_artist(&artist, &name, Step::Existing(mode))
            }
            Event::Search => {
                let Some(Dialog::Artist(window)) = &self.dialog else {
                    return Task::none();
                };
                let (artist, name) = (window.artist.clone(), window.name.clone());
                self.change_artist(&artist, &name, Step::Search)
            }
            Event::Done(artist, result) => self.artist_changed(&artist, result),
        }
    }

    fn releases_event(&mut self, event: releases::Event) -> Task<Message> {
        use releases::Event;
        match event {
            Event::Open { album, title } => {
                let window = releases::Window::new(album, title);
                self.dialog = Some(Dialog::Releases(Box::new(window)));
                self.search_releases()
            }
            Event::Again => self.search_releases(),
            Event::Found(search, result) => {
                if let Some(Dialog::Releases(window)) = &mut self.dialog {
                    window.found(search, result);
                }
                Task::none()
            }
            Event::Sort(column) => {
                if let Some(Dialog::Releases(window)) = &mut self.dialog {
                    window.sort_by(column);
                }
                scroll_to(releases::SCROLL, AbsoluteOffset { x: 0.0, y: 0.0 })
            }
            Event::More => {
                if let Some(Dialog::Releases(window)) = &mut self.dialog {
                    window.show_more();
                }
                Task::none()
            }
            Event::Pick(release) => {
                let acquisition = self.acquisition();
                let (Some(Dialog::Releases(window)), Some(acquisition)) =
                    (&mut self.dialog, acquisition)
                else {
                    return Task::none();
                };
                if !window.pick(&release) {
                    return Task::none();
                }
                let (album, title) = (window.album.clone(), window.title.clone());
                let picked = album.clone();
                Task::perform(
                    async move {
                        match acquisition.download_release(&album, &release).await {
                            Ok(()) => Ok(()),
                            Err(ProviderError::NotFound) => {
                                Err("this list is too old, so search again".to_owned())
                            }
                            Err(error) => Err(describe(&error)),
                        }
                    },
                    move |result| {
                        Message::Releases(Event::Picked {
                            album: picked.clone(),
                            title: title.clone(),
                            result,
                        })
                    },
                )
            }
            Event::Picked {
                album,
                title,
                result,
            } => {
                let open = match &mut self.dialog {
                    Some(Dialog::Releases(window)) if window.album == album => Some(window),
                    _ => None,
                };
                match (result, open) {
                    (Ok(()), open) => {
                        if open.is_some() {
                            self.dialog = None;
                        }
                        Task::batch([
                            self.toast(format!("Downloading “{title}”"), false),
                            self.check_downloads(true),
                            self.refresh_acquisition(),
                        ])
                    }
                    (Err(error), Some(window)) => {
                        window.failed(error);
                        Task::none()
                    }
                    (Err(error), None) => {
                        self.toast(format!("Couldn't download “{title}”: {error}"), true)
                    }
                }
            }
        }
    }

    /// Ask for the releases of the album whose window is open.
    fn search_releases(&mut self) -> Task<Message> {
        let acquisition = self.acquisition();
        let (Some(Dialog::Releases(window)), Some(acquisition)) = (&mut self.dialog, acquisition)
        else {
            return Task::none();
        };
        self.release_searches += 1;
        let search = self.release_searches;
        window.searching(search);
        let album = window.album.clone();
        Task::perform(
            async move { acquisition.releases(&album).await.map_err(|e| describe(&e)) },
            move |result| Message::Releases(releases::Event::Found(search, result)),
        )
    }

    /// Read the settings of the artist whose window is open.
    fn load_artist_settings(&mut self) -> Task<Message> {
        let acquisition = self.acquisition();
        let (Some(Dialog::Artist(window)), Some(acquisition)) = (&mut self.dialog, acquisition)
        else {
            return Task::none();
        };
        let check = window.next_check();
        let artist = window.artist.clone();
        Task::perform(
            async move {
                let details = async {
                    let (options, found, albums) = futures::try_join!(
                        acquisition.options(),
                        acquisition.artist(&artist),
                        acquisition.discography(&artist),
                    )?;
                    Ok(Box::new(artist_settings::Details {
                        known: found.is_some(),
                        tracked: found.and_then(|artist| artist.tracked),
                        albums,
                        options,
                    }))
                };
                details.await.map_err(|e: ProviderError| describe(&e))
            },
            move |result| Message::ArtistSettings(artist_settings::Event::Loaded(check, result)),
        )
    }

    /// Ask Lidarr to do something about an artist, once it's done with what's already running.
    fn change_artist(&mut self, artist: &Mbid, name: &str, step: Step) -> Task<Message> {
        let Some(acquisition) = self.acquisition() else {
            return self.toast("Connect Lidarr in Settings first", true);
        };
        if let Some(Dialog::Artist(window)) = &mut self.dialog
            && window.artist == *artist
        {
            window.started();
        }
        let Some(step) = self.working.start(artist, name, step) else {
            return Task::none();
        };
        let artist = artist.clone();
        let done = artist.clone();
        Task::perform(
            async move {
                let result = match step {
                    Step::Add(options) => {
                        let target = RequestTarget::Artist { mbid: artist };
                        acquisition.request(&target, &options).await.map(|()| 0)
                    }
                    Step::Change(changes) => acquisition
                        .change_artist(&artist, &changes)
                        .await
                        .map(|()| 0),
                    Step::Existing(mode) => {
                        acquisition.monitor_albums(&artist, mode).await.map(|()| 0)
                    }
                    Step::Search => acquisition.search_artist_now(&artist).await,
                };
                result.map_err(|e| describe(&e))
            },
            move |result| {
                Message::ArtistSettings(artist_settings::Event::Done(done.clone(), result))
            },
        )
    }

    fn artist_changed(&mut self, artist: &Mbid, result: Result<usize, String>) -> Task<Message> {
        // Nothing, when Lidarr was connected anew meanwhile.
        let Some(work) = self.working.finish(artist) else {
            return Task::none();
        };
        let succeeded = result.is_ok();
        if let (Step::Change(changes), true) = (&work.running, succeeded) {
            // The pages show it before Lidarr is asked again.
            for page in self.router.pages_mut() {
                let section = match &mut page.screen {
                    Screen::Artist(state) => &mut state.remote,
                    Screen::RemoteArtist(state) => &mut state.remote,
                    _ => continue,
                };
                if let Section::Loaded(data) = section
                    && let Some(found) = &mut data.artist
                    && found.mbid == *artist
                    && let Some(tracked) = &mut found.tracked
                {
                    tracked.apply(changes);
                }
            }
        }
        if succeeded && matches!(work.running, Step::Add(_)) {
            self.requested.insert(artist.clone());
            // Like Lidarr's own: done is done.
            if matches!(&self.dialog, Some(Dialog::Artist(window)) if window.artist == *artist) {
                self.dialog = None;
            }
        }
        let announcement = artist_settings::announcement(&work.name, &work.running, &result);
        let toast = match &mut self.dialog {
            Some(Dialog::Artist(window)) if window.artist == *artist => {
                window.done(&work.running, result);
                Task::none()
            }
            _ => self.toast(announcement, !succeeded),
        };
        if succeeded && !work.next.is_empty() {
            let next = self.change_artist(artist, &work.name, Step::Change(work.next));
            return Task::batch([toast, next]);
        }

        let refresh = Task::batch([self.refresh_acquisition(), self.load_artist_settings()]);
        // Another metadata profile makes Lidarr list the albums anew, which takes a moment. So
        // do a new artist's albums, and the first downloads.
        let settles = match &work.running {
            Step::Add(_) => true,
            Step::Change(changes) => changes.metadata_profile_id.is_some(),
            Step::Existing(_) => false,
            Step::Search => true,
        };
        let later = if succeeded && settles {
            Task::perform(tokio::time::sleep(ARTIST_REFRESH_DELAY), |()| {
                Message::RefreshAcquisition
            })
        } else {
            Task::none()
        };
        Task::batch([toast, refresh, later])
    }

    fn lidarr_connected(&mut self, result: Result<LidarrConnection, String>) -> Task<Message> {
        let connection = match result {
            Ok(connection) => connection,
            Err(error) => {
                self.form.lidarr_status = Status::Failed(error.clone());
                if matches!(self.router.current_route(), Some(Route::Settings)) {
                    return Task::none();
                }
                return self.toast(format!("Lidarr: {error}"), true);
            }
        };
        self.settings.lidarr.url = self.form.lidarr_url.trim().to_owned();
        self.settings.lidarr.api_key = self.form.lidarr_key.trim().to_owned();
        // Forget defaults that no longer exist on this server.
        let options = &connection.options;
        let lidarr = &mut self.settings.lidarr;
        if lidarr
            .root_folder
            .as_ref()
            .is_some_and(|root| !options.root_folders.iter().any(|r| &r.path == root))
        {
            lidarr.root_folder = None;
        }
        if lidarr
            .quality_profile_id
            .is_some_and(|id| !options.quality_profiles.iter().any(|p| p.id == id))
        {
            lidarr.quality_profile_id = None;
        }
        if lidarr
            .metadata_profile_id
            .is_some_and(|id| !options.metadata_profiles.iter().any(|p| p.id == id))
        {
            lidarr.metadata_profile_id = None;
        }
        self.form.lidarr_status = Status::Connected(connection.version.clone());
        self.lidarr = Some(connection);
        self.reset_acquisition();
        let save = self.save_settings();
        let prime = Task::batch([self.check_history(), self.check_downloads(true)]);
        let refresh = self.refresh_acquisition();
        // Lidarr can now find MusicBrainz IDs the library lacks.
        let suggestions = self.refresh_suggestions(true);
        Task::batch([save, prime, refresh, suggestions])
    }

    fn load_library_artists(&mut self) -> Task<Message> {
        let Some(library) = self.library.clone() else {
            return Task::none();
        };
        Task::perform(
            async move { library.artists().await.map_err(|e| describe(&e)) },
            Message::LibraryArtistsLoaded,
        )
    }

    /// Forget what the last Lidarr connection reported.
    fn reset_acquisition(&mut self) {
        self.downloads.reset();
        self.waiting.reset();
        self.working.clear();
        if matches!(
            self.dialog,
            Some(Dialog::Artist(_) | Dialog::Releases(_) | Dialog::SearchWanted { .. })
        ) {
            self.dialog = None;
        }
        self.imports = ImportWatcher::new();
        self.failures = HistoryCursor::default();
        self.history_checking = false;
        for page in self.router.pages_mut() {
            match &mut page.screen {
                Screen::Activity(state) => *state = activity::State::default(),
                Screen::Wanted(state) => *state = wanted::State::default(),
                _ => {}
            }
        }
    }

    /// Whether the Activity page is open.
    fn watching_downloads(&self) -> bool {
        matches!(self.router.current_route(), Some(Route::Activity))
    }

    /// Check the download queue, unless a check is running. `force` when it just changed.
    fn check_downloads(&mut self, force: bool) -> Task<Message> {
        let Some(acquisition) = self.acquisition() else {
            return Task::none();
        };
        let Some(check) = self.downloads.start(force) else {
            return Task::none();
        };
        Task::perform(
            async move { acquisition.activity().await.map_err(|e| describe(&e)) },
            move |result| Message::DownloadsChecked(check, result),
        )
    }

    fn downloads_checked(
        &mut self,
        check: u64,
        result: Result<Vec<DownloadItem>, String>,
    ) -> Task<Message> {
        if let Err(error) = &result {
            tracing::warn!(%error, "couldn't check the download queue");
        }
        let toast = match self.downloads.checked(check, result) {
            Some(problem) => self.toast(problem, true),
            None => Task::none(),
        };
        // Only for someone watching, or for an album waiting in the queue; the next check picks
        // up what it finds.
        let watching = self.watching_downloads();
        let queue = &self.snapshot.queue;
        let awaited = |item: &DownloadItem| {
            watching
                || item
                    .albums
                    .iter()
                    .any(|album| queue.waiting_album(&album.mbid).is_some())
        };
        let refresh = match self.lidarr.as_ref().map(|lidarr| lidarr.provider.clone()) {
            Some(acquisition) if self.downloads.refresh_due(Instant::now(), awaited) => {
                Task::perform(
                    async move {
                        acquisition
                            .refresh_downloads()
                            .await
                            .map_err(|e| describe(&e))
                    },
                    Message::DownloadsRefreshed,
                )
            }
            _ => Task::none(),
        };
        Task::batch([toast, refresh])
    }

    fn change_download(&self, item: &DownloadItem, action: downloads::Action) -> Task<Message> {
        let Some(acquisition) = self.acquisition() else {
            return Task::none();
        };
        let id = item.id.clone();
        let album = downloads::album_line(item);
        Task::perform(
            async move {
                let result = match action {
                    downloads::Action::Remove => acquisition.remove_download(&id).await,
                    downloads::Action::Retry => acquisition.retry_download(&id).await,
                };
                match (result, action) {
                    (Ok(()), downloads::Action::Remove) => Ok(format!("Removed “{album}”")),
                    (Ok(()), downloads::Action::Retry) => {
                        Ok(format!("Searching for another release of “{album}”"))
                    }
                    (Err(ProviderError::NotFound), _) => {
                        Err(format!("“{album}” isn't in the download queue any more"))
                    }
                    (Err(error), downloads::Action::Remove) => {
                        Err(format!("Couldn't remove “{album}”: {}", describe(&error)))
                    }
                    (Err(error), downloads::Action::Retry) => {
                        Err(format!("Couldn't replace “{album}”: {}", describe(&error)))
                    }
                }
            },
            Message::DownloadChanged,
        )
    }

    fn check_history(&mut self) -> Task<Message> {
        let Some(acquisition) = self.acquisition() else {
            return Task::none();
        };
        if self.history_checking {
            return Task::none();
        }
        self.history_checking = true;
        let imported = self.imports.cursor().map(str::to_owned);
        let failed = self.failures.date().map(str::to_owned);
        Task::perform(
            async move {
                tokio::join!(
                    acquisition.recent_imports(imported.as_deref()),
                    acquisition.recent_failures(failed.as_deref())
                )
            },
            |(imported, failed)| Message::HistoryChecked {
                imported: imported.map_err(|e| describe(&e)),
                failed: failed.map_err(|e| describe(&e)),
            },
        )
    }

    fn history_checked(
        &mut self,
        imported: Result<Vec<ImportedItem>, String>,
        failed: Result<Vec<FailedItem>, String>,
    ) -> Task<Message> {
        self.history_checking = false;
        let mut imported = match imported {
            Ok(items) => self.imports.advance(items),
            Err(error) => {
                tracing::warn!(%error, "couldn't check Lidarr imports");
                Vec::new()
            }
        };
        let new_imports = !imported.is_empty();
        imported.retain(|item| {
            !item
                .album_mbid
                .as_ref()
                .is_some_and(|album| self.waiting.already_arrived(album))
        });
        let failed = match failed {
            Ok(items) => self.failures.advance(items, |item| &item.date),
            Err(error) => {
                tracing::warn!(%error, "couldn't check failed downloads");
                Vec::new()
            }
        };
        if !new_imports && failed.is_empty() {
            return Task::none();
        }
        let library = self
            .library
            .clone()
            .filter(|library| library.capabilities().rescan);
        let now = Instant::now();
        let queue = self.snapshot.queue.clone();
        let is_waiting = |album: &Option<Mbid>| {
            album
                .as_ref()
                .filter(|album| queue.waiting_album(album).is_some())
                .cloned()
        };
        for album in failed.iter().filter(|item| !item.by_user) {
            if let Some(album) = is_waiting(&album.album_mbid) {
                self.waiting.failed(&album);
            }
        }
        for album in &imported {
            if let Some(album) = is_waiting(&album.album_mbid) {
                self.waiting.imported(&album, library.is_some(), now);
            }
        }
        let mut tasks = Vec::new();
        if let Some(summary) = failure_summary(&failed) {
            tasks.push(self.toast(summary, true));
        }
        if !imported.is_empty() {
            // Those waiting in the queue are announced when they can play.
            let others: Vec<&ImportedItem> = imported
                .iter()
                .filter(|item| is_waiting(&item.album_mbid).is_none())
                .collect();
            if !others.is_empty() {
                tasks.push(self.toast(import_summary(&others), false));
            }
            if let Some(library) = library {
                tasks.push(Task::perform(
                    async move { library.start_rescan().await.map_err(|e| describe(&e)) },
                    Message::Rescanned,
                ));
            }
        }
        // Activity pages further back in history load it when they're returned to.
        for page in self.router.pages_mut() {
            if let Screen::Activity(state) = &mut page.screen {
                state.stale = true;
            }
        }
        tasks.push(self.refresh_acquisition());
        Task::batch(tasks)
    }

    // --- Albums that aren't in the library yet ---

    fn waiting_event(&mut self, event: waiting::Event) -> Task<Message> {
        match event {
            waiting::Event::Queue { album, when } => self.queue_missing(&album, when),
            waiting::Event::Requested {
                album,
                title,
                result,
            } => {
                self.pending.remove(&album);
                match result {
                    Ok(()) => {
                        self.waiting.requested(&album);
                        self.requested.insert(album);
                        Task::batch([
                            self.refresh_acquisition(),
                            self.check_downloads(true),
                            self.check_waiting(),
                        ])
                    }
                    Err(error) => {
                        self.stop_waiting(&album);
                        self.toast(format!("Couldn't request “{title}”: {error}"), true)
                    }
                }
            }
            waiting::Event::AskedAgain(result) => {
                if let Err(error) = result {
                    tracing::warn!(%error, "couldn't ask Lidarr again for a waiting album");
                }
                Task::none()
            }
            waiting::Event::Change(album, when) => {
                if let Some(album) = self.snapshot.queue.waiting_album(&album) {
                    let mut album = album.clone();
                    album.when = when;
                    // Asked for anew, so it may interrupt for another while.
                    album.requested_at = waiting::unix_now();
                    self.send(PlayerCommand::Wait(album));
                }
                Task::none()
            }
            waiting::Event::Remove(album) => {
                let title = self
                    .snapshot
                    .queue
                    .waiting_album(&album)
                    .map(|album| album.title.clone());
                self.stop_waiting(&album);
                match title {
                    Some(title) => self.toast(
                        format!("“{title}” won't be queued. Lidarr still gets it"),
                        false,
                    ),
                    None => Task::none(),
                }
            }
            waiting::Event::Tick => self.check_waiting(),
            waiting::Event::Checked(check, reports) => {
                if !self.waiting.finish(check) {
                    return Task::none();
                }
                let tasks: Vec<_> = reports
                    .into_iter()
                    .map(|report| self.waiting_checked(report))
                    .collect();
                Task::batch(tasks)
            }
        }
    }

    /// Queue an album that isn't in the library, and have Lidarr get it unless it already has.
    fn queue_missing(&mut self, album: &RemoteAlbum, when: When) -> Task<Message> {
        if self.player.is_none() {
            return self.toast(
                "Audio playback isn't available (libmpv failed to start)",
                true,
            );
        }
        let Some(acquisition) = self.acquisition() else {
            return self.toast("Connect Lidarr in Settings first", true);
        };
        let Some(artist) = album.artist_mbid.clone() else {
            return Task::none();
        };
        let mbid = album.mbid.clone();
        let title = album.title.clone();
        let toast = self.toast(
            match when {
                When::Now => format!("“{title}” plays as soon as it's ready"),
                When::Next => format!("“{title}” plays next when it's ready"),
                When::InPlace => format!("“{title}” joins the queue when it's ready"),
            },
            false,
        );
        let known = self.snapshot.queue.waiting_album(&mbid).is_some();
        self.send(PlayerCommand::Wait(waiting::entry(album, when)));
        if known {
            return toast;
        }
        let on_its_way = self.downloads.find(&mbid).is_some()
            || matches!(
                album.state,
                AlbumAcquisitionState::Downloading { .. } | AlbumAcquisitionState::Available
            );
        self.waiting.add(album, !on_its_way);
        if on_its_way {
            return toast;
        }
        self.pending.insert(mbid.clone());
        let request = self.request_for_queue(acquisition, mbid.clone(), artist, move |result| {
            waiting::Event::Requested {
                album: mbid.clone(),
                title: title.clone(),
                result,
            }
        });
        Task::batch([toast, request])
    }

    /// Request an album and search for it now, whatever the setting for requests says: it's
    /// wanted in the queue.
    fn request_for_queue(
        &self,
        acquisition: Arc<dyn AcquisitionProvider>,
        album: Mbid,
        artist: Mbid,
        done: impl Fn(Result<(), String>) -> waiting::Event + Send + 'static,
    ) -> Task<Message> {
        let mut options = self.settings.lidarr.request_options();
        options.search_now = true;
        let target = RequestTarget::Album {
            mbid: album,
            artist_mbid: artist,
        };
        Task::perform(
            async move {
                acquisition
                    .request(&target, &options)
                    .await
                    .map_err(|e| describe(&e))
            },
            move |result| Message::Waiting(done(result)),
        )
    }

    fn stop_waiting(&mut self, album: &Mbid) {
        self.waiting.remove(album);
        // Any of its rows stands for the whole album.
        let row = self
            .snapshot
            .queue
            .items()
            .iter()
            .find(|item| item.waiting().is_some_and(|track| &track.album == album));
        if let Some(row) = row {
            self.send(PlayerCommand::Remove(vec![row.uid]));
        }
    }

    /// Look into every album that's waiting, unless that's already happening.
    fn check_waiting(&mut self) -> Task<Message> {
        let (Some(acquisition), Some(library)) = (self.acquisition(), self.library.clone()) else {
            return Task::none();
        };
        let queue = self.snapshot.queue.clone();
        let now = waiting::unix_now();
        for album in queue.waiting() {
            if waiting::overdue(album, now) {
                let mut album = album.clone();
                album.when = When::Next;
                self.send(PlayerCommand::Wait(album));
            }
        }
        let Some((check, jobs)) = self.waiting.start(&queue, Instant::now()) else {
            return Task::none();
        };
        let jobs = jobs
            .into_iter()
            .map(|job| waiting::check(job, acquisition.clone(), library.clone()));
        Task::perform(futures::future::join_all(jobs), move |reports| {
            Message::Waiting(waiting::Event::Checked(check, reports))
        })
    }

    fn waiting_checked(&mut self, report: waiting::Report) -> Task<Message> {
        let queue = self.snapshot.queue.clone();
        let Some(album) = queue.waiting_album(&report.mbid) else {
            return Task::none();
        };
        let outcome = self.waiting.take(report, &self.downloads, Instant::now());
        if !outcome.tracks.is_empty() {
            self.send(PlayerCommand::WaitingTracks {
                album: album.mbid.clone(),
                tracks: outcome.tracks,
            });
        }
        if let Some(detail) = outcome.arrived {
            self.waiting.arrived(&album.mbid);
            self.show_arrived(&album.mbid, &detail);
            self.send(PlayerCommand::Arrived {
                album: album.mbid.clone(),
                songs: detail.songs,
            });
            let title = &album.title;
            let held = self.snapshot.holds_arrivals();
            let toast = self.toast(
                match album.when {
                    When::Now if held => format!("“{title}” is ready. Press play to start it"),
                    When::Now => format!("“{title}” is ready"),
                    When::Next => format!("“{title}” is ready and plays next"),
                    When::InPlace => format!("“{title}” is ready in your queue"),
                },
                false,
            );
            let page = match self.router.current().map(|page| page.id) {
                Some(id) => self.load_library_page(id, true),
                None => Task::none(),
            };
            return Task::batch([
                toast,
                page,
                self.refresh_acquisition(),
                // Its artist may be new to the library.
                self.load_library_artists(),
            ]);
        }
        if outcome.ask_again
            && let Some(acquisition) = self.acquisition()
            && let Some(artist) = album.artist_mbid.clone()
        {
            tracing::info!(album = %album.mbid, "Lidarr isn't searching for a waiting album");
            return self.request_for_queue(
                acquisition,
                album.mbid.clone(),
                artist,
                waiting::Event::AskedAgain,
            );
        }
        Task::none()
    }

    /// Pages about an album that just arrived, also those further back, become its library page.
    fn show_arrived(&mut self, album: &Mbid, detail: &AlbumDetail) {
        for page in self.router.pages_mut() {
            if let Screen::RemoteAlbum(state) = &page.screen
                && &state.album.mbid == album
            {
                page.route = Route::Album(detail.album.id.clone());
                page.screen = Screen::Album(album::State::loaded(detail.clone()));
            }
        }
    }

    // --- Player ---

    fn send(&self, command: PlayerCommand) {
        if let Some(player) = &self.player {
            player.send(command);
        }
    }

    fn seek_to(&mut self, position: Duration) {
        self.position = position;
        self.position_at = Instant::now();
        self.send(PlayerCommand::Seek(position));
    }

    // --- Lyrics ---

    /// How the panels in the side bar are laid out.
    pub fn panels(&self) -> &SidePanel {
        &self.settings.side_panel
    }

    pub fn lyrics_visible(&self) -> bool {
        if self.now_playing.open {
            return self.now_playing.lyrics;
        }
        self.side_open && !self.settings.side_panel.is_folded(Panel::Lyrics)
    }

    /// Where playback is now: the last report plus the time since, while playing.
    fn playback_position(&self) -> Duration {
        if self.snapshot.status == PlaybackStatus::Playing {
            // Reports come every 250 ms; don't run on if they stop.
            self.position + self.position_at.elapsed().min(Duration::from_millis(500))
        } else {
            self.position
        }
    }

    fn panels_event(&mut self, event: panels::Event) -> Task<Message> {
        match event {
            panels::Event::Toggle(panel) => {
                let folded = self.settings.side_panel.is_folded(panel);
                return self.fold_panel(panel, !folded);
            }
            panels::Event::Move { panel, to } => self.settings.side_panel.move_to(panel, to),
            panels::Event::Resize(open) => {
                self.settings.side_panel.resize(&open);
                // Saved once the line is let go.
                return Task::none();
            }
            panels::Event::Widen(width) => {
                self.settings.side_panel.set_width(width);
                return self.lyrics_rewrapped();
            }
            panels::Event::Resized => {}
        }
        self.save_settings()
    }

    /// The side bar's width changed, or may have with the window's.
    fn lyrics_rewrapped(&mut self) -> Task<Message> {
        if !self.lyrics_visible() {
            return Task::none();
        }
        let now = Instant::now();
        self.lyrics.rewrapped(now);
        self.lyrics.sync(self.playback_position(), now)
    }

    fn fold_panel(&mut self, panel: Panel, folded: bool) -> Task<Message> {
        self.settings.side_panel.fold(panel, folded);
        let saved = self.save_settings();
        if panel == Panel::Lyrics {
            Task::batch([saved, self.side_changed()])
        } else {
            saved
        }
    }

    /// The side bar opened, or the lyrics in it did.
    fn side_changed(&mut self) -> Task<Message> {
        Task::batch([self.refresh_suggestions(false), self.lyrics_shown()])
    }

    /// The lyrics may have become visible, here or there.
    fn lyrics_shown(&mut self) -> Task<Message> {
        if !self.lyrics_visible() {
            return Task::none();
        }
        self.lyrics.view_created(Instant::now());
        self.refresh_lyrics()
    }

    // --- The large view of what's playing ---

    fn now_playing_event(&mut self, event: now_playing::Event) -> Task<Message> {
        match event {
            now_playing::Event::Open => {
                if self.now_playing.open || self.snapshot.current_song().is_none() {
                    return Task::none();
                }
                self.close_viewer();
                self.menu = None;
                self.drag = None;
                self.now_playing.open = true;
                Task::batch([self.refresh_large_cover(), self.lyrics_shown()])
            }
            now_playing::Event::Close => self.close_now_playing(),
            now_playing::Event::WholeScreen => window::latest().and_then(|id| {
                window::mode(id)
                    .map(move |mode| Message::NowPlaying(now_playing::Event::Mode(id, mode)))
            }),
            now_playing::Event::Mode(id, mode) => {
                let fill = mode != window::Mode::Fullscreen;
                self.now_playing.whole_screen = fill && self.now_playing.open;
                window::set_mode(id, window_mode(fill))
            }
        }
    }

    fn close_now_playing(&mut self) -> Task<Message> {
        if !std::mem::take(&mut self.now_playing.open) {
            return Task::none();
        }
        let restore = if std::mem::take(&mut self.now_playing.whole_screen) {
            window::latest().and_then(|id| window::set_mode(id, window_mode(false)))
        } else {
            Task::none()
        };
        Task::batch([restore, self.refresh_large_cover(), self.lyrics_shown()])
    }

    /// Load the playing song's cover at full size while it's shown large, and let go of others.
    fn refresh_large_cover(&mut self) -> Task<Message> {
        let song = self.snapshot.current_song();
        let wanted = song
            .and_then(|song| song.cover_art.as_ref())
            .filter(|_| self.now_playing.open)
            .map(|id| ImageKey::cover(id, images::FULL));
        if wanted == self.now_playing.cover {
            return Task::none();
        }
        if let Some(old) = std::mem::replace(&mut self.now_playing.cover, wanted.clone()) {
            self.images.forget(&old);
        }
        wanted.map_or_else(Task::none, |key| self.load_image(key))
    }

    /// While the side bar is open, look up artists similar to the one playing, unless they
    /// are already there for that artist. `force` looks again anyway (the setting changed).
    fn refresh_suggestions(&mut self, force: bool) -> Task<Message> {
        if !self.side_open {
            return Task::none();
        }
        let seed = self
            .snapshot
            .current_song()
            .and_then(|song| suggestions::seed(song, &self.library_artists));
        let Some((artist, library_mbid)) = seed else {
            self.suggestions = None;
            return Task::none();
        };
        // Without an ID from the library, one Lidarr found by the artist's name.
        let key = normalize_name(&artist);
        let searched = self.artist_mbids.get(&key);
        let mbid = library_mbid.or_else(|| searched.cloned().flatten());
        let unchanged = self.suggestions.as_ref().is_some_and(|open| {
            open.artist == artist
                && open.mbid == mbid
                && !matches!(open.status, suggestions::Status::Failed(_))
        });
        if unchanged && !force {
            return Task::none();
        }

        enum Next {
            Similar(Arc<dyn SimilarityProvider>, Mbid),
            FindMbid(Arc<dyn AcquisitionProvider>),
            Show(suggestions::Status),
        }
        let next = match (self.similarity.clone(), mbid.clone(), self.acquisition()) {
            (None, ..) => Next::Show(suggestions::Status::Off),
            (Some(similarity), Some(mbid), _) => Next::Similar(similarity, mbid),
            (Some(_), None, Some(acquisition)) if searched.is_none() => Next::FindMbid(acquisition),
            (Some(_), None, acquisition) => Next::Show(suggestions::Status::NoMbid {
                searched: acquisition.is_some(),
            }),
        };
        let status = match &next {
            Next::Show(status) => status.clone(),
            Next::Similar(..) | Next::FindMbid(_) => suggestions::Status::Loading,
        };
        self.suggestions = Some(Suggestions {
            artist: artist.clone(),
            mbid,
            status,
        });
        match next {
            Next::Show(_) => Task::none(),
            Next::Similar(similarity, mbid) => Task::perform(
                {
                    let mbid = mbid.clone();
                    async move {
                        similarity
                            .similar_artists(&mbid, SIMILAR_ARTISTS)
                            .await
                            .map_err(|e| describe(&e))
                    }
                },
                move |result| Message::SuggestionsLoaded(mbid.clone(), result),
            ),
            Next::FindMbid(acquisition) => Task::perform(
                async move {
                    let found = discovery::find_artist_mbid(&artist, acquisition.as_ref()).await;
                    let result = found
                        .map(|mbid| mbid.and_then(suggestions::usable))
                        .map_err(|e| describe(&e));
                    (key, result)
                },
                |(name, result)| Message::ArtistMbidFound { name, result },
            ),
        }
    }

    /// While the lyrics show, look up the current song's and follow along.
    fn refresh_lyrics(&mut self) -> Task<Message> {
        if !self.lyrics_visible() {
            return Task::none();
        }
        let song = self.snapshot.current_song().cloned();
        let lookup = if self
            .lyrics
            .show(song.as_ref().map(|song| &song.id), Instant::now())
            && let Some(song) = song
        {
            let id = song.id.clone();
            Task::perform(
                lyrics::find(self.library.clone(), self.online_lyrics.clone(), song),
                move |result| Message::Lyrics(lyrics::Event::Loaded(id, result)),
            )
        } else {
            Task::none()
        };
        Task::batch([lookup, self.sync_lyrics()])
    }

    /// Light up the line being sung. If the next line starts before the next position report,
    /// look again right then, so lines change on time.
    fn sync_lyrics(&mut self) -> Task<Message> {
        if !self.lyrics_visible() {
            return Task::none();
        }
        let position = self.playback_position();
        let follow = self.lyrics.sync(position, Instant::now());
        let tick = match self.lyrics.next_change(position) {
            Some(wait)
                if self.snapshot.status == PlaybackStatus::Playing && wait < LYRICS_TICK_WITHIN =>
            {
                Task::perform(tokio::time::sleep(wait + Duration::from_millis(5)), |()| {
                    Message::Lyrics(lyrics::Event::Tick)
                })
            }
            _ => Task::none(),
        };
        Task::batch([follow, tick])
    }

    fn lyrics_event(&mut self, event: lyrics::Event) -> Task<Message> {
        let now = Instant::now();
        match event {
            lyrics::Event::Loaded(song, result) => {
                self.lyrics.loaded(song, result, now);
                self.sync_lyrics()
            }
            lyrics::Event::Scrolled(viewport) => {
                self.lyrics.scrolled(viewport.absolute_offset().y, now);
                Task::none()
            }
            lyrics::Event::Measured(offset) => self.lyrics.measured(offset, now),
            lyrics::Event::Frame(at) => self.lyrics.frame(at),
            lyrics::Event::Seek(position) => {
                self.lyrics.resume();
                self.seek_to(position);
                self.sync_lyrics()
            }
            lyrics::Event::Tick => self.sync_lyrics(),
        }
    }

    /// Fetch songs (an album's, an artist's in discography order, a playlist's), optionally
    /// shuffled, then play or queue them.
    fn play_source(
        &self,
        source: SongSource,
        shuffle: bool,
        placement: Placement,
    ) -> Task<Message> {
        let Some(library) = self.library.clone() else {
            return Task::none();
        };
        Task::perform(
            async move {
                let mut songs = source.resolve(library).await?;
                if shuffle {
                    songs.shuffle(&mut rand::rng());
                }
                Ok(songs)
            },
            move |result| Message::Enqueue(result, placement),
        )
    }

    // --- Right-click menus ---

    /// What the menu for a right-clicked thing offers, given what's loaded and favorited now.
    fn menu_entries(&self, target: &Target) -> Vec<menu::Entry> {
        let mut menu = menu::Builder::default();
        match target {
            Target::PageSong { page, index } => {
                let Some(screen) = self.router.page(*page).map(|page| &page.screen) else {
                    return Vec::new();
                };
                let Some(song) = page_song_list(screen).get(*index) else {
                    return Vec::new();
                };
                let to_page = |message| Message::Page(*page, message);
                menu.item(Icon::Play, "Play", to_page(PageMessage::PlayFrom(*index)))
                    .item(
                        Icon::PlayNext,
                        "Play next",
                        to_page(PageMessage::QueueOne(*index, Placement::Next)),
                    )
                    .item(
                        Icon::Add,
                        "Add to queue",
                        to_page(PageMessage::QueueOne(*index, Placement::Last)),
                    );
                self.song_entries(&mut menu, song, Some(screen));
                if let Some(remove) = playlist_removal(screen, &[*index]) {
                    menu.group()
                        .danger(Icon::Close, "Remove from this playlist", remove);
                }
            }
            Target::SleepTimer => {
                let set = |timer| Message::Control(PlayerCommand::SetSleep(timer));
                for (minutes, name) in SLEEP_TIMES {
                    menu.item(
                        Icon::Moon,
                        format!("Stop in {name}"),
                        set(Some(SleepTimer::After(Duration::from_secs(minutes * 60)))),
                    );
                }
                if self.snapshot.status != PlaybackStatus::Stopped {
                    menu.item(
                        Icon::Note,
                        "Stop after this song",
                        set(Some(SleepTimer::EndOfSong)),
                    );
                }
                if self.snapshot.sleep.is_some() {
                    menu.group()
                        .item(Icon::Close, "Turn off the sleep timer", set(None));
                }
            }
            Target::QueueItem(uid) | Target::QueueRow(uid) => {
                let queue = &self.snapshot.queue;
                let Some((at, item)) = queue
                    .position_of(*uid)
                    .and_then(|at| queue.get(at).map(|item| (at, item)))
                else {
                    return Vec::new();
                };
                let song = match (item.song(), item.waiting()) {
                    (Some(song), _) => song,
                    (None, Some(track)) => {
                        if let Some(album) = queue.waiting_album(&track.album) {
                            let about = Arc::new(self.waiting.describe(album));
                            self.waiting_entries(&mut menu, album, &about);
                        }
                        return menu.build();
                    }
                    (None, None) => return Vec::new(),
                };
                if queue.current_index() != Some(at) {
                    menu.item(
                        Icon::Play,
                        "Play",
                        Message::Control(PlayerCommand::JumpTo(*uid)),
                    );
                    menu.item(
                        Icon::PlayNext,
                        "Play next",
                        Message::Control(self.play_next_in_queue(vec![*uid])),
                    );
                }
                menu.item(
                    Icon::Close,
                    "Remove from queue",
                    Message::Control(PlayerCommand::Remove(vec![*uid])),
                );
                self.song_entries(&mut menu, song, None);
            }
            Target::Album(album) => {
                let play = |placement| Message::PlayAlbum(album.id.clone(), placement);
                Self::play_entries(&mut menu, play);
                menu.group().item(
                    Icon::PlaylistAdd,
                    "Add to playlist…",
                    Message::Playlist(PlaylistMessage::AddTo(
                        SongSource::Album(album.id.clone()),
                        album.name.clone(),
                    )),
                );
                menu.group().artist_links(&album.artists);
                let item = LibraryItemId::Album(album.id.clone());
                let starred = self.is_starred(&item, album.starred);
                menu.group()
                    .favorite(starred, |on| Message::ToggleStar(item.clone(), on));
            }
            Target::Artist(artist) => {
                let play = |placement| Message::PlayArtist(artist.id.clone(), placement);
                Self::play_entries(&mut menu, play);
                menu.group()
                    .item(
                        Icon::Radio,
                        "Start radio",
                        Message::StartArtistRadio(artist.id.clone(), artist.name.clone()),
                    )
                    .item(
                        Icon::PlaylistAdd,
                        "Add to playlist…",
                        Message::Playlist(PlaylistMessage::AddTo(
                            SongSource::Artist(artist.id.clone()),
                            artist.name.clone(),
                        )),
                    );
                let item = LibraryItemId::Artist(artist.id.clone());
                let starred = self.is_starred(&item, artist.starred);
                menu.group()
                    .favorite(starred, |on| Message::ToggleStar(item.clone(), on));
            }
            Target::Playlist(playlist) => {
                let play = |placement| Message::PlayPlaylist(playlist.id.clone(), placement);
                Self::play_entries(&mut menu, play);
                menu.group().item(
                    Icon::PlaylistAdd,
                    "Add to another playlist…",
                    Message::Playlist(PlaylistMessage::AddTo(
                        SongSource::Playlist(playlist.id.clone()),
                        playlist.name.clone(),
                    )),
                );
                if playlist.editable {
                    menu.group()
                        .item(
                            Icon::Edit,
                            "Rename…",
                            Message::Playlist(PlaylistMessage::Rename(playlist.clone())),
                        )
                        .danger(
                            Icon::Delete,
                            "Delete playlist…",
                            Message::Playlist(PlaylistMessage::ConfirmDelete(playlist.clone())),
                        );
                }
            }
            Target::RemoteAlbum(album) => match self.snapshot.queue.waiting_album(&album.mbid) {
                Some(waiting) => self.waiting_entries(&mut menu, waiting, album),
                None => {
                    if album.artist_mbid.is_some() && self.lidarr.is_some() {
                        Self::when_entries(&mut menu, None, |when| waiting::Event::Queue {
                            album: album.clone(),
                            when,
                        });
                    }
                    self.remote_entries(&mut menu, album);
                }
            },
        }
        menu.build()
    }

    /// What can be done with an album that's waiting in the queue.
    fn waiting_entries(
        &self,
        menu: &mut menu::Builder,
        album: &WaitingAlbum,
        about: &Arc<RemoteAlbum>,
    ) {
        let mbid = album.mbid.clone();
        Self::when_entries(menu, Some(album.when), |when| {
            waiting::Event::Change(mbid.clone(), when)
        });
        self.remote_entries(menu, about);
        menu.group().danger(
            Icon::Close,
            "Don't queue it",
            Message::Waiting(waiting::Event::Remove(album.mbid.clone())),
        );
    }

    /// The choices for when an album that isn't here yet should play, without the one it has.
    fn when_entries(
        menu: &mut menu::Builder,
        current: Option<When>,
        event: impl Fn(When) -> waiting::Event,
    ) {
        for (icon, when) in [
            (Icon::Play, When::Now),
            (Icon::PlayNext, When::Next),
            (Icon::Add, When::InPlace),
        ] {
            if current != Some(when) {
                menu.item(icon, waiting::label(when), Message::Waiting(event(when)));
            }
        }
    }

    /// What every menu of an album that isn't in the library has: request it, go to its page and
    /// its artist's.
    fn remote_entries(&self, menu: &mut menu::Builder, album: &Arc<RemoteAlbum>) {
        menu.group();
        for action in album_actions(&self.acquire_ctx(), album) {
            if let Some(message) = action.message {
                menu.item(action.icon, action.label, message);
            }
        }
        menu.group();
        let on_its_page = matches!(
            self.router.current_route(),
            Some(Route::RemoteAlbum(open)) if open.mbid == album.mbid
        );
        if !on_its_page {
            menu.item(
                Icon::Album,
                "Go to album",
                Message::Navigate(Route::RemoteAlbum(album.clone())),
            );
        }
        if let Some(artist) = &album.artist_mbid {
            let route = artist_route(&self.library_artists, artist, &album.artist_name);
            if self.router.current_route() != Some(&route) {
                menu.item(
                    Icon::Artist,
                    format!("Go to {}", album.artist_name),
                    Message::Navigate(route),
                );
            }
        }
    }

    fn play_entries(menu: &mut menu::Builder, play: impl Fn(Placement) -> Message) {
        menu.item(Icon::Play, "Play", play(Placement::Now))
            .item(Icon::PlayNext, "Play next", play(Placement::Next))
            .item(Icon::Add, "Add to queue", play(Placement::Last));
    }

    /// What every song's menu has: start a radio, add to a playlist, go to its album and artists, favorite.
    fn song_entries(&self, menu: &mut menu::Builder, song: &Song, screen: Option<&Screen>) {
        menu.group()
            .item(
                Icon::Radio,
                "Start radio",
                Message::StartRadio(Box::new(song.clone())),
            )
            .item(
                Icon::PlaylistAdd,
                "Add to playlist…",
                Message::Playlist(PlaylistMessage::AddTo(
                    SongSource::Songs(vec![song.clone()]),
                    song.title.clone(),
                )),
            );
        menu.group();
        if let Some(album) = &song.album_id {
            let on_its_page = matches!(screen, Some(Screen::Album(state)) if &state.id == album);
            if !on_its_page {
                menu.item(
                    Icon::Album,
                    "Go to album",
                    Message::Navigate(Route::Album(album.clone())),
                );
            }
        }
        menu.artist_links(&song.artists);
        let item = LibraryItemId::Song(song.id.clone());
        let starred = self.is_starred(&item, song.starred);
        menu.group()
            .favorite(starred, |on| Message::ToggleStar(item.clone(), on));
    }

    // --- Selecting songs ---

    /// Forget the selection once its list is out of sight, or has other songs in those places.
    fn check_selection(&mut self) {
        let queue_shows = self.queue_shows();
        self.over_queue &= queue_shows;
        let current = match self.selection.list() {
            None => return,
            Some(ListId::Queue) => queue_shows,
            Some(ListId::Page(id)) => self.router.current().is_some_and(|page| {
                page.id == id && self.selection.fits(page_song_list(&page.screen))
            }),
        };
        if !current {
            self.selection.clear();
        }
    }

    /// Whether the queue is there to be seen, unless the full-screen view covers it.
    fn queue_shows(&self) -> bool {
        self.side_open && !self.settings.side_panel.is_folded(Panel::Queue)
    }

    /// The rows of a list that can be selected.
    fn rows(&self, list: ListId) -> Vec<Row> {
        match list {
            ListId::Queue => {
                let items = self.snapshot.queue.items();
                items.iter().map(Row::of_queue).collect()
            }
            ListId::Page(id) => {
                let page = self.router.page(id);
                let songs = page.map_or(&[][..], |page| songs_shown(&page.screen));
                songs.iter().enumerate().map(Row::of_page).collect()
            }
        }
    }

    fn pick(&mut self, target: &Target, reach: Reach) {
        let (list, at) = match target {
            Target::PageSong { page, index } => (ListId::Page(*page), Some(*index)),
            Target::QueueRow(uid) => (ListId::Queue, self.snapshot.queue.position_of(*uid)),
            _ => return,
        };
        if let Some(at) = at {
            let rows = self.rows(list);
            self.selection.click(list, &rows, at, reach);
        }
    }

    /// Select the list that has a selection already, or else the queue with the pointer over it,
    /// or else the page's songs.
    fn select_all(&mut self) -> Task<Message> {
        if self.now_playing.open
            || self.menu.is_some()
            || self.dialog.is_some()
            || self.viewer.is_some()
        {
            return Task::none();
        }
        let list = self.selection.list().or_else(|| {
            let page = self.router.current()?;
            let queue = self.over_queue || songs_shown(&page.screen).is_empty();
            Some(match queue {
                true => ListId::Queue,
                false => ListId::Page(page.id),
            })
        });
        let list = match list {
            Some(ListId::Queue) if !self.queue_shows() => return Task::none(),
            Some(list) => list,
            None => return Task::none(),
        };
        if let ListId::Page(id) = list
            && let Some(Screen::Songs(state)) = self.router.page(id).map(|page| &page.screen)
            && !state.exhausted
        {
            return self.toast(
                "Not all your songs are loaded on this page, so they can't all be selected",
                false,
            );
        }
        let rows = self.rows(list);
        self.selection.add(list, &rows);
        Task::none()
    }

    /// Whether `target` is one of several things selected, so whatever is done to it is meant for
    /// all of them. If it's a row that isn't selected, that ends the selection.
    fn about_selection(&mut self, target: &Target) -> bool {
        let selected = match target {
            Target::PageSong { page, index } => {
                let screen = self.router.page(*page).map(|page| &page.screen);
                screen
                    .and_then(|screen| page_song_list(screen).get(*index))
                    .is_some_and(|song| self.selection.has_song(*page, *index, &song.id))
            }
            Target::QueueRow(uid) => self.selection.has_item(*uid),
            _ => return false,
        };
        if !selected {
            self.selection.clear();
            return false;
        }
        let (songs, albums) = self.selected();
        songs.len() + albums > 1
    }

    /// The selected songs in the order they're in, and how many albums are selected that aren't
    /// in the library yet.
    fn selected(&self) -> (Vec<&Song>, usize) {
        match self.selection.list() {
            None => (Vec::new(), 0),
            Some(ListId::Queue) => {
                let items = self.selection.items(&self.snapshot.queue);
                let albums: HashSet<&Mbid> = items
                    .iter()
                    .filter_map(|item| item.waiting().map(|track| &track.album))
                    .collect();
                let songs = items.iter().filter_map(|item| item.song()).collect();
                (songs, albums.len())
            }
            Some(ListId::Page(id)) => {
                let page = self.router.page(id);
                let songs = page.map_or(&[][..], |page| page_song_list(&page.screen));
                let selected = self.selection.songs(id, songs);
                (selected.into_iter().map(|(_, song)| song).collect(), 0)
            }
        }
    }

    /// The menu for everything that's selected.
    fn selection_entries(&self) -> Vec<menu::Entry> {
        let mut menu = menu::Builder::default();
        let (songs, albums) = self.selected();
        menu.title(selection::label(songs.len(), albums));
        if self.selection.list() == Some(ListId::Queue) {
            menu.item(
                Icon::PlayNext,
                "Play next",
                Message::Selected(Action::Play(Placement::Next)),
            )
            .item(
                Icon::Close,
                "Remove from queue",
                Message::Selected(Action::Remove),
            );
        } else {
            Self::play_entries(&mut menu, |placement| {
                Message::Selected(Action::Play(placement))
            });
        }
        if !songs.is_empty() {
            menu.group().item(
                Icon::PlaylistAdd,
                "Add to playlist…",
                Message::Selected(Action::AddToPlaylist),
            );
            let all_starred = songs.iter().all(|song| self.is_favorite(song));
            menu.group()
                .favorite(all_starred, |on| Message::Selected(Action::Star(on)));
        }
        if self.selected_in_playlist().is_some() {
            menu.group().danger(
                Icon::Close,
                "Remove from this playlist",
                Message::Selected(Action::Remove),
            );
        }
        menu.build()
    }

    /// The selected songs of a playlist the user may change, and where they are in it.
    fn selected_in_playlist(&self) -> Option<Message> {
        let Some(ListId::Page(id)) = self.selection.list() else {
            return None;
        };
        let screen = &self.router.page(id)?.screen;
        let songs = self.selection.songs(id, page_song_list(screen));
        let rows: Vec<usize> = songs.into_iter().map(|(index, _)| index).collect();
        playlist_removal(screen, &rows)
    }

    fn selected_action(&mut self, action: Action) -> Task<Message> {
        let in_queue = self.selection.list() == Some(ListId::Queue);
        let (songs, albums) = self.selected();
        let songs: Vec<Song> = songs.into_iter().cloned().collect();
        match action {
            // They're in the queue already, so they move.
            Action::Play(_) if in_queue => {
                let playing = self.snapshot.current().map(|item| item.uid);
                let items = self.selection.items(&self.snapshot.queue);
                let uids = items.iter().map(|item| item.uid);
                let uids = uids.filter(|uid| Some(*uid) != playing).collect();
                self.send(self.play_next_in_queue(uids));
                Task::none()
            }
            Action::Play(placement) => self.enqueue(songs, placement, 0),
            Action::AddToPlaylist => {
                let what = selection::label(songs.len(), 0);
                self.playlist_message(PlaylistMessage::AddTo(SongSource::Songs(songs), what))
            }
            Action::Star(starred) => {
                let items: Vec<LibraryItemId> = songs
                    .iter()
                    .filter(|song| self.is_favorite(song) != starred)
                    .map(|song| LibraryItemId::Song(song.id.clone()))
                    .collect();
                let count = selection::label(items.len(), 0);
                let text = if starred {
                    format!("Added {count} to your favorites")
                } else {
                    format!("Removed {count} from your favorites")
                };
                Task::batch([self.toast(text, false), self.star(items, starred)])
            }
            Action::Remove if in_queue => {
                let items = self.selection.items(&self.snapshot.queue);
                let uids: Vec<u64> = items.iter().map(|item| item.uid).collect();
                let taken = self.snapshot.queue.taken(&uids);
                for album in taken.waiting() {
                    self.waiting.remove(&album.mbid);
                }
                self.selection.clear();
                self.send(PlayerCommand::Remove(uids));
                let what = selection::label(songs.len(), albums);
                let undo = ("Undo", Message::PutBack(Box::new(taken)));
                self.push_toast(format!("Removed {what} from the queue"), false, Some(undo))
            }
            Action::Remove => match self.selected_in_playlist() {
                Some(remove) => {
                    self.selection.clear();
                    self.update(remove)
                }
                None => Task::none(),
            },
        }
    }

    fn is_favorite(&self, song: &Song) -> bool {
        self.is_starred(&LibraryItemId::Song(song.id.clone()), song.starred)
    }

    /// Add to the favorites, or take out of them. Shows right away, before the server has it.
    fn star(&mut self, items: Vec<LibraryItemId>, starred: bool) -> Task<Message> {
        let Some(library) = self.library.clone() else {
            return Task::none();
        };
        let changed = items.iter().map(|item| (item.clone(), starred));
        self.starred.extend(changed);
        for page in self.router.pages_mut() {
            if let Screen::Favorites(state) = &mut page.screen {
                state.retain(|item| self.starred.get(item).copied().unwrap_or(true));
            }
        }
        Task::perform(
            async move {
                for (done, item) in items.iter().enumerate() {
                    if let Err(error) = library.set_starred(item, starred).await {
                        return Err((items[done..].to_vec(), describe(&error)));
                    }
                }
                Ok(())
            },
            move |result| Message::Starred(starred, result),
        )
    }

    /// The gap above row `slot` of the queue.
    fn queue_gap(&self, slot: usize) -> Gap {
        let uid = |index| self.snapshot.queue.get(index).map(|item| item.uid);
        Gap {
            after: slot.checked_sub(1).and_then(uid),
            before: uid(slot),
        }
    }

    /// Moves queue items to right after the current song.
    fn play_next_in_queue(&self, uids: Vec<u64>) -> PlayerCommand {
        let next = self.snapshot.queue.current_index().map_or(0, |at| at + 1);
        let gap = self.queue_gap(next);
        PlayerCommand::Move { uids, gap }
    }

    // --- Dragging ---

    fn drag_event(&mut self, event: drag::Event) -> Task<Message> {
        match event {
            drag::Event::Start(target) => {
                // In a list that can be reordered, the list has started it already.
                if self.drag.is_some() || self.now_playing.open {
                    return Task::none();
                }
                let carried = if self.about_selection(&target) {
                    let (label, songs) = self.carried_selection();
                    songs.map(|songs| (label, songs))
                } else {
                    self.carried(&target)
                };
                if let Some((label, songs)) = carried {
                    self.menu = None;
                    self.drag = Some(Drag {
                        label,
                        songs: Some(songs),
                        place: None,
                        at: self.pointer,
                        speeds: Speeds::default(),
                    });
                }
                Task::none()
            }
            drag::Event::Playlists { speed } => {
                if let Some(drag) = &mut self.drag {
                    drag.speeds.playlists = speed;
                }
                Task::none()
            }
            drag::Event::Drop(playlist) => {
                let Some(songs) = self.drag.take().and_then(|drag| drag.songs) else {
                    return Task::none();
                };
                let takes = self
                    .playlists
                    .iter()
                    .flatten()
                    .any(|p| p.id == playlist && p.editable);
                if takes {
                    self.add_to_playlist(playlist, songs, false)
                } else {
                    Task::none()
                }
            }
        }
    }

    /// What to call the selection, and its songs in the library if there are any.
    fn carried_selection(&self) -> (String, Option<SongSource>) {
        let (songs, albums) = self.selected();
        let label = selection::label(songs.len(), albums);
        let songs: Vec<Song> = songs.into_iter().cloned().collect();
        (
            label,
            (!songs.is_empty()).then_some(SongSource::Songs(songs)),
        )
    }

    /// The name and songs of something in the library that can go in a playlist or the queue.
    fn carried(&self, target: &Target) -> Option<(String, SongSource)> {
        let song = |song: &Song| (song.title.clone(), SongSource::Songs(vec![song.clone()]));
        match target {
            Target::PageSong { page, index } => {
                let screen = &self.router.page(*page)?.screen;
                page_song_list(screen).get(*index).map(song)
            }
            Target::QueueItem(uid) | Target::QueueRow(uid) => {
                let queue = &self.snapshot.queue;
                queue.get(queue.position_of(*uid)?)?.song().map(song)
            }
            Target::Album(album) => Some((album.name.clone(), SongSource::Album(album.id.clone()))),
            Target::Artist(artist) => {
                Some((artist.name.clone(), SongSource::Artist(artist.id.clone())))
            }
            Target::Playlist(_) | Target::RemoteAlbum(_) | Target::SleepTimer => None,
        }
    }

    fn reorder_event(&mut self, event: reorder::Event) -> Task<Message> {
        match event {
            reorder::Event::Start { list, index, at } => {
                self.menu = None;
                let dragged = self.draggable(list, index);
                self.drag = dragged.map(|(moving, label, songs)| Drag {
                    label,
                    songs,
                    place: Some((list, moving)),
                    at,
                    speeds: Speeds::default(),
                });
                Task::none()
            }
            reorder::Event::Edge { list, speed } => {
                if let Some(drag) = &mut self.drag {
                    match list {
                        ListId::Queue => drag.speeds.queue = speed,
                        ListId::Page(_) => drag.speeds.page = speed,
                    }
                }
                Task::none()
            }
            reorder::Event::Drop { list, slot } => {
                let place = self.drag.take().and_then(|drag| drag.place);
                match place.filter(|(from, _)| *from == list) {
                    Some((ListId::Queue, Moving::Queue(uids))) => {
                        self.send(PlayerCommand::Move {
                            uids: uids.into_iter().collect(),
                            gap: self.queue_gap(slot),
                        });
                        Task::none()
                    }
                    Some((ListId::Page(page), Moving::Songs(songs))) => {
                        self.move_playlist_songs(page, songs, slot)
                    }
                    _ => Task::none(),
                }
            }
            reorder::Event::Insert { slot } => {
                let dragged = self.drag.take_if(|drag| !drag.is_in(ListId::Queue));
                let Some(songs) = dragged.and_then(|drag| drag.songs) else {
                    return Task::none();
                };
                let gap = self.queue_gap(slot);
                self.play_source(songs, false, Placement::At(gap))
            }
        }
    }

    /// The rows of `list` that are being dragged to another place in it.
    pub fn moving_rows(&self, list: ListId) -> Vec<usize> {
        let place = self.drag.as_ref().and_then(|drag| drag.place.as_ref());
        match place {
            Some((from, Moving::Queue(uids))) if *from == list => {
                let items = self.snapshot.queue.items().iter().enumerate();
                items
                    .filter(|(_, item)| uids.contains(&item.uid))
                    .map(|(row, _)| row)
                    .collect()
            }
            Some((from, Moving::Songs(songs))) if *from == list => {
                songs.iter().map(|(row, _)| *row).collect()
            }
            _ => Vec::new(),
        }
    }

    /// What a drag starting on row `index` of `list` moves, its name, and what it would add to a
    /// playlist. Nothing if that row can't move now. From a selected row, that's all of them.
    fn draggable(
        &mut self,
        list: ListId,
        index: usize,
    ) -> Option<(Moving, String, Option<SongSource>)> {
        let target = match list {
            ListId::Queue => Target::QueueRow(self.snapshot.queue.get(index)?.uid),
            ListId::Page(page) => Target::PageSong { page, index },
        };
        let all = self.about_selection(&target);
        let source = |song: &Song| Some(SongSource::Songs(vec![song.clone()]));
        match list {
            ListId::Queue => {
                let queue = &self.snapshot.queue;
                if all {
                    let items = self.selection.items(queue);
                    let uids = items.iter().map(|item| item.uid).collect();
                    let (label, songs) = self.carried_selection();
                    return Some((Moving::Queue(uids), label, songs));
                }
                let item = queue.get(index)?;
                let (label, songs) = match (item.song(), item.waiting()) {
                    (Some(song), _) => (song.title.clone(), source(song)),
                    // An album that isn't here yet moves as a whole.
                    (None, track) => {
                        let album = queue.waiting_album(&track?.album)?;
                        (album.title.clone(), None)
                    }
                };
                Some((Moving::Queue(queue.whole(&[item.uid])), label, songs))
            }
            ListId::Page(page) => {
                let Screen::Playlist(state) = &self.router.page(page)?.screen else {
                    return None;
                };
                if !self.playlist_reorder(page, state)?.enabled {
                    return None;
                }
                if all {
                    let songs = self.selection.songs(page, state.songs());
                    let songs = songs.into_iter().map(|(at, song)| (at, song.id.clone()));
                    let moving = Moving::Songs(songs.collect());
                    let (label, songs) = self.carried_selection();
                    return Some((moving, label, songs));
                }
                let song = state.songs().get(index)?;
                let moving = Moving::Songs(vec![(index, song.id.clone())]);
                Some((moving, song.title.clone(), source(song)))
            }
        }
    }

    /// Whether a playlist page's songs can be dragged: the user's own regular playlist, on a
    /// server that can reorder. `enabled` is false while the last move is being saved.
    fn playlist_reorder(&self, page: PageId, state: &playlist::State) -> Option<reorder::Options> {
        let editable = state
            .detail
            .as_ref()
            .is_some_and(|detail| detail.playlist.editable);
        let supported = self
            .library
            .as_ref()
            .is_some_and(|library| library.capabilities().reorder_playlists);
        let list = ListId::Page(page);
        (editable && supported).then(|| reorder::Options {
            list,
            enabled: !state.moving,
            moving: self.moving_rows(list),
            accepts: false,
        })
    }

    /// Show the move at once, then save it; a failure puts the server's order back.
    fn move_playlist_songs(
        &mut self,
        page: PageId,
        songs: Vec<(usize, SongId)>,
        slot: usize,
    ) -> Task<Message> {
        let Some(library) = self.library.clone() else {
            return Task::none();
        };
        let Some(Screen::Playlist(state)) = self.router.page_mut(page).map(|page| &mut page.screen)
        else {
            return Task::none();
        };
        let Some(detail) = state.detail.as_mut().filter(|_| !state.moving) else {
            return Task::none();
        };
        if !are_there(&detail.songs, &songs) {
            return Task::none();
        }
        let rows: Vec<usize> = songs.iter().map(|(row, _)| *row).collect();
        let moves = reorder::moves(&rows, slot);
        if moves.is_empty() {
            return Task::none();
        }
        for (from, to) in &moves {
            reorder::move_item(&mut detail.songs, *from, *to);
        }
        if self.selection.list() == Some(ListId::Page(page)) {
            // It's what was dragged, so it goes along.
            let first = slot - rows.partition_point(|row| *row < slot);
            let songs = detail.songs.iter().enumerate();
            let moved = songs.skip(first).take(rows.len()).map(Row::of_page);
            let moved: Vec<Row> = moved.collect();
            self.selection.clear();
            self.selection.add(ListId::Page(page), &moved);
        }
        state.moving = true;
        let playlist = detail.playlist.id.clone();
        let id = playlist.clone();
        let turn = self.changing_playlist.clone();
        Task::perform(
            async move {
                let _turn = turn.lock().await;
                source::move_in_playlist(library, id, songs, moves).await
            },
            move |result| {
                Message::Playlist(PlaylistMessage::Moved {
                    page,
                    playlist: playlist.clone(),
                    result,
                })
            },
        )
    }

    // --- Playlists ---

    fn load_playlists(&self) -> Task<Message> {
        let Some(library) = self.library.clone() else {
            return Task::none();
        };
        Task::perform(
            async move { library.playlists().await.map_err(|e| describe(&e)) },
            |result| Message::Playlist(PlaylistMessage::Loaded(result)),
        )
    }

    fn playlist_message(&mut self, message: PlaylistMessage) -> Task<Message> {
        match message {
            PlaylistMessage::Loaded(result) => {
                match result {
                    Ok(playlists) => {
                        self.playlists = Some(playlists);
                        self.playlists_error = None;
                    }
                    Err(error) => self.playlists_error = Some(error),
                }
                Task::none()
            }
            PlaylistMessage::AddTo(source, what) => {
                self.dialog = Some(Dialog::add_to_playlist(source, what));
                // Others may have changed playlists since they were loaded.
                self.load_playlists()
            }
            PlaylistMessage::SaveQueue => {
                let songs: Vec<Song> = self.snapshot.queue.songs().cloned().collect();
                let what = format!(
                    "The queue: {}",
                    crate::format::count(songs.len() as u64, "song", "songs")
                );
                self.playlist_message(PlaylistMessage::AddTo(SongSource::Songs(songs), what))
            }
            PlaylistMessage::New => {
                self.dialog = Some(Dialog::NewPlaylist {
                    name: String::new(),
                    busy: false,
                });
                focus(dialog::NAME_INPUT)
            }
            PlaylistMessage::ConfirmDelete(playlist) => {
                self.dialog = Some(Dialog::Delete {
                    playlist,
                    busy: false,
                });
                Task::none()
            }
            PlaylistMessage::Remove(id, songs) => {
                let Some(library) = self.library.clone() else {
                    return Task::none();
                };
                // Gone from its pages at once, so whatever is removed next goes by the new places.
                for page in self.router.pages_mut() {
                    if let Screen::Playlist(state) = &mut page.screen
                        && state.id == id
                        && let Some(detail) = &mut state.detail
                        && are_there(&detail.songs, &songs)
                    {
                        for (at, _) in songs.iter().rev() {
                            detail.songs.remove(*at);
                        }
                    }
                }
                let turn = self.changing_playlist.clone();
                let playlist = id.clone();
                Task::perform(
                    async move {
                        let _turn = turn.lock().await;
                        source::remove_from_playlist(library, playlist, songs).await
                    },
                    move |result| Message::Playlist(PlaylistMessage::Removed(id.clone(), result)),
                )
            }
            PlaylistMessage::PutBack(removed) => {
                let Some(library) = self.library.clone() else {
                    return Task::none();
                };
                let turn = self.changing_playlist.clone();
                let id = removed.playlist.clone();
                Task::perform(
                    async move {
                        let _turn = turn.lock().await;
                        source::put_back(library, removed).await
                    },
                    move |result| {
                        Message::Playlist(PlaylistMessage::ArePutBack(id.clone(), result))
                    },
                )
            }
            PlaylistMessage::Created { result, open } => match result {
                Ok(playlist) => {
                    self.dialog = None;
                    let text = match playlist.song_count {
                        0 => format!("Created {}", playlist.name),
                        n => format!(
                            "Created {} with {}",
                            playlist.name,
                            crate::format::count(n, "song", "songs")
                        ),
                    };
                    let toast = self.toast(text, false);
                    let page = if open {
                        self.navigate(Route::Playlist(playlist.id))
                    } else {
                        Task::none()
                    };
                    Task::batch([toast, page, self.load_playlists()])
                }
                Err(error) => self.dialog_failed(format!("Couldn't create the playlist: {error}")),
            },
            PlaylistMessage::Added { result, dialog } => match result {
                Ok(added) => {
                    if dialog {
                        self.dialog = None;
                    }
                    let changed = self.playlist_changed(&added.playlist);
                    let undo = (!added.added.is_empty()).then(|| {
                        let undo = Message::Playlist(PlaylistMessage::Undo(added.clone()));
                        ("Undo", undo)
                    });
                    Task::batch([self.push_toast(added.summary(), false, undo), changed])
                }
                Err(error) => {
                    let error = format!("Couldn't add to the playlist: {error}");
                    if dialog {
                        self.dialog_failed(error)
                    } else {
                        self.toast(error, true)
                    }
                }
            },
            PlaylistMessage::Undo(added) => {
                let Some(library) = self.library.clone() else {
                    return Task::none();
                };
                let turn = self.changing_playlist.clone();
                let id = added.playlist.clone();
                Task::perform(
                    async move {
                        let _turn = turn.lock().await;
                        source::undo_add(library, added).await
                    },
                    move |result| Message::Playlist(PlaylistMessage::Removed(id.clone(), result)),
                )
            }
            PlaylistMessage::Rename(playlist) => {
                self.dialog = Some(Dialog::Rename {
                    name: playlist.name.clone(),
                    playlist,
                    busy: false,
                });
                focus(dialog::NAME_INPUT).chain(select_all(dialog::NAME_INPUT))
            }
            PlaylistMessage::Renamed { id, name, result } => match result {
                Ok(()) => {
                    self.dialog = None;
                    self.show_new_name(&id, &name);
                    let toast = self.toast(format!("Renamed to {name}"), false);
                    Task::batch([toast, self.playlist_changed(&id)])
                }
                Err(error) => self.dialog_failed(format!("Couldn't rename the playlist: {error}")),
            },
            PlaylistMessage::Deleted(playlist, result) => match result {
                Ok(()) => {
                    self.dialog = None;
                    let toast = self.toast(format!("Deleted {}", playlist.name), false);
                    let leave =
                        if self.router.current_route() == Some(&Route::Playlist(playlist.id)) {
                            self.navigate(Route::Playlists)
                        } else {
                            Task::none()
                        };
                    Task::batch([toast, leave, self.load_playlists()])
                }
                Err(error) => self.dialog_failed(format!("Couldn't delete the playlist: {error}")),
            },
            PlaylistMessage::Removed(id, result) => {
                let toast = match result {
                    Ok(removed) => {
                        let text = removed.summary();
                        let undo = (!removed.songs.is_empty()).then(|| {
                            let undo = Message::Playlist(PlaylistMessage::PutBack(removed));
                            ("Undo", undo)
                        });
                        self.push_toast(text, false, undo)
                    }
                    Err(error) => {
                        self.toast(format!("Couldn't remove from the playlist: {error}"), true)
                    }
                };
                Task::batch([toast, self.playlist_changed(&id)])
            }
            PlaylistMessage::ArePutBack(id, result) => {
                let toast = match result {
                    Ok(removed) => self.toast(removed.undone(), false),
                    Err(error) => self.toast(format!("Couldn't put the songs back: {error}"), true),
                };
                Task::batch([toast, self.playlist_changed(&id)])
            }
            PlaylistMessage::Moved {
                page,
                playlist,
                result,
            } => {
                if let Some(Screen::Playlist(state)) =
                    self.router.page_mut(page).map(|page| &mut page.screen)
                {
                    state.moving = false;
                }
                match result {
                    // This page already shows the new order; others of the same playlist don't.
                    Ok(()) => self.refresh_playlist(&playlist, Some(page)),
                    Err(error) => {
                        let error = format!("Couldn't change the playlist's order: {error}");
                        let toast = self.toast(error, true);
                        Task::batch([toast, self.playlist_changed(&playlist)])
                    }
                }
            }
        }
    }

    /// Add songs to a playlist, picked in the dialog or dropped in the sidebar.
    fn add_to_playlist(
        &mut self,
        playlist: PlaylistId,
        songs: SongSource,
        dialog: bool,
    ) -> Task<Message> {
        let Some(library) = self.library.clone() else {
            return Task::none();
        };
        let turn = self.changing_playlist.clone();
        Task::perform(
            async move {
                let _turn = turn.lock().await;
                source::add_to_playlist(library, playlist, songs).await
            },
            move |result| Message::Playlist(PlaylistMessage::Added { result, dialog }),
        )
    }

    /// Use a playlist's new name everywhere right away, before the server's list is back.
    fn show_new_name(&mut self, id: &PlaylistId, name: &str) {
        if let Some(playlists) = &mut self.playlists {
            for playlist in playlists.iter_mut().filter(|p| &p.id == id) {
                playlist.name = name.to_owned();
            }
            playlists.sort_by_cached_key(|p| p.name.to_lowercase());
        }
        for page in self.router.pages_mut() {
            if let Screen::Playlist(state) = &mut page.screen
                && &state.id == id
                && let Some(detail) = &mut state.detail
            {
                detail.playlist.name = name.to_owned();
            }
        }
    }

    /// A request from the open dialog failed: let it be tried again.
    fn dialog_failed(&mut self, error: String) -> Task<Message> {
        if let Some(dialog) = &mut self.dialog {
            dialog.set_busy(false);
        }
        self.toast(error, true)
    }

    /// A playlist's songs changed: refresh the list (counts, covers) and its open pages, keeping
    /// what they show until the new songs arrive.
    fn playlist_changed(&mut self, id: &PlaylistId) -> Task<Message> {
        self.refresh_playlist(id, None)
    }

    /// Reload the playlist list and the pages showing playlist `id`, except `except`.
    fn refresh_playlist(&mut self, id: &PlaylistId, except: Option<PageId>) -> Task<Message> {
        let mut tasks = vec![self.load_playlists()];
        let Some(library) = self.library.clone() else {
            return Task::batch(tasks);
        };
        for page in self.router.pages_mut() {
            if let Screen::Playlist(state) = &page.screen
                && &state.id == id
                && Some(page.id) != except
            {
                let (library, id, page) = (library.clone(), id.clone(), page.id);
                tasks.push(Task::perform(
                    async move { library.playlist(&id).await.map_err(|e| describe(&e)) },
                    move |result| Message::Page(page, PageMessage::PlaylistLoaded(result)),
                ));
            }
        }
        Task::batch(tasks)
    }

    fn dialog_event(&mut self, event: dialog::Event) -> Task<Message> {
        let library = self.library.clone();
        let Some(open) = &mut self.dialog else {
            return Task::none();
        };
        match event {
            dialog::Event::Close => {
                self.dialog = None;
                Task::none()
            }
            dialog::Event::Filter(value) => {
                if let Dialog::AddToPlaylist { filter, .. } = open {
                    *filter = value;
                }
                Task::none()
            }
            dialog::Event::Name(value) => {
                if let Dialog::AddToPlaylist { name, .. }
                | Dialog::NewPlaylist { name, .. }
                | Dialog::Rename { name, .. } = open
                {
                    *name = value;
                }
                Task::none()
            }
            dialog::Event::Create => {
                let Some(library) = library else {
                    return Task::none();
                };
                let (name, source, open_page) = match open {
                    Dialog::AddToPlaylist {
                        name, source, busy, ..
                    } if !*busy => (name.trim().to_owned(), Some(source.clone()), false),
                    Dialog::NewPlaylist { name, busy } if !*busy => {
                        (name.trim().to_owned(), None, true)
                    }
                    _ => return Task::none(),
                };
                if name.is_empty() {
                    return Task::none();
                }
                open.set_busy(true);
                Task::perform(
                    source::create_playlist(library, name, source),
                    move |result| {
                        Message::Playlist(PlaylistMessage::Created {
                            result,
                            open: open_page,
                        })
                    },
                )
            }
            dialog::Event::Pick(playlist) => {
                let Dialog::AddToPlaylist { source, busy, .. } = open else {
                    return Task::none();
                };
                if *busy {
                    return Task::none();
                }
                *busy = true;
                let songs = source.clone();
                self.add_to_playlist(playlist, songs, true)
            }
            dialog::Event::Confirm => {
                let (library, playlist) = match (library, &mut *open) {
                    (Some(library), Dialog::Delete { playlist, busy }) if !*busy => {
                        *busy = true;
                        (library, playlist.clone())
                    }
                    (
                        Some(library),
                        Dialog::Rename {
                            playlist,
                            name,
                            busy,
                        },
                    ) if !*busy => {
                        let (id, name) = (playlist.id.clone(), name.trim().to_owned());
                        if name.is_empty() {
                            return Task::none();
                        }
                        if name == playlist.name {
                            self.dialog = None;
                            return Task::none();
                        }
                        *busy = true;
                        return Task::perform(
                            async move {
                                let result = library.rename_playlist(&id, &name).await;
                                (id, name, result.map_err(|e| describe(&e)))
                            },
                            |(id, name, result)| {
                                Message::Playlist(PlaylistMessage::Renamed { id, name, result })
                            },
                        );
                    }
                    (_, Dialog::Download { item, action, busy }) if !*busy => {
                        *busy = true;
                        let (item, action) = (item.clone(), *action);
                        return self.change_download(&item, action);
                    }
                    (_, Dialog::SearchWanted { busy, .. }) if !*busy => {
                        let Some(acquisition) =
                            self.lidarr.as_ref().map(|lidarr| lidarr.provider.clone())
                        else {
                            return Task::none();
                        };
                        *busy = true;
                        return Task::perform(
                            async move {
                                let started = acquisition.search_wanted_now().await;
                                started.map_err(|e| describe(&e))
                            },
                            Message::WantedSearched,
                        );
                    }
                    _ => return Task::none(),
                };
                Task::perform(
                    {
                        let id = playlist.id.clone();
                        async move { library.delete_playlist(&id).await.map_err(|e| describe(&e)) }
                    },
                    move |result| {
                        Message::Playlist(PlaylistMessage::Deleted(playlist.clone(), result))
                    },
                )
            }
        }
    }

    fn enqueue(&mut self, songs: Vec<Song>, placement: Placement, start: usize) -> Task<Message> {
        if songs.is_empty() {
            return Task::none();
        }
        if self.player.is_none() {
            return self.toast(NO_PLAYBACK, true);
        }
        let count = crate::format::count(songs.len() as u64, "song", "songs");
        match placement {
            Placement::Now => {
                self.send(PlayerCommand::PlayNow { songs, start });
                Task::none()
            }
            Placement::Next => {
                self.send(PlayerCommand::PlayNext(songs));
                self.toast(format!("Playing next: {count}"), false)
            }
            Placement::Last => {
                self.send(PlayerCommand::AddLast(songs));
                self.toast(format!("Added {count} to the queue"), false)
            }
            // The message comes once they're there, with what "Undo" takes out again.
            Placement::At(gap) => {
                self.send(PlayerCommand::Insert { songs, gap });
                Task::none()
            }
        }
    }

    /// Its other songs come once the player has found them.
    fn start_radio(&mut self, name: String, seed: Song) -> Task<Message> {
        if self.player.is_none() {
            return self.toast(NO_PLAYBACK, true);
        }
        let seed = Box::new(seed);
        self.send(PlayerCommand::StartRadio { seed, name });
        Task::none()
    }

    fn player_event(&mut self, event: PlayerEvent) -> Task<Message> {
        match event {
            PlayerEvent::Changed(snapshot) => {
                if !Arc::ptr_eq(&self.snapshot.queue, &snapshot.queue) {
                    self.session_dirty = true;
                    self.selection.queue_changed(&snapshot.queue);
                }
                let track_changed = self.snapshot.current().map(|item| item.uid)
                    != snapshot.current().map(|item| item.uid);
                self.position = snapshot.position;
                self.position_at = Instant::now();
                self.duration = snapshot.duration;
                self.snapshot = snapshot;
                let (cover, lyrics, suggestions) = if track_changed {
                    (
                        Task::batch([self.track_cover(), self.refresh_large_cover()]),
                        self.refresh_lyrics(),
                        self.refresh_suggestions(false),
                    )
                } else {
                    (Task::none(), self.sync_lyrics(), Task::none())
                };
                self.update_mpris();
                return Task::batch([cover, lyrics, suggestions, self.update_presence()]);
            }
            PlayerEvent::Position { position, duration } => {
                self.position = position;
                self.position_at = Instant::now();
                if duration.is_some() {
                    self.duration = duration;
                }
                // Seeking only shows here.
                return Task::batch([self.sync_lyrics(), self.update_presence()]);
            }
            PlayerEvent::TrackChanged(_) => {}
            PlayerEvent::AutoDjAdded { .. } => {}
            PlayerEvent::Inserted(uids) => {
                let count = crate::format::count(uids.len() as u64, "song", "songs");
                let undo = ("Undo", Message::TakeOut(uids));
                return self.push_toast(format!("Added {count} to the queue"), false, Some(undo));
            }
            PlayerEvent::RadioReady { name, count: 0 } => {
                return self.toast(format!("Found no songs like {name} in your library"), true);
            }
            PlayerEvent::RadioReady { name, count } => {
                let count = crate::format::count(count as u64, "song", "songs");
                return self.toast(format!("{name} radio: added {count}"), false);
            }
            // The settings show how far it is.
            PlayerEvent::Measured => {}
            PlayerEvent::LibraryMeasured(result) => {
                return match result {
                    Ok(()) => self.toast("Your whole library is measured", false),
                    Err(error) => self.toast(error, true),
                };
            }
            PlayerEvent::Error(error) => return self.toast(error, true),
        }
        Task::none()
    }

    /// Load the current track's cover for MPRIS (it's shown in the player bar anyway).
    fn track_cover(&mut self) -> Task<Message> {
        self.mpris_cover = self
            .snapshot
            .current_song()
            .and_then(|song| song.cover_art.as_ref())
            .map(|id| ImageKey::cover(id, images::THUMB));
        match self.mpris_cover.clone() {
            Some(key) => self.load_image(key),
            None => Task::none(),
        }
    }

    /// Show what's playing on Discord, if that's turned on.
    fn update_presence(&mut self) -> Task<Message> {
        let album = self
            .presence
            .update(&self.snapshot, self.position, self.duration);
        match (album, self.library.clone()) {
            (Some(album), Some(library)) => {
                Task::perform(presence::look_up(library, album), Message::Presence)
            }
            _ => Task::none(),
        }
    }

    fn update_mpris(&mut self) {
        let Some(mpris) = &mut self.mpris else {
            return;
        };
        let cover = self
            .mpris_cover
            .as_ref()
            .and_then(|key| self.images.disk_path(key));
        mpris.update(&self.snapshot, self.position, cover.as_deref());
    }

    fn media_key(&mut self, event: MediaControlEvent) -> Task<Message> {
        let command = match event {
            MediaControlEvent::Play => PlayerCommand::Play,
            MediaControlEvent::Pause => PlayerCommand::Pause,
            MediaControlEvent::Toggle => PlayerCommand::TogglePause,
            MediaControlEvent::Next => PlayerCommand::Next,
            MediaControlEvent::Previous => PlayerCommand::Previous,
            MediaControlEvent::Stop => PlayerCommand::Stop,
            MediaControlEvent::Seek(direction) => {
                self.seek_by(direction, MEDIA_KEY_SEEK);
                return Task::none();
            }
            MediaControlEvent::SeekBy(direction, amount) => {
                self.seek_by(direction, amount);
                return Task::none();
            }
            MediaControlEvent::SetPosition(MediaPosition(position)) => {
                self.seek_to(position);
                return Task::none();
            }
            MediaControlEvent::SetVolume(volume) => {
                self.set_volume(volume as f32);
                return Task::none();
            }
            MediaControlEvent::SetShuffle(on) => PlayerCommand::SetShuffle(on),
            MediaControlEvent::Raise => return window::latest().and_then(window::gain_focus),
            MediaControlEvent::Quit => return window::latest().and_then(window::close),
            _ => return Task::none(),
        };
        self.send(command);
        Task::none()
    }

    /// Not from the slider, which says when to save it.
    fn set_volume(&mut self, volume: f32) {
        let volume = volume.clamp(0.0, 1.0);
        self.settings.playback.volume = volume;
        self.volume_dirty = true;
        self.send(PlayerCommand::SetVolume(volume));
    }

    /// One step up or down with the keyboard.
    fn step_volume(&mut self, up: bool) {
        self.set_volume(volume_step(self.settings.playback.volume, up));
        if up && self.snapshot.muted {
            self.send(PlayerCommand::SetMuted(false));
        }
    }

    fn seek_by(&mut self, direction: SeekDirection, amount: Duration) {
        let target = match direction {
            SeekDirection::Forward => self.position + amount,
            SeekDirection::Backward => self.position.saturating_sub(amount),
        };
        self.seek_to(target);
    }

    // --- Persistence ---

    fn session(&self) -> Option<Session> {
        self.player.as_ref()?;
        Some(Session {
            server: self.server_key(),
            queue: (*self.snapshot.queue).clone(),
            position_ms: self.position.as_millis() as u64,
        })
    }

    /// Save the queue when it changed, or the position when it moved noticeably.
    fn save_session(&mut self, force: bool) -> Task<Message> {
        let moved = self.position.abs_diff(self.saved_position) >= SAVE_INTERVAL
            && self.snapshot.status == PlaybackStatus::Playing;
        if !(force || self.session_dirty || moved) {
            return Task::none();
        }
        let (Some(session), Some(paths)) = (self.session(), &self.paths) else {
            return Task::none();
        };
        self.session_dirty = false;
        self.saved_position = self.position;
        Task::perform(persist::save(paths.queue.clone(), session), Message::Saved)
    }

    fn save_levels(&mut self) -> Task<Message> {
        self.levels_saved = Instant::now();
        let (Some(levels), Some(paths)) = (self.levels.take_unsaved(), &self.paths) else {
            return Task::none();
        };
        let (path, server) = (paths.loudness.clone(), self.levels_server.clone());
        let save = tokio::task::spawn_blocking(move || persist::save_levels(&path, server, levels));
        Task::perform(save, |done| {
            Message::Saved(done.unwrap_or_else(|error| Err(error.to_string())))
        })
    }

    /// Before the levels or the whole app are gone.
    fn save_levels_now(&self) {
        if let Some(levels) = self.levels.take_unsaved()
            && let Some(paths) = &self.paths
            && let Err(error) =
                persist::save_levels(&paths.loudness, self.levels_server.clone(), levels)
        {
            tracing::warn!(%error, "couldn't save how loud songs are");
        }
    }

    // --- Images ---

    /// Close the enlarged picture, letting go of its full-size copy.
    fn close_viewer(&mut self) {
        if let Some(viewer) = self.viewer.take() {
            self.images.forget(viewer.full());
        }
    }

    fn load_image(&mut self, key: ImageKey) -> Task<Message> {
        let url = match &key.source {
            ImageSource::Cover(id) => match &self.library {
                Some(library) => match library.cover_art_url(id, Some(key.size)) {
                    Ok(url) => url,
                    Err(_) => return Task::none(),
                },
                None => return Task::none(),
            },
            ImageSource::Url(url) => match url::Url::parse(url) {
                Ok(url) => url,
                Err(_) => return Task::none(),
            },
        };
        let Some(loader) = self.images.request(&key) else {
            return Task::none();
        };
        Task::perform(loader.load(key.clone(), url), move |result| {
            Message::ImageLoaded(key.clone(), result)
        })
    }

    // --- Keyboard and toasts ---

    fn keyboard(&mut self, event: keyboard::Event) -> Task<Message> {
        use keyboard::key::Named;
        let keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat,
            ..
        } = event
        else {
            return Task::none();
        };
        match key.as_ref() {
            keyboard::Key::Named(Named::Escape) if self.drag.is_some() => self.drag = None,
            keyboard::Key::Named(Named::Escape) if self.menu.is_some() => self.menu = None,
            keyboard::Key::Named(Named::Escape) if self.viewer.is_some() => self.close_viewer(),
            keyboard::Key::Named(Named::Escape) if self.dialog.is_some() => self.dialog = None,
            keyboard::Key::Named(Named::Escape) if self.now_playing.open => {
                return self.close_now_playing();
            }
            keyboard::Key::Named(Named::Escape) => self.selection.clear(),
            // Either case, as Caps Lock may be on.
            keyboard::Key::Character("a" | "A") if modifiers.command() => {
                return self.select_all();
            }
            keyboard::Key::Named(Named::F11) => {
                return self.now_playing_event(now_playing::Event::WholeScreen);
            }
            keyboard::Key::Named(Named::ArrowUp) if modifiers.command() => self.step_volume(true),
            keyboard::Key::Named(Named::ArrowDown) if modifiers.command() => {
                self.step_volume(false);
            }
            keyboard::Key::Character("m" | "M") if modifiers.is_empty() && !repeat => {
                self.send(PlayerCommand::SetMuted(!self.snapshot.muted));
            }
            keyboard::Key::Character("f" | "F") if modifiers.is_empty() && !repeat => {
                return self.now_playing_event(if self.now_playing.open {
                    now_playing::Event::Close
                } else {
                    now_playing::Event::Open
                });
            }
            keyboard::Key::Named(Named::Space) if modifiers.is_empty() => {
                self.send(PlayerCommand::TogglePause);
            }
            keyboard::Key::Named(Named::ArrowRight) if modifiers.control() => {
                self.send(PlayerCommand::Next);
            }
            keyboard::Key::Named(Named::ArrowLeft) if modifiers.control() => {
                self.send(PlayerCommand::Previous);
            }
            keyboard::Key::Named(Named::ArrowLeft) if modifiers.alt() => {
                return self.update(Message::Back);
            }
            keyboard::Key::Named(Named::ArrowRight) if modifiers.alt() => {
                return self.update(Message::Forward);
            }
            keyboard::Key::Character("k") if modifiers.command() => return self.focus_search(),
            keyboard::Key::Character("/") if modifiers.is_empty() => return self.focus_search(),
            _ => {}
        }
        Task::none()
    }

    fn focus_search(&mut self) -> Task<Message> {
        Task::batch([self.close_now_playing(), focus(SEARCH_INPUT)])
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) -> Task<Message> {
        self.push_toast(text.into(), error, None)
    }

    /// A [`Self::toast`], with a button if there's an `action`.
    fn push_toast(
        &mut self,
        text: String,
        error: bool,
        action: Option<(&'static str, Message)>,
    ) -> Task<Message> {
        let timeout = if action.is_some() {
            TOAST_ACTION_TIMEOUT
        } else {
            TOAST_TIMEOUT
        };
        if error {
            tracing::warn!("{text}");
        }
        self.next_toast += 1;
        let id = self.next_toast;
        self.toasts.push(Toast {
            id,
            text,
            error,
            action,
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
        Task::perform(tokio::time::sleep(timeout), move |()| {
            Message::DismissToast(id)
        })
    }
}

/// The distinct album titles in a batch of history, sorted.
fn album_titles<'a>(titles: impl Iterator<Item = &'a Option<String>>) -> Vec<&'a str> {
    titles
        .filter_map(|title| title.as_deref())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn import_summary(imported: &[&ImportedItem]) -> String {
    match album_titles(imported.iter().map(|item| &item.album_title)).as_slice() {
        [] => "New music was imported".to_owned(),
        [one] => format!("Imported “{one}”"),
        [first, rest @ ..] => format!("Imported “{first}” and {} more", rest.len()),
    }
}

/// What to say about downloads that just failed. Nothing about ones someone blocked by hand,
/// such as with "Block this release and search again".
fn failure_summary(failed: &[FailedItem]) -> Option<String> {
    let failed: Vec<&FailedItem> = failed.iter().filter(|item| !item.by_user).collect();
    let newest = failed.first()?;
    let summary = match album_titles(failed.iter().map(|item| &item.album_title)).as_slice() {
        [] => "A download failed".to_owned(),
        [one] => format!("“{one}” failed to download"),
        [first, rest @ ..] => {
            return Some(format!(
                "“{first}” and {} more failed to download",
                rest.len()
            ));
        }
    };
    Some(match &newest.message {
        Some(message) => format!("{summary}: {message}"),
        None => summary,
    })
}

/// Media keys are a nicety: where the system has none to offer, carry on quietly.
fn start_media_keys(window: Option<isize>) -> Option<Mpris> {
    Mpris::start(window)
        .inspect_err(|error| tracing::warn!(%error, "media keys unavailable"))
        .ok()
}

/// The next of [`VOLUME_STEPS`] above or below `volume`.
fn volume_step(volume: f32, up: bool) -> f32 {
    // So that one it's already on isn't its own neighbour.
    const CLOSE: f32 = 0.05;
    let step = volume * VOLUME_STEPS;
    let next = if up {
        (step + CLOSE).floor() + 1.0
    } else {
        (step - CLOSE).ceil() - 1.0
    };
    (next / VOLUME_STEPS).clamp(0.0, 1.0)
}

fn window_mode(whole_screen: bool) -> window::Mode {
    if whole_screen {
        window::Mode::Fullscreen
    } else {
        window::Mode::Windowed
    }
}

fn scroll_to_top() -> Task<Message> {
    scroll_to(MAIN_SCROLL, AbsoluteOffset { x: 0.0, y: 0.0 })
}

/// The songs a page lists, in order (for Play / Shuffle / Add to queue).
fn page_songs(screen: &Screen) -> Vec<Song> {
    page_song_list(screen).to_vec()
}

fn page_song_list(screen: &Screen) -> &[Song] {
    match screen {
        Screen::Album(state) => state.songs(),
        Screen::Artist(state) => &state.top_songs,
        Screen::Songs(state) => &state.songs,
        Screen::Favorites(state) => state.songs(),
        Screen::Playlist(state) => state.songs(),
        Screen::Search(state) => state
            .results
            .as_ref()
            .map_or(&[], |results| results.songs.as_slice()),
        _ => &[],
    }
}

/// The songs a page shows, where that isn't all it lists.
fn songs_shown(screen: &Screen) -> &[Song] {
    let songs = page_song_list(screen);
    match screen {
        Screen::Search(_) => &songs[..songs.len().min(search::SONGS_SHOWN)],
        _ => songs,
    }
}

/// Whether these songs are in these places of a list.
fn are_there(list: &[Song], songs: &[(usize, SongId)]) -> bool {
    songs
        .iter()
        .all(|(at, id)| list.get(*at).map(|song| &song.id) == Some(id))
}

/// "Remove from this playlist" for the songs in `rows` (from top to bottom) of a playlist page
/// the user may change.
fn playlist_removal(screen: &Screen, rows: &[usize]) -> Option<Message> {
    let Screen::Playlist(state) = screen else {
        return None;
    };
    let detail = state.detail.as_ref()?;
    if !detail.playlist.editable || rows.is_empty() {
        return None;
    }
    let songs = rows
        .iter()
        .map(|row| Some((*row, detail.songs.get(*row)?.id.clone())))
        .collect::<Option<Vec<_>>>()?;
    let remove = PlaylistMessage::Remove(detail.playlist.id.clone(), songs);
    Some(Message::Playlist(remove))
}

/// A part of the wanted albums, and the upcoming ones along with the first.
async fn list_wanted(
    acquisition: Arc<dyn AcquisitionProvider>,
    range: wanted::Range,
) -> Result<wanted::Listed, String> {
    let (offset, limit) = (range.offset as u32, range.limit as u32);
    let upcoming = async {
        match offset {
            0 => acquisition.upcoming().await.map(Some),
            _ => Ok(None),
        }
    };
    let (wanted, upcoming) = futures::try_join!(acquisition.wanted(offset, limit), upcoming)
        .map_err(|e| describe(&e))?;
    Ok(wanted::Listed { wanted, upcoming })
}

/// Add the provider's discography when it tracks the artist.
async fn with_discography(
    acquisition: Arc<dyn AcquisitionProvider>,
    artist: Option<RemoteArtist>,
) -> Result<RemoteData, String> {
    let discography = match &artist {
        Some(artist) if artist.tracked.is_some() => acquisition
            .discography(&artist.mbid)
            .await
            .map_err(|e| describe(&e))?,
        _ => Vec::new(),
    };
    Ok(RemoteData {
        artist,
        discography,
    })
}

/// Similar artists for an artist page.
fn similar_for_page(
    similarity: Arc<dyn SimilarityProvider>,
    mbid: Mbid,
    page: PageId,
) -> Task<Message> {
    Task::perform(
        async move {
            similarity
                .similar_artists(&mbid, SIMILAR_ARTISTS)
                .await
                .map_err(|e| describe(&e))
        },
        move |result| Message::Page(page, PageMessage::SimilarLoaded(result)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_keys_go_from_step_to_step() {
        let mut volume = 0.0;
        for step in 1..=20 {
            volume = volume_step(volume, true);
            assert!(
                (volume - step as f32 * 0.05).abs() < 1e-5,
                "{step}: {volume}"
            );
        }
        assert_eq!(volume_step(volume, true), 1.0);
        for step in (0..20).rev() {
            volume = volume_step(volume, false);
            assert!(
                (volume - step as f32 * 0.05).abs() < 1e-5,
                "{step}: {volume}"
            );
        }
        assert_eq!(volume_step(volume, false), 0.0);
        // From between two steps, to the nearest in that direction.
        assert_eq!(volume_step(0.47, true), 0.5);
        assert_eq!(volume_step(0.47, false), 0.45);
    }

    fn playlist_page(editable: bool) -> Screen {
        let library = music_core::memory::MemoryLibrary::generate(1, 1, 3, &["Rock"]);
        let id = PlaylistId::from("p1");
        let mut state = playlist::State::new(id.clone());
        state.detail = Some(PlaylistDetail {
            playlist: Playlist {
                id,
                name: "Mix".into(),
                comment: None,
                owner: Some("alice".into()),
                public: false,
                song_count: 3,
                duration: None,
                cover_art: None,
                editable,
            },
            songs: library.songs,
        });
        Screen::Playlist(state)
    }

    #[test]
    fn failures_are_summed_up_without_the_ones_blocked_by_hand() {
        let failed = |album: &str, message: &str, by_user| FailedItem {
            id: album.into(),
            artist_name: None,
            artist_mbid: None,
            album_title: Some(album.into()),
            album_mbid: None,
            date: "2026-01-01T00:00:00Z".into(),
            message: Some(message.into()),
            by_user,
        };
        let one = failed("One", "Encrypted", false);
        let two = failed("Two", "Out of retention", false);
        let blocked = failed("Mine", "Manually marked as failed", true);
        assert_eq!(failure_summary(std::slice::from_ref(&blocked)), None);
        assert_eq!(
            failure_summary(&[blocked, one.clone()]).as_deref(),
            Some("“One” failed to download: Encrypted")
        );
        assert_eq!(
            failure_summary(&[two, one]).as_deref(),
            Some("“One” and 1 more failed to download")
        );
    }

    #[test]
    fn only_editable_playlists_offer_removal() {
        match playlist_removal(&playlist_page(true), &[0, 2]) {
            Some(Message::Playlist(PlaylistMessage::Remove(id, songs))) => {
                assert_eq!(id.as_str(), "p1");
                let songs: Vec<(usize, &str)> =
                    songs.iter().map(|(at, id)| (*at, id.as_str())).collect();
                assert_eq!(songs, [(0, "so1.1.1"), (2, "so1.1.3")]);
            }
            other => panic!("expected a removal, got {other:?}"),
        }
        assert!(playlist_removal(&playlist_page(false), &[2]).is_none());
        assert!(
            playlist_removal(&playlist_page(true), &[2, 3]).is_none(),
            "past the end"
        );
        assert!(playlist_removal(&playlist_page(true), &[]).is_none());
        assert!(playlist_removal(&Screen::Settings, &[0]).is_none());
    }
}
