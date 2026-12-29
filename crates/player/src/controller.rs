//! The player actor: owns the queue and the audio engine, takes commands, publishes state.
//!
//! The UI never touches the engine directly. It sends [`PlayerCommand`]s through a
//! [`PlayerHandle`] and renders the latest [`PlayerSnapshot`]; frequent position updates come
//! as separate [`PlayerEvent::Position`] events so the whole snapshot isn't rebuilt 4×/second.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use audio_engine::{EngineEvent, LoudnessMeter, PlaybackEngine, Transition};
use music_core::{
    AlbumId, LibraryProvider, Mbid, MediaSource, SimilarityProvider, Song, SongId, StreamOptions,
};
use tokio::sync::{broadcast, mpsc, watch};

use crate::auto_dj::{self, AutoDjOutcome, AutoDjRequest, AutoDjSettings, LibraryArtistIndex};
use crate::levels::LevelStore;
use crate::measure::{self, Measured, Measurer, Wanted};
use crate::queue::{
    Gap, Origin, Queue, QueueItem, Repeat, Taken, WaitingAlbum, WaitingTrack, When,
};
use crate::scrobble::ScrobbleTracker;
use crate::transition::{self, Crossfade};

/// Pressing "previous" this far into a track restarts it instead.
const RESTART_THRESHOLD: Duration = Duration::from_secs(3);
/// How long the library artist index (for Auto DJ's similar-artist tier) stays fresh.
const ARTIST_INDEX_TTL: Duration = Duration::from_secs(60 * 60);
/// How long a song may wait to be measured before it plays. Usually that's enough on a home
/// network.
const LEVEL_WAIT: Duration = Duration::from_millis(500);
/// How many upcoming songs are measured ahead of time.
const MEASURE_AHEAD: usize = 5;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum PlaybackStatus {
    #[default]
    Stopped,
    Playing,
    Paused,
}

/// When to stop the music for the night.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepTimer {
    After(Duration),
    /// When the song that's playing by then ends.
    EndOfSong,
}

/// A running [`SleepTimer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sleep {
    At(Instant),
    EndOfSong,
}

/// Everything the UI needs to draw the player, except the live position.
#[derive(Debug, Clone, Default)]
pub struct PlayerSnapshot {
    pub queue: Arc<Queue>,
    pub status: PlaybackStatus,
    pub position: Duration,
    pub duration: Option<Duration>,
    pub volume: f32,
    pub muted: bool,
    pub buffering: bool,
    pub auto_dj: AutoDjSettings,
    pub sleep: Option<Sleep>,
    /// Nothing starts by itself: the queue is from the last session and nothing has been played
    /// since, or the sleep timer ended the music.
    pub quiet: bool,
}

impl PlayerSnapshot {
    pub fn current(&self) -> Option<&QueueItem> {
        self.queue.current()
    }

    pub fn current_song(&self) -> Option<&Song> {
        self.queue.current_song()
    }

    /// Whether an arriving album waits for the user to press play, even one that's meant to
    /// play as soon as it's ready.
    pub fn holds_arrivals(&self) -> bool {
        holds_arrivals(self.status, self.quiet)
    }
}

fn holds_arrivals(status: PlaybackStatus, quiet: bool) -> bool {
    match status {
        PlaybackStatus::Paused => true,
        PlaybackStatus::Stopped => quiet,
        PlaybackStatus::Playing => false,
    }
}

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    /// State changed (anything but the position).
    Changed(Arc<PlayerSnapshot>),
    Position {
        position: Duration,
        duration: Option<Duration>,
    },
    /// A different item became current (for scrobbling displays, MPRIS, notifications).
    TrackChanged(Option<Box<QueueItem>>),
    /// Auto DJ added this many songs.
    AutoDjAdded {
        count: usize,
    },
    /// The songs for a radio are in the queue, or there were none.
    RadioReady {
        name: String,
        count: usize,
    },
    /// The songs of a [`PlayerCommand::Insert`] are in the queue, as these items.
    Inserted(Vec<u64>),
    /// The [`LevelStore`] has something new.
    Measured,
    /// Measuring the whole library ended by itself; the error is a message for people.
    LibraryMeasured(Result<(), String>),
    Error(String),
}

#[derive(Clone)]
pub enum PlayerCommand {
    /// Replace the queue and play `start`.
    PlayNow {
        songs: Vec<Song>,
        start: usize,
    },
    /// Replace the queue with `seed` and songs that go well with it. If it's playing already, it
    /// goes on where it is.
    StartRadio {
        seed: Box<Song>,
        /// What the radio is of, for [`PlayerEvent::RadioReady`].
        name: String,
    },
    PlayNext(Vec<Song>),
    AddLast(Vec<Song>),
    /// Put songs somewhere in the queue; [`PlayerEvent::Inserted`] follows.
    Insert {
        songs: Vec<Song>,
        gap: Gap,
    },
    /// Queue an album that isn't in the library yet, or change when a waiting one plays.
    Wait(WaitingAlbum),
    /// Show a waiting album's tracks, once they're known.
    WaitingTracks {
        album: Mbid,
        tracks: Vec<WaitingTrack>,
    },
    /// A waiting album is in the library now. Ignored if it's no longer waited for.
    Arrived {
        album: Mbid,
        songs: Vec<Song>,
    },
    Remove(Vec<u64>),
    /// Put items back that were just removed.
    PutBack(Box<Taken>),
    /// Move items into a gap, together.
    Move {
        uids: Vec<u64>,
        gap: Gap,
    },
    Clear,
    ClearAutoDj,
    JumpTo(u64),
    TogglePause,
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    Seek(Duration),
    SetVolume(f32),
    SetMuted(bool),
    SetRepeat(Repeat),
    SetShuffle(bool),
    /// Play every song (or album) equally loud.
    SetEvenVolume(bool),
    /// Start or stop measuring how loud every song in the library is, for even volume.
    MeasureLibrary(bool),
    /// How songs fade into each other; `None` plays them one after the other.
    SetCrossfade(Option<Crossfade>),
    SetStreamOptions(StreamOptions),
    SetAutoDj(AutoDjSettings),
    SetScrobbling(bool),
    /// Pause the music later. `None` turns it off again.
    SetSleep(Option<SleepTimer>),
    /// Switch to another library (settings changed). Stops playback and clears the queue.
    SetLibrary {
        library: Arc<dyn LibraryProvider>,
        levels: LevelStore,
    },
    SetSimilarity(Option<Arc<dyn SimilarityProvider>>),
    /// Restore a saved queue, paused at `position`.
    Restore {
        queue: Queue,
        position: Duration,
    },
}

impl std::fmt::Debug for PlayerCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PlayNow { songs, start } => write!(f, "PlayNow({} songs, {start})", songs.len()),
            Self::StartRadio { seed, .. } => write!(f, "StartRadio({})", seed.id),
            Self::PlayNext(s) => write!(f, "PlayNext({})", s.len()),
            Self::AddLast(s) => write!(f, "AddLast({})", s.len()),
            Self::Insert { songs, gap } => write!(f, "Insert({}, {gap:?})", songs.len()),
            Self::Wait(album) => write!(f, "Wait({}, {:?})", album.mbid, album.when),
            Self::WaitingTracks { album, tracks } => {
                write!(f, "WaitingTracks({album}, {})", tracks.len())
            }
            Self::Arrived { album, songs } => write!(f, "Arrived({album}, {})", songs.len()),
            Self::SetLibrary { library, .. } => write!(f, "SetLibrary({})", library.name()),
            Self::SetSimilarity(s) => {
                write!(
                    f,
                    "SetSimilarity({:?})",
                    s.as_ref().map(|s| s.name().to_owned())
                )
            }
            Self::Restore { queue, position } => {
                write!(f, "Restore({} items, {position:?})", queue.len())
            }
            other => write!(f, "{}", command_name(other)),
        }
    }
}

fn command_name(command: &PlayerCommand) -> &'static str {
    match command {
        PlayerCommand::Remove(_) => "Remove",
        PlayerCommand::PutBack(_) => "PutBack",
        PlayerCommand::Move { .. } => "Move",
        PlayerCommand::Clear => "Clear",
        PlayerCommand::ClearAutoDj => "ClearAutoDj",
        PlayerCommand::JumpTo(_) => "JumpTo",
        PlayerCommand::TogglePause => "TogglePause",
        PlayerCommand::Play => "Play",
        PlayerCommand::Pause => "Pause",
        PlayerCommand::Stop => "Stop",
        PlayerCommand::Next => "Next",
        PlayerCommand::Previous => "Previous",
        PlayerCommand::Seek(_) => "Seek",
        PlayerCommand::SetVolume(_) => "SetVolume",
        PlayerCommand::SetMuted(_) => "SetMuted",
        PlayerCommand::SetRepeat(_) => "SetRepeat",
        PlayerCommand::SetShuffle(_) => "SetShuffle",
        PlayerCommand::SetEvenVolume(_) => "SetEvenVolume",
        PlayerCommand::MeasureLibrary(_) => "MeasureLibrary",
        PlayerCommand::SetCrossfade(_) => "SetCrossfade",
        PlayerCommand::SetStreamOptions(_) => "SetStreamOptions",
        PlayerCommand::SetAutoDj(_) => "SetAutoDj",
        PlayerCommand::SetScrobbling(_) => "SetScrobbling",
        PlayerCommand::SetSleep(_) => "SetSleep",
        _ => "Command",
    }
}

#[derive(Debug, Clone)]
pub struct PlayerConfig {
    pub stream: StreamOptions,
    pub volume: f32,
    pub even_volume: bool,
    /// What was measured of this library before.
    pub levels: LevelStore,
    pub crossfade: Option<Crossfade>,
    pub scrobble: bool,
    pub auto_dj: AutoDjSettings,
}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            stream: StreamOptions::default(),
            volume: 1.0,
            even_volume: false,
            levels: LevelStore::default(),
            crossfade: None,
            scrobble: true,
            auto_dj: AutoDjSettings::default(),
        }
    }
}

/// Cheap to clone; talks to the controller task.
#[derive(Clone)]
pub struct PlayerHandle {
    commands: mpsc::UnboundedSender<PlayerCommand>,
    events: broadcast::Sender<PlayerEvent>,
    snapshot: watch::Receiver<Arc<PlayerSnapshot>>,
}

impl PlayerHandle {
    /// Send a command. Silently dropped if the controller has stopped.
    pub fn send(&self, command: PlayerCommand) {
        let _ = self.commands.send(command);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PlayerEvent> {
        self.events.subscribe()
    }

    pub fn snapshot(&self) -> Arc<PlayerSnapshot> {
        self.snapshot.borrow().clone()
    }

    /// Resolves whenever the snapshot changes.
    pub fn watch(&self) -> watch::Receiver<Arc<PlayerSnapshot>> {
        self.snapshot.clone()
    }
}

/// Start the controller on the current tokio runtime.
pub fn spawn(
    engine: Arc<dyn PlaybackEngine>,
    meter: Arc<dyn LoudnessMeter>,
    library: Arc<dyn LibraryProvider>,
    similarity: Option<Arc<dyn SimilarityProvider>>,
    config: PlayerConfig,
) -> PlayerHandle {
    let (command_tx, command_rx) = mpsc::unbounded_channel();
    let (event_tx, _) = broadcast::channel(256);
    let initial = Arc::new(PlayerSnapshot {
        volume: config.volume,
        auto_dj: config.auto_dj.clone(),
        ..PlayerSnapshot::default()
    });
    let (snapshot_tx, snapshot_rx) = watch::channel(initial);

    if let Err(error) = engine.set_volume(config.volume) {
        tracing::warn!(%error, "could not set initial volume");
    }

    let (picked_tx, picked_rx) = mpsc::unbounded_channel();
    let (measured_tx, measured_rx) = mpsc::unbounded_channel();
    let mut controller = Controller {
        engine_events: engine.events(),
        engine,
        library,
        similarity,
        queue: Queue::new(),
        queue_arc: Arc::new(Queue::new()),
        status: PlaybackStatus::Stopped,
        position: Duration::ZERO,
        duration: None,
        volume: config.volume,
        muted: false,
        buffering: false,
        loaded: None,
        preloaded: None,
        held: None,
        level_due: false,
        ran_out: false,
        sleep: None,
        quiet: false,
        stream: config.stream,
        even_volume: config.even_volume,
        meter,
        levels: config.levels,
        measurer: None,
        measured_tx,
        crossfade: config.crossfade,
        scrobble_enabled: config.scrobble,
        scrobble: ScrobbleTracker::default(),
        auto_dj: config.auto_dj,
        picked_tx,
        picking: None,
        pickings: 0,
        auto_dj_last_attempt: None,
        artist_index: None,
        history: VecDeque::new(),
        events: event_tx.clone(),
        snapshot: snapshot_tx,
    };
    controller.restart_measurer();
    tokio::spawn(controller.run(command_rx, picked_rx, measured_rx));

    PlayerHandle {
        commands: command_tx,
        events: event_tx,
        snapshot: snapshot_rx,
    }
}

/// Songs being looked for, by Auto DJ or for a radio.
struct Picking {
    id: u64,
    /// The radio's name, if it's for one.
    radio: Option<String>,
}

/// What came of a [`Picking`].
struct Picked {
    id: u64,
    /// The queue item the songs should go with.
    seed: u64,
    outcome: AutoDjOutcome,
    /// The library artist index, if this run had to build it.
    built_index: Option<Arc<LibraryArtistIndex>>,
}

/// How loud to play a song.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Level {
    /// Even volume is off.
    AsIs,
    /// Play it like most other songs.
    Unmeasured,
    Known(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Preloaded {
    uid: u64,
    transition: Transition,
    level: Level,
}

/// The current song isn't in the engine yet, because it's still being measured.
struct Held {
    /// Play it now, measured or not. `None` while paused: then there's no hurry.
    until: Option<Instant>,
}

struct Controller {
    engine: Arc<dyn PlaybackEngine>,
    engine_events: flume::Receiver<EngineEvent>,
    library: Arc<dyn LibraryProvider>,
    similarity: Option<Arc<dyn SimilarityProvider>>,

    queue: Queue,
    /// Shared copy of `queue` for snapshots, refreshed after each queue change.
    queue_arc: Arc<Queue>,
    status: PlaybackStatus,
    position: Duration,
    duration: Option<Duration>,
    volume: f32,
    muted: bool,
    buffering: bool,
    /// Queue item the engine has as its current source, or will as soon as it's no longer `held`.
    loaded: Option<u64>,
    /// Queue item the engine has preloaded as its next source, and how it gets there.
    preloaded: Option<Preloaded>,
    held: Option<Held>,
    /// Even volume was turned on during a song that isn't measured yet: level it once it is.
    level_due: bool,
    /// Playback reached the end with only waiting albums left: go on when one arrives.
    ran_out: bool,
    sleep: Option<Sleep>,
    /// The queue is from the last session and nothing has been played since, or the sleep timer
    /// ended the music: an arriving album mustn't start making sound by itself.
    quiet: bool,
    stream: StreamOptions,
    crossfade: Option<Crossfade>,

    even_volume: bool,
    meter: Arc<dyn LoudnessMeter>,
    levels: LevelStore,
    /// Only with even volume on.
    measurer: Option<Measurer>,
    measured_tx: mpsc::UnboundedSender<Measured>,

    scrobble_enabled: bool,
    scrobble: ScrobbleTracker,

    auto_dj: AutoDjSettings,
    picked_tx: mpsc::UnboundedSender<Picked>,
    picking: Option<Picking>,
    /// Counts them, to tell their results apart.
    pickings: u64,
    /// (seed uid, remaining) of the last Auto DJ run, so one situation triggers once.
    auto_dj_last_attempt: Option<(u64, usize)>,
    artist_index: Option<(Instant, Arc<LibraryArtistIndex>)>,
    /// Recently played song IDs, newest last.
    history: VecDeque<SongId>,

    events: broadcast::Sender<PlayerEvent>,
    snapshot: watch::Sender<Arc<PlayerSnapshot>>,
}

impl Controller {
    async fn run(
        mut self,
        mut commands: mpsc::UnboundedReceiver<PlayerCommand>,
        mut picked: mpsc::UnboundedReceiver<Picked>,
        mut measured: mpsc::UnboundedReceiver<Measured>,
    ) {
        let engine_events = self.engine_events.clone();
        loop {
            let held_until = self.held.as_ref().and_then(|held| held.until);
            let sleep_at = match self.sleep {
                Some(Sleep::At(at)) => Some(at),
                Some(Sleep::EndOfSong) | None => None,
            };
            tokio::select! {
                command = commands.recv() => match command {
                    Some(command) => {
                        tracing::debug!(?command, "player command");
                        self.handle(command);
                    }
                    None => break,
                },
                event = engine_events.recv_async() => match event {
                    Ok(event) => self.on_engine(event),
                    Err(_) => break,
                },
                Some(picked) = picked.recv() => self.on_picked(picked),
                Some(measured) = measured.recv() => self.on_measured(measured),
                () = tokio::time::sleep_until(held_until.unwrap_or_else(Instant::now).into()),
                    if held_until.is_some() => self.release(),
                () = tokio::time::sleep_until(sleep_at.unwrap_or_else(Instant::now).into()),
                    if sleep_at.is_some() => self.fall_asleep(),
            }
        }
        let _ = self.engine.stop();
        tracing::debug!("player controller stopped");
    }

    fn handle(&mut self, command: PlayerCommand) {
        match command {
            PlayerCommand::PlayNow { songs, start } => {
                self.queue.replace(songs, start);
                self.queue_changed();
                self.load_current(true);
            }
            PlayerCommand::StartRadio { seed, name } => self.start_radio(*seed, name),
            PlayerCommand::PlayNext(songs) => {
                self.queue.play_next(songs);
                self.after_queue_edit();
            }
            PlayerCommand::AddLast(songs) => {
                self.queue.add_last(songs, Origin::User);
                self.after_queue_edit();
            }
            PlayerCommand::Insert { songs, gap } => {
                let uids = self.queue.insert(songs, gap);
                self.after_queue_edit();
                self.send(PlayerEvent::Inserted(uids));
            }
            PlayerCommand::Wait(album) => {
                // Asked for just now, so it may start by itself again.
                self.quiet = false;
                self.queue.wait(album);
                self.after_queue_edit();
            }
            PlayerCommand::WaitingTracks { album, tracks } => {
                self.queue.set_waiting_tracks(&album, tracks);
                self.after_queue_edit();
            }
            PlayerCommand::Arrived { album, songs } => self.arrived(&album, songs),
            PlayerCommand::Remove(uids) => {
                let current_removed = self.queue.remove(&uids);
                self.queue_changed();
                if current_removed {
                    if self.queue.current().is_some() {
                        self.load_current(self.status == PlaybackStatus::Playing);
                    } else {
                        self.stop();
                    }
                } else {
                    self.after_queue_edit();
                }
            }
            PlayerCommand::PutBack(taken) => {
                self.queue.put_back(*taken);
                self.after_queue_edit();
            }
            PlayerCommand::Move { uids, gap } => {
                self.queue.move_items(&uids, gap);
                self.after_queue_edit();
            }
            PlayerCommand::Clear => {
                self.queue.clear();
                self.queue_changed();
                self.stop();
            }
            PlayerCommand::ClearAutoDj => {
                self.queue.clear_upcoming_auto_dj();
                self.after_queue_edit();
            }
            PlayerCommand::JumpTo(uid) => {
                if self.queue.jump_to(uid).is_some() {
                    self.queue_changed();
                    self.load_current(true);
                }
            }
            PlayerCommand::TogglePause => match self.status {
                PlaybackStatus::Playing => self.set_paused(true),
                PlaybackStatus::Paused => self.set_paused(false),
                PlaybackStatus::Stopped => self.play_from_stopped(),
            },
            PlayerCommand::Play => match self.status {
                PlaybackStatus::Paused => self.set_paused(false),
                PlaybackStatus::Stopped => self.play_from_stopped(),
                PlaybackStatus::Playing => {}
            },
            PlayerCommand::Pause => {
                self.ran_out = false;
                if self.status == PlaybackStatus::Playing {
                    self.set_paused(true);
                }
            }
            PlayerCommand::Stop => self.stop(),
            PlayerCommand::Next => {
                if self.queue.advance(false).is_some() {
                    self.queue_changed();
                    self.load_current(self.status != PlaybackStatus::Paused);
                }
            }
            PlayerCommand::Previous => {
                if self.position > RESTART_THRESHOLD || self.queue.current_index() == Some(0) {
                    self.seek(Duration::ZERO);
                } else if self.queue.previous().is_some() {
                    self.queue_changed();
                    self.load_current(self.status != PlaybackStatus::Paused);
                }
            }
            PlayerCommand::Seek(position) => self.seek(position),
            PlayerCommand::SetVolume(volume) => {
                self.volume = volume.clamp(0.0, 1.0);
                self.engine_call("volume", |e| e.set_volume(volume));
                self.publish();
            }
            PlayerCommand::SetMuted(muted) => {
                self.muted = muted;
                self.engine_call("mute", |e| e.set_muted(muted));
                self.publish();
            }
            PlayerCommand::SetRepeat(repeat) => {
                self.queue.set_repeat(repeat);
                self.after_queue_edit();
            }
            PlayerCommand::SetShuffle(on) => {
                self.queue.set_shuffle(on);
                self.after_queue_edit();
            }
            PlayerCommand::SetEvenVolume(on) => self.set_even_volume(on),
            PlayerCommand::MeasureLibrary(on) => {
                if let Some(measurer) = &mut self.measurer {
                    if on {
                        measurer.measure_library();
                    } else {
                        measurer.stop_library();
                    }
                    self.send(PlayerEvent::Measured);
                }
            }
            PlayerCommand::SetCrossfade(crossfade) => {
                self.crossfade = crossfade;
                self.sync_preload();
            }
            PlayerCommand::SetStreamOptions(options) => {
                self.stream = options;
                self.restart_measurer();
                self.measure_ahead();
            }
            PlayerCommand::SetAutoDj(settings) => {
                self.auto_dj = settings;
                self.auto_dj_last_attempt = None;
                self.publish();
                self.maybe_auto_dj();
            }
            PlayerCommand::SetScrobbling(on) => self.scrobble_enabled = on,
            PlayerCommand::SetSleep(timer) => {
                self.sleep = match timer {
                    Some(SleepTimer::After(time)) => Some(Sleep::At(Instant::now() + time)),
                    Some(SleepTimer::EndOfSong) => self.loaded.map(|_| Sleep::EndOfSong),
                    None => None,
                };
                self.sync_preload();
                self.publish();
            }
            PlayerCommand::SetLibrary { library, levels } => {
                self.library = library;
                self.levels = levels;
                self.restart_measurer();
                self.artist_index = None;
                self.picking = None;
                self.queue.clear();
                self.queue_changed();
                self.stop();
            }
            PlayerCommand::SetSimilarity(similarity) => self.similarity = similarity,
            PlayerCommand::Restore { queue, position } => {
                self.queue = queue;
                self.quiet = true;
                self.queue_changed();
                if self.queue.current().is_some() {
                    self.load_current(false);
                    if !position.is_zero() {
                        self.seek(position);
                    }
                } else {
                    self.publish();
                }
            }
        }
    }

    fn on_engine(&mut self, event: EngineEvent) {
        if self.held.is_some() {
            // Still about the song before this one.
            return;
        }
        match event {
            EngineEvent::Started => {
                self.buffering = false;
                self.report_now_playing();
            }
            EngineEvent::AdvancedToNext => self.on_advanced(),
            EngineEvent::Position(position) => {
                self.position = position;
                if self.status == PlaybackStatus::Playing
                    && let Some(song) = self.scrobble.position(position)
                {
                    self.submit_scrobble(song);
                }
                self.send(PlayerEvent::Position {
                    position,
                    duration: self.duration,
                });
            }
            EngineEvent::Duration(duration) => {
                self.duration = Some(duration);
                self.send(PlayerEvent::Position {
                    position: self.position,
                    duration: self.duration,
                });
            }
            EngineEvent::Paused(paused) => {
                if self.loaded.is_some() {
                    let status = if paused {
                        PlaybackStatus::Paused
                    } else {
                        PlaybackStatus::Playing
                    };
                    if status != self.status {
                        self.status = status;
                        self.publish();
                    }
                }
            }
            EngineEvent::Buffering(buffering) => {
                if buffering != self.buffering {
                    self.buffering = buffering;
                    self.publish();
                }
            }
            EngineEvent::Ended => {
                self.status = PlaybackStatus::Stopped;
                self.position = Duration::ZERO;
                self.loaded = None;
                self.preloaded = None;
                if self.end_sleep_of_song() {
                    self.quiet = true;
                    // The next song is ready for when the user is back.
                    if self.queue.advance(true).is_some() {
                        self.queue_changed();
                        self.load_current(false);
                    }
                } else {
                    self.ran_out = !self.queue.waiting().is_empty();
                }
                self.publish();
            }
            EngineEvent::Error(message) => {
                tracing::warn!(%message, "playback error");
                self.send(PlayerEvent::Error(message));
                if self.preloaded.is_none() {
                    self.status = PlaybackStatus::Stopped;
                    self.loaded = None;
                    self.end_sleep_of_song();
                    self.publish();
                }
            }
        }
    }

    /// The sleep timer is up.
    fn fall_asleep(&mut self) {
        self.sleep = None;
        self.ran_out = false;
        self.quiet = true;
        if self.status == PlaybackStatus::Playing {
            self.set_paused(true);
        } else {
            self.publish();
        }
    }

    /// The song is over. Returns whether the sleep timer waited for that.
    fn end_sleep_of_song(&mut self) -> bool {
        self.sleep
            .take_if(|sleep| *sleep == Sleep::EndOfSong)
            .is_some()
    }

    /// The engine moved to the preloaded item on its own.
    fn on_advanced(&mut self) {
        let Some(Preloaded { uid: expected, .. }) = self.preloaded.take() else {
            return;
        };
        self.level_due = false;
        let matches = self
            .queue
            .peek_next(true)
            .and_then(|i| self.queue.get(i))
            .map(|i| i.uid)
            == Some(expected);
        if matches {
            self.queue.advance(true);
        } else if self.queue.jump_to(expected).is_none() {
            // The preloaded item was removed just as it started: play the right one.
            if self.queue.advance(true).is_some() {
                self.queue_changed();
                self.load_current(true);
            }
            return;
        }
        self.queue_changed();
        self.loaded = Some(expected);
        self.started_item();
        self.report_now_playing();
        self.sync_preload();
        self.publish();
        self.maybe_auto_dj();
    }

    fn arrived(&mut self, album: &Mbid, songs: Vec<Song>) {
        let Some((when, first)) = self.queue.arrive(album, songs) else {
            return;
        };
        let stopped = self.status == PlaybackStatus::Stopped;
        let moved = if when == When::Now {
            self.queue.jump_to(first)
        } else if self.ran_out && stopped {
            // Not straight to the album: other songs may have been queued before it meanwhile.
            self.queue.advance(false)
        } else {
            None
        };
        if moved.is_none() {
            self.after_queue_edit();
            return;
        }
        // Music that was paused stays paused.
        let hold = holds_arrivals(self.status, self.quiet);
        self.queue_changed();
        self.load_current(!hold);
    }

    fn start_radio(&mut self, seed: Song, name: String) {
        let current = self.queue.current().map(|item| item.uid);
        let playing = self.loaded.is_some()
            && self
                .queue
                .current_song()
                .is_some_and(|song| song.id == seed.id);
        if !playing {
            self.queue.replace(vec![seed], 0);
            self.queue_changed();
            // First, or Auto DJ would go looking for songs too.
            self.pick(Some(name));
            self.load_current(true);
            return;
        }
        let others: Vec<u64> = self
            .queue
            .items()
            .iter()
            .filter(|item| item.song().is_some() && Some(item.uid) != current)
            .map(|item| item.uid)
            .collect();
        self.queue.remove(&others);
        self.pick(Some(name));
        if self.status != PlaybackStatus::Playing {
            self.set_paused(false);
        }
        self.after_queue_edit();
    }

    fn on_picked(&mut self, picked: Picked) {
        let Some(Picking { radio, .. }) = self.picking.take_if(|picking| picking.id == picked.id)
        else {
            // A radio was started since.
            return;
        };
        if let Some(index) = picked.built_index {
            self.artist_index = Some((Instant::now(), index));
        }
        let AutoDjOutcome { songs, tiers } = picked.outcome;
        tracing::info!(?tiers, radio = radio.is_some(), "picked songs");
        // The user may have turned it off or cleared the queue meanwhile.
        let wanted = radio.is_some() || self.auto_dj.enabled;
        if !wanted || self.queue.position_of(picked.seed).is_none() {
            self.maybe_auto_dj();
            return;
        }
        let count = songs.len();
        if count > 0 {
            let origin = match radio {
                Some(_) => Origin::User,
                None => Origin::AutoDj,
            };
            self.queue.add_last(songs, origin);
            self.after_queue_edit();
        }
        self.send(match radio {
            Some(name) => PlayerEvent::RadioReady { name, count },
            None => PlayerEvent::AutoDjAdded { count },
        });
    }

    /// Load the current queue item into the engine.
    fn load_current(&mut self, play: bool) {
        self.ran_out = false;
        let current = self.queue.current().map(|item| item.uid);
        let (Some(uid), Some(song)) = (current, self.queue.current_song()) else {
            self.stop();
            return;
        };
        let level = self.level(self.queue.current_index());
        match self.source(song, level) {
            Ok(_) if level == Level::Unmeasured => {
                self.engine_call("stop", |e| e.stop());
                let until = play.then(|| Instant::now() + LEVEL_WAIT);
                self.held = Some(Held { until });
            }
            Ok(source) => {
                self.engine_call("load", |e| e.load(&source, !play));
                self.held = None;
            }
            Err(error) => {
                self.send(PlayerEvent::Error(format!(
                    "can't play {}: {error}",
                    song.title
                )));
                return;
            }
        }
        if play {
            self.quiet = false;
        }
        self.loaded = Some(uid);
        self.preloaded = None;
        self.level_due = false;
        self.status = if play {
            PlaybackStatus::Playing
        } else {
            PlaybackStatus::Paused
        };
        self.buffering = play;
        self.started_item();
        self.sync_preload();
        self.publish();
        self.maybe_auto_dj();
    }

    /// The current song is measured, or has waited long enough: put it in the engine.
    fn release(&mut self) {
        if self.held.take().is_none() {
            return;
        }
        let Some(song) = self.queue.current_song() else {
            return;
        };
        let level = self.level(self.queue.current_index());
        match self.source(song, level) {
            Ok(source) => {
                let paused = self.status != PlaybackStatus::Playing;
                self.engine_call("load", |e| e.load(&source, paused));
            }
            Err(error) => {
                self.send(PlayerEvent::Error(error.to_string()));
                self.stop();
                return;
            }
        }
        if !self.position.is_zero() {
            // Moved while it was waiting.
            self.engine_call("seek", |e| e.seek(self.position));
        }
        self.sync_preload();
    }

    /// What the engine needs to play `song`.
    fn source(&self, song: &Song, level: Level) -> music_core::Result<MediaSource> {
        let mut source = self.library.stream_source(song, &self.stream)?;
        source.gain_db = self.gain_db(level);
        Ok(source)
    }

    fn gain_db(&self, level: Level) -> Option<f32> {
        match level {
            Level::AsIs => None,
            Level::Unmeasured => Some(self.levels.usual_gain()),
            Level::Known(gain_db) => Some(gain_db),
        }
    }

    /// How loud to play the song at `index` in the queue. Songs from an album that's played in
    /// order keep their differences, so the album is levelled as a whole.
    fn level(&self, index: Option<usize>) -> Level {
        if !self.even_volume {
            return Level::AsIs;
        }
        let Some((index, song)) =
            index.and_then(|i| Some((i, self.queue.get(i).and_then(QueueItem::song)?)))
        else {
            return Level::Unmeasured;
        };
        self.album_played_at(index)
            .and_then(|album| self.levels.album_gain(album))
            .or_else(|| self.levels.song_gain(&song.id))
            .map_or(Level::Unmeasured, Level::Known)
    }

    /// The album of the song at `index`, if the song before or after it is its neighbour there
    /// too.
    fn album_played_at(&self, index: usize) -> Option<&AlbumId> {
        if self.queue.is_shuffled() {
            return None;
        }
        let song = |i: usize| self.queue.get(i).and_then(QueueItem::song);
        let current = song(index)?;
        let before = index.checked_sub(1).and_then(song);
        let in_order = before.is_some_and(|s| transition::follows_on_album(s, current))
            || song(index + 1).is_some_and(|s| transition::follows_on_album(current, s));
        in_order.then_some(current.album_id.as_ref()?)
    }

    fn set_even_volume(&mut self, on: bool) {
        if on == self.even_volume {
            return;
        }
        self.even_volume = on;
        self.restart_measurer();
        let level = self.level(self.queue.current_index());
        if self.held.is_some() {
            self.release();
        } else if self.loaded.is_some() {
            self.level_due = level == Level::Unmeasured;
            if !self.level_due {
                self.engine_call("gain", |e| e.set_gain(self.gain_db(level)));
            }
        }
        self.sync_preload();
        self.send(PlayerEvent::Measured);
    }

    /// Start measuring afresh, or not at all if it isn't needed.
    fn restart_measurer(&mut self) {
        self.measurer = self.even_volume.then(|| {
            Measurer::start(measure::Context {
                library: self.library.clone(),
                stream: self.stream.clone(),
                meter: self.meter.clone(),
                store: self.levels.clone(),
                results: self.measured_tx.clone(),
            })
        });
    }

    /// Have the current song and the next few measured, if they aren't yet.
    fn measure_ahead(&self) {
        let Some(measurer) = &self.measurer else {
            return;
        };
        let mut wanted = Wanted::default();
        if self.loaded.is_some() {
            let first = self.queue.current_index().unwrap_or(0);
            let upcoming = (first..self.queue.len()).take(MEASURE_AHEAD + 1);
            // Repeating may go back to the start.
            for index in upcoming.chain(self.queue.peek_next(true)) {
                let Some(song) = self.queue.get(index).and_then(QueueItem::song) else {
                    continue;
                };
                wanted.songs.push(song.clone());
                if let Some(album) = self.album_played_at(index)
                    && !wanted.albums.contains(album)
                {
                    wanted.albums.push(album.clone());
                }
            }
        }
        measurer.want(wanted);
    }

    fn on_measured(&mut self, measured: Measured) {
        if let Measured::LibraryDone(result) = measured {
            self.send(PlayerEvent::LibraryMeasured(result));
        }
        let level = self.level(self.queue.current_index());
        if level != Level::Unmeasured {
            self.release();
            if std::mem::take(&mut self.level_due) {
                self.engine_call("gain", |e| e.set_gain(self.gain_db(level)));
            }
        }
        let next_level = self.level(self.queue.peek_next(true));
        if self.preloaded.is_some_and(|next| next.level != next_level) {
            self.sync_preload();
        }
        self.send(PlayerEvent::Measured);
    }

    /// Bookkeeping for a new current item.
    fn started_item(&mut self) {
        let Some(item) = self.queue.current().cloned() else {
            return;
        };
        let Some(song) = item.song() else {
            return;
        };
        self.position = Duration::ZERO;
        self.duration = song.duration;
        self.scrobble.start(song.id.clone(), song.duration);
        self.history.push_back(song.id.clone());
        while self.history.len() > self.auto_dj.history.max(1) {
            self.history.pop_front();
        }
        self.send(PlayerEvent::TrackChanged(Some(Box::new(item))));
    }

    /// Make the engine's preloaded source match what the queue says comes next.
    fn sync_preload(&mut self) {
        self.measure_ahead();
        if self.loaded.is_none() || self.held.is_some() {
            return;
        }
        // Nothing plays after this song if the sleep timer waits for its end.
        let next_index = (self.sleep != Some(Sleep::EndOfSong))
            .then(|| self.queue.peek_next(true))
            .flatten();
        let next = next_index.and_then(|i| self.queue.get(i)).cloned();
        let level = self.level(next_index);
        let transition = self.transition_to(next.as_ref());
        let next_uid = next.as_ref().map(|item| item.uid);
        let wanted = next_uid.map(|uid| Preloaded {
            uid,
            transition,
            level,
        });
        // Repeat-one preloads the current item again; the engine consumes each preload.
        if wanted == self.preloaded && next_uid != self.loaded {
            return;
        }
        let source = match next.as_ref().and_then(QueueItem::song) {
            Some(song) => match self.source(song, level) {
                Ok(source) => Some(source),
                Err(error) => {
                    tracing::warn!(%error, "can't preload next track");
                    None
                }
            },
            None => None,
        };
        self.engine_call("preload", |e| e.set_next(source.as_ref(), transition));
        self.preloaded = source.and(wanted);
    }

    fn transition_to(&self, next: Option<&QueueItem>) -> Transition {
        match (
            self.crossfade,
            self.queue.current_song(),
            next.and_then(QueueItem::song),
        ) {
            (Some(crossfade), Some(current), Some(next)) => {
                transition::between(current, next, crossfade)
            }
            _ => Transition::Gapless,
        }
    }

    fn after_queue_edit(&mut self) {
        self.queue_changed();
        self.sync_preload();
        self.publish();
        self.maybe_auto_dj();
    }

    fn queue_changed(&mut self) {
        self.queue_arc = Arc::new(self.queue.clone());
    }

    fn play_from_stopped(&mut self) {
        if self.queue.current().is_none() && self.queue.advance(false).is_none() {
            return;
        }
        self.queue_changed();
        self.load_current(true);
    }

    fn set_paused(&mut self, paused: bool) {
        if !paused {
            self.quiet = false;
        }
        if let Some(held) = &mut self.held {
            held.until = (!paused).then(|| Instant::now() + LEVEL_WAIT);
        } else {
            self.engine_call("pause", |e| e.set_paused(paused));
        }
        self.status = if paused {
            PlaybackStatus::Paused
        } else {
            PlaybackStatus::Playing
        };
        if paused {
            self.scrobble.paused();
        }
        self.publish();
    }

    fn stop(&mut self) {
        self.engine_call("stop", |e| e.stop());
        self.end_sleep_of_song();
        self.ran_out = false;
        self.status = PlaybackStatus::Stopped;
        self.position = Duration::ZERO;
        self.loaded = None;
        self.preloaded = None;
        self.held = None;
        self.level_due = false;
        self.buffering = false;
        self.publish();
    }

    fn seek(&mut self, position: Duration) {
        if self.loaded.is_none() {
            return;
        }
        if self.held.is_none() {
            self.engine_call("seek", |e| e.seek(position));
        }
        self.position = position;
        self.scrobble.seeked(position);
        self.send(PlayerEvent::Position {
            position,
            duration: self.duration,
        });
    }

    fn maybe_auto_dj(&mut self) {
        if !self.auto_dj.enabled || self.picking.is_some() {
            return;
        }
        let Some(seed) = self.queue.current().map(|item| item.uid) else {
            return;
        };
        let remaining = self.queue.remaining();
        if remaining >= self.auto_dj.timing || self.queue.repeat() != Repeat::Off {
            return;
        }
        if self.auto_dj_last_attempt == Some((seed, remaining)) {
            return;
        }
        self.auto_dj_last_attempt = Some((seed, remaining));
        self.pick(None);
    }

    /// Look for songs that go with the current one: as many as a radio has, or for Auto DJ.
    fn pick(&mut self, radio: Option<String>) {
        let current = self.queue.current().map(|item| item.uid);
        let (Some(seed), Some(seed_song)) = (current, self.queue.current_song()) else {
            return;
        };
        let mut exclude: HashSet<SongId> = self.history.iter().cloned().collect();
        exclude.extend(self.queue.songs().map(|song| song.id.clone()));
        let request = AutoDjRequest {
            exclude,
            exclude_albums: self
                .queue
                .songs()
                .filter_map(|song| song.album_id.clone())
                .collect(),
            previous_artist: self
                .queue
                .songs()
                .next_back()
                .and_then(|song| song.artists.first())
                .map(|artist| artist.name.clone()),
            seed: seed_song.clone(),
        };
        self.pickings += 1;
        let id = self.pickings;
        let settings = radio.is_none().then(|| self.auto_dj.clone());
        self.picking = Some(Picking { id, radio });
        let library = self.library.clone();
        let similarity = self.similarity.clone();
        let cached_index = self
            .artist_index
            .as_ref()
            .filter(|(at, _)| at.elapsed() < ARTIST_INDEX_TTL)
            .map(|(_, index)| index.clone());
        let results = self.picked_tx.clone();

        tokio::spawn(async move {
            let mut built_index = None;
            let index = match cached_index {
                Some(index) => index,
                // Only the similar-artist tier needs the index; build it lazily.
                None if similarity.is_some() => {
                    let artists = library.artists().await.unwrap_or_default();
                    let index = Arc::new(LibraryArtistIndex::new(&artists));
                    built_index = Some(index.clone());
                    index
                }
                None => Arc::new(LibraryArtistIndex::default()),
            };
            let (library, similarity) = (library.as_ref(), similarity.as_deref());
            let outcome = match settings {
                Some(settings) => {
                    auto_dj::collect(library, similarity, &index, &settings, &request).await
                }
                None => auto_dj::radio(library, similarity, &index, &request).await,
            };
            let _ = results.send(Picked {
                id,
                seed,
                outcome,
                built_index,
            });
        });
    }

    fn report_now_playing(&self) {
        if !self.scrobble_enabled || self.status != PlaybackStatus::Playing {
            return;
        }
        if let Some(song) = self.queue.current_song() {
            self.spawn_scrobble(song.id.clone(), false);
        }
    }

    fn submit_scrobble(&self, song: SongId) {
        if self.scrobble_enabled {
            self.spawn_scrobble(song, true);
        }
    }

    fn spawn_scrobble(&self, song: SongId, submission: bool) {
        let library = self.library.clone();
        tokio::spawn(async move {
            if let Err(error) = library.scrobble(&song, submission).await {
                tracing::debug!(%error, submission, "scrobble failed");
            }
        });
    }

    fn engine_call(
        &self,
        what: &str,
        call: impl FnOnce(&dyn PlaybackEngine) -> audio_engine::Result<()>,
    ) {
        if let Err(error) = call(self.engine.as_ref()) {
            tracing::warn!(what, %error, "engine call failed");
            self.send(PlayerEvent::Error(error.to_string()));
        }
    }

    fn send(&self, event: PlayerEvent) {
        // No receivers is fine (e.g. before the UI subscribes).
        let _ = self.events.send(event);
    }

    fn publish(&self) {
        let snapshot = Arc::new(PlayerSnapshot {
            queue: self.queue_arc.clone(),
            status: self.status,
            sleep: self.sleep,
            quiet: self.quiet,
            position: self.position,
            duration: self.duration,
            volume: self.volume,
            muted: self.muted,
            buffering: self.buffering,
            auto_dj: self.auto_dj.clone(),
        });
        self.snapshot.send_replace(snapshot.clone());
        self.send(PlayerEvent::Changed(snapshot));
    }
}
