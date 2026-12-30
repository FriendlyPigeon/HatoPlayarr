//! libmpv backend: HTTP streaming, caching, every codec, gapless playback, crossfade and a level
//! for each song.
//!
//! One mpv player ("deck") does everything as long as songs play gaplessly: its playlist is
//! kept as `[current, next?]` and mpv joins them. mpv can't overlap two songs, so for a
//! crossfade the next one goes on a second deck, started only once it's needed. When the fade
//! begins the decks trade places: the new song is the current one and the old one fades out.
//!
//! Each source URL is unique (the library signs it with a fresh salt), so watching mpv's `path`
//! property tells us whether mpv started the file we loaded or moved on to the preloaded one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use libmpv2::events::{Event, PropertyData};
use libmpv2::{Format, Mpv, mpv_end_file_reason};

use crate::{
    AudioDevice, EngineError, EngineEvent, MediaSource, PlaybackEngine, Result, Transition, fade,
};

/// Startup settings for [`MpvEngine`].
#[derive(Debug, Clone)]
pub struct MpvOptions {
    /// An [`AudioDevice`]'s name; `None` uses the default output.
    pub audio_device: Option<String>,
    /// mpv `ao` driver override, e.g. `"null"` for tests. `None` lets mpv pick.
    pub audio_output: Option<String>,
    /// 0.0 to 1.0.
    pub volume: f32,
    /// How often position events are sent while playing.
    pub position_interval: Duration,
}

impl Default for MpvOptions {
    fn default() -> Self {
        Self {
            audio_device: None,
            audio_output: None,
            volume: 1.0,
            position_interval: Duration::from_millis(250),
        }
    }
}

/// How long before a crossfade the next song starts loading. Not when the current one starts:
/// they would share the connection just when it's needed most, and a server may drop a
/// connection that then sits idle for minutes.
const LOAD_AHEAD: Duration = Duration::from_secs(20);
/// Time between volume changes during a fade.
const FADE_STEP: Duration = Duration::from_millis(5);

// Property observation IDs.
const OBS_PATH: u64 = 1;
const OBS_TIME_POS: u64 = 2;
const OBS_DURATION: u64 = 3;
const OBS_CACHE_PAUSE: u64 = 4;
const OBS_IDLE: u64 = 5;
const OBS_DEVICES: u64 = 6;

/// What mpv calls the system's default device.
const DEFAULT_DEVICE: &str = "auto";

/// Loud songs peak a few dB above full scale once they are decoded and converted to the sound
/// card's sample rate. Windows squashes anything above it, which distorts, so everything is
/// turned down a little to leave room for those peaks.
const HEADROOM_DB: f64 = if cfg!(windows) { -4.0 } else { 0.0 };
/// mpv's lowest `volume-gain`.
const SILENCE_DB: f64 = -96.0;

fn mpv_err(context: &str) -> impl Fn(libmpv2::Error) -> EngineError + '_ {
    move |e| EngineError::Command(format!("{context}: {e}"))
}

fn volume_value(volume: f32) -> f64 {
    // mpv's volume curve is already cubic (perceptual), so map linearly.
    f64::from(volume.clamp(0.0, 1.0) * 100.0)
}

/// Where the next source is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standby {
    /// In the active deck's playlist; mpv goes on to it by itself.
    InPlaylist,
    /// To be loaded on the other deck shortly before the fade.
    Queued,
    Loading,
    Ready,
    /// Couldn't be loaded ahead. Tried again when its turn comes, which then reports the error.
    Failed,
}

#[derive(Debug)]
struct Next {
    url: String,
    gain_db: Option<f32>,
    duration_hint: Option<Duration>,
    /// Only with [`Transition::Crossfade`].
    fade: Option<Duration>,
    standby: Standby,
}

#[derive(Debug)]
struct Fade {
    length: Duration,
    elapsed: Duration,
    last_step: Instant,
}

#[derive(Debug)]
struct State {
    /// The deck with the current source. During a fade the other one is fading out.
    active: usize,
    current: Option<String>,
    duration_hint: Option<Duration>,
    /// The start of the current source was reported.
    announced: bool,
    /// The active deck finished opening its file and accepts seeks.
    loaded: bool,
    /// The current source couldn't be played and there was nothing to go on to.
    failed: bool,
    /// A seek requested before the file was loaded, applied on `FileLoaded`.
    pending_seek: Option<Duration>,
    next: Option<Next>,
    fade: Option<Fade>,
    paused: bool,
    volume: f32,
    muted: bool,
    /// The chosen device, connected or not. `None` is the system's default.
    device: Option<String>,
    /// The one mpv was told to use. Only the chosen one while it's connected: with some systems,
    /// mpv plays nothing at all on a device that isn't there.
    device_in_use: Option<String>,
    /// Hearing about devices that come and go, which only matters once one was chosen.
    watching_devices: bool,
}

struct Shared {
    options: MpvOptions,
    decks: [OnceLock<Mpv>; 2],
    state: Mutex<State>,
    /// Wakes the fader thread early.
    wake: Condvar,
    closing: AtomicBool,
    sender: flume::Sender<EngineEvent>,
}

pub struct MpvEngine {
    shared: Arc<Shared>,
    events: flume::Receiver<EngineEvent>,
}

impl MpvEngine {
    pub fn new(options: MpvOptions) -> Result<Self> {
        let (sender, events) = flume::unbounded();
        let state = State {
            active: 0,
            current: None,
            duration_hint: None,
            announced: false,
            loaded: false,
            failed: false,
            pending_seek: None,
            next: None,
            fade: None,
            paused: false,
            volume: options.volume,
            muted: false,
            device: options.audio_device.clone(),
            device_in_use: None,
            watching_devices: false,
        };
        let shared = Arc::new(Shared {
            options,
            decks: [OnceLock::new(), OnceLock::new()],
            state: Mutex::new(state),
            wake: Condvar::new(),
            closing: AtomicBool::new(false),
            sender,
        });
        {
            let mut state = shared.lock();
            start_deck(&shared, 0, &state)?;
            if let Err(error) = shared.use_chosen_device(&mut state) {
                tracing::warn!(%error, "couldn't use the chosen sound device");
            }
        }
        Ok(Self { shared, events })
    }
}

impl Drop for MpvEngine {
    fn drop(&mut self) {
        self.shared.closing.store(true, Ordering::SeqCst);
        self.shared.wake.notify_all();
        // Makes mpv emit Shutdown, which ends the event threads and frees the handles.
        for deck in self.shared.decks() {
            let _ = deck.command("quit", &[]);
        }
    }
}

impl PlaybackEngine for MpvEngine {
    fn load(&self, source: &MediaSource, paused: bool) -> Result<()> {
        let url = mpv_target(source);
        let mut state = self.shared.lock();
        let was_fading = state.fade.is_some();
        self.shared.cut_fade(&mut state);
        state.next = None;
        state.current = Some(url.clone());
        state.duration_hint = source.duration_hint;
        state.announced = false;
        state.loaded = false;
        state.failed = false;
        state.pending_seek = None;
        let pause_changed = state.paused != paused;
        state.paused = paused;
        let deck = self.shared.deck(state.active);
        if !was_fading {
            deck.set_property("pause", paused)
                .map_err(mpv_err("pause"))?;
        }
        load_file(deck, &url, "replace", source.gain_db).map_err(mpv_err("loadfile"))?;
        if was_fading {
            deck.set_property("pause", paused)
                .map_err(mpv_err("pause"))?;
        }
        if pause_changed {
            self.shared.send(EngineEvent::Paused(paused));
        }
        Ok(())
    }

    fn set_next(&self, source: Option<&MediaSource>, transition: Transition) -> Result<()> {
        let mut state = self.shared.lock();
        let deck = self.shared.deck(state.active);
        // Drops every entry except the one playing (also an already-finished previous one).
        deck.command("playlist-clear", &[])
            .map_err(mpv_err("playlist-clear"))?;
        if state.fade.is_none() {
            self.shared.clear_other_deck(&mut state);
        }
        state.next = None;
        let Some(source) = source else {
            return Ok(());
        };
        let url = mpv_target(source);

        if state.failed {
            // There is nothing left to wait for.
            state.current = Some(url.clone());
            state.duration_hint = source.duration_hint;
            state.announced = true;
            state.failed = false;
            load_file(deck, &url, "replace", source.gain_db).map_err(mpv_err("loadfile"))?;
            self.shared.send(EngineEvent::AdvancedToNext);
            return Ok(());
        }

        let fade = match transition {
            Transition::Gapless => None,
            Transition::Crossfade(length) => match self.shared.start_second_deck(&state) {
                Ok(()) => Some(length),
                Err(error) => {
                    tracing::warn!(%error, "no crossfade");
                    None
                }
            },
        };
        let standby = if fade.is_some() {
            Standby::Queued
        } else {
            load_file(deck, &url, "append", source.gain_db).map_err(mpv_err("loadfile append"))?;
            Standby::InPlaylist
        };
        state.next = Some(Next {
            url,
            gain_db: source.gain_db,
            duration_hint: source.duration_hint,
            fade,
            standby,
        });
        self.shared.wake.notify_all();
        Ok(())
    }

    fn set_paused(&self, paused: bool) -> Result<()> {
        let mut state = self.shared.lock();
        let changed = state.paused != paused;
        state.paused = paused;
        if let Some(fade) = &mut state.fade {
            fade.last_step = Instant::now();
            self.shared
                .deck(1 - state.active)
                .set_property("pause", paused)
                .map_err(mpv_err("pause"))?;
        }
        self.shared.wake.notify_all();
        self.shared
            .deck(state.active)
            .set_property("pause", paused)
            .map_err(mpv_err("pause"))?;
        // Not left to mpv: it says nothing about a deck that starts and is paused right after,
        // as it only compares with what it reported last.
        if changed {
            self.shared.send(EngineEvent::Paused(paused));
        }
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        let mut state = self.shared.lock();
        self.shared.cut_fade(&mut state);
        state.current = None;
        state.next = None;
        state.loaded = false;
        state.failed = false;
        state.pending_seek = None;
        self.shared
            .deck(state.active)
            .command("stop", &[])
            .map_err(mpv_err("stop"))
    }

    fn seek(&self, position: Duration) -> Result<()> {
        let mut state = self.shared.lock();
        if state.fade.is_some() {
            self.shared.clear_other_deck(&mut state);
        }
        if !state.loaded {
            state.pending_seek = Some(position);
            return Ok(());
        }
        self.shared.wake.notify_all();
        seek_to(self.shared.deck(state.active), position)
    }

    fn set_volume(&self, volume: f32) -> Result<()> {
        self.shared.lock().volume = volume;
        self.shared.set_on_decks("volume", volume_value(volume))
    }

    fn set_muted(&self, muted: bool) -> Result<()> {
        self.shared.lock().muted = muted;
        self.shared.set_on_decks("mute", muted)
    }

    fn set_gain(&self, gain_db: Option<f32>) -> Result<()> {
        let state = self.shared.lock();
        self.shared
            .deck(state.active)
            .set_property("af", gain_filter(gain_db))
            .map_err(mpv_err("af"))
    }

    fn devices(&self) -> Result<Vec<AudioDevice>> {
        let deck = self.shared.deck(self.shared.lock().active);
        let driver = deck.get_property::<String>("current-ao").ok();
        let chosen = self.shared.lock().device.clone();
        Ok(of_one_driver(list_devices(deck)?, driver, chosen))
    }

    fn set_device(&self, name: Option<&str>) -> Result<()> {
        let mut state = self.shared.lock();
        state.device = name.map(Into::into);
        self.shared.use_chosen_device(&mut state)
    }

    fn events(&self) -> flume::Receiver<EngineEvent> {
        self.events.clone()
    }
}

/// Start an mpv player and the thread that listens to it.
fn start_deck(shared: &Arc<Shared>, index: usize, state: &State) -> Result<()> {
    let options = &shared.options;
    let mpv = Mpv::with_initializer(|init| {
        // Audio only, no terminal or config files, never exit on its own.
        init.set_option("vid", "no")?;
        init.set_option("audio-display", "no")?;
        init.set_option("terminal", "no")?;
        init.set_option("config", "no")?;
        init.set_option("input-default-bindings", "no")?;
        init.set_option("ytdl", "no")?;
        init.set_option("idle", "yes")?;
        // Gapless: open the next playlist entry early and join the streams.
        init.set_option("gapless-audio", "weak")?;
        init.set_option("prefetch-playlist", "yes")?;
        init.set_option("cache", "yes")?;
        init.set_option("demuxer-max-bytes", "64MiB")?;
        // For 16-bit songs mpv would otherwise use 256 volume levels, too few for low volumes
        // and fades.
        init.set_option("audio-format", "float")?;

        init.set_option("volume", volume_value(state.volume))?;
        init.set_option("volume-gain", HEADROOM_DB)?;
        init.set_option("mute", state.muted)?;
        if let Some(device) = &state.device_in_use {
            init.set_option("audio-device", device.as_str())?;
        }
        if let Some(ao) = &options.audio_output {
            init.set_option("ao", ao.as_str())?;
        }
        Ok(())
    })
    .map_err(|e| EngineError::Init(e.to_string()))?;

    let observe = |name: &str, format: Format, id: u64| {
        mpv.observe_property(name, format, id)
            .map_err(|e| EngineError::Init(format!("observe {name}: {e}")))
    };
    observe("path", Format::String, OBS_PATH)?;
    observe("time-pos", Format::Double, OBS_TIME_POS)?;
    observe("duration", Format::Double, OBS_DURATION)?;
    observe("paused-for-cache", Format::Flag, OBS_CACHE_PAUSE)?;
    observe("idle-active", Format::Flag, OBS_IDLE)?;

    if shared.decks[index].set(mpv).is_err() {
        return Err(EngineError::Init(format!("deck {index} already runs")));
    }
    let worker = shared.clone();
    thread::Builder::new()
        .name(format!("mpv-events-{index}"))
        .spawn(move || worker.listen(index))
        .map_err(|e| EngineError::Init(e.to_string()))?;
    Ok(())
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("mpv state lock poisoned")
    }

    fn deck(&self, index: usize) -> &Mpv {
        self.decks[index]
            .get()
            .expect("only used once it was started")
    }

    fn decks(&self) -> impl Iterator<Item = &Mpv> {
        self.decks.iter().filter_map(OnceLock::get)
    }

    fn set_on_decks<T: libmpv2::SetData + Copy>(&self, name: &str, value: T) -> Result<()> {
        for deck in self.decks() {
            deck.set_property(name, value).map_err(mpv_err(name))?;
        }
        Ok(())
    }

    /// Go to the chosen device if it's connected, or else to the system's default.
    fn use_chosen_device(&self, state: &mut State) -> Result<()> {
        // Both decks hear the same, so one is enough to ask.
        let deck = self.deck(0);
        if state.device.is_some() && !state.watching_devices {
            deck.observe_property("audio-device-list", Format::String, OBS_DEVICES)
                .map_err(mpv_err("observe audio-device-list"))?;
            state.watching_devices = true;
        }
        let device = match &state.device {
            Some(name) if list_devices(deck)?.iter().any(|d| d.name == *name) => Some(name),
            _ => None,
        };
        if state.device_in_use.as_ref() == device {
            return Ok(());
        }
        tracing::info!(?device, "changing the sound device");
        let device = device.cloned();
        self.set_on_decks("audio-device", device.as_deref().unwrap_or(DEFAULT_DEVICE))?;
        state.device_in_use = device;
        Ok(())
    }

    fn send(&self, event: EngineEvent) {
        // Nobody listening is fine.
        let _ = self.sender.send(event);
    }

    /// The second deck, and the thread that runs the fades.
    fn start_second_deck(self: &Arc<Self>, state: &State) -> Result<()> {
        if self.decks[1].get().is_some() {
            return Ok(());
        }
        start_deck(self, 1, state)?;
        let worker = self.clone();
        thread::Builder::new()
            .name("mpv-fader".into())
            .spawn(move || worker.run_fades())
            .map_err(|e| EngineError::Init(e.to_string()))?;
        Ok(())
    }

    /// End a fade, or forget a song loaded for one, leaving only the current source.
    fn clear_other_deck(&self, state: &mut State) {
        if self.decks[1].get().is_none() {
            return;
        }
        state.fade = None;
        if let Err(error) = self.deck(1 - state.active).command("stop", &[]) {
            tracing::debug!(%error, "could not stop the other deck");
        }
        set_fade_gain(self.deck(state.active), 1.0);
    }

    /// Like [`Shared::clear_other_deck`], when the current source is about to go as well. One
    /// that was still fading in is paused, so it isn't heard at full volume for a moment.
    fn cut_fade(&self, state: &mut State) {
        if state.fade.is_some() {
            let _ = self.deck(state.active).set_property("pause", true);
        }
        self.clear_other_deck(state);
    }

    // --- Listening to mpv ---

    fn listen(&self, index: usize) {
        let mpv = self.deck(index);
        let interval = self.options.position_interval;
        let mut last_position_sent = Instant::now() - interval;
        let mut last_end_reason = None;

        loop {
            let Some(event) = mpv.wait_event(0.5) else {
                if self.closing.load(Ordering::SeqCst) {
                    break;
                }
                continue;
            };
            let event = match event {
                Ok(event) => event,
                // Of the events we get, only the end of a file has an mpv error in it.
                Err(error @ libmpv2::Error::Raw(_)) => {
                    tracing::warn!(%error, "mpv can't play this");
                    Event::EndFile(mpv_end_file_reason::Error)
                }
                Err(error) => {
                    tracing::debug!(%error, "mpv event error");
                    continue;
                }
            };

            let mut state = self.lock();
            let active = state.active == index;
            match event {
                Event::Shutdown => break,
                Event::PropertyChange {
                    reply_userdata: OBS_DEVICES,
                    ..
                } => {
                    if let Err(error) = self.use_chosen_device(&mut state) {
                        tracing::warn!(%error, "couldn't change the sound device");
                    }
                }
                Event::StartFile => {
                    last_end_reason = None;
                    if active {
                        state.loaded = false;
                    }
                }
                Event::FileLoaded if active => {
                    state.loaded = true;
                    if let Some(position) = state.pending_seek.take()
                        && let Err(error) = seek_to(mpv, position)
                    {
                        tracing::warn!(%error, "deferred seek failed");
                    }
                }
                Event::FileLoaded => {
                    let path = mpv.get_property::<String>("path").ok();
                    if let Some(next) = &mut state.next
                        && next.standby == Standby::Loading
                        && path.as_ref() == Some(&next.url)
                    {
                        next.standby = Standby::Ready;
                        self.wake.notify_all();
                    }
                }
                Event::EndFile(reason) => {
                    last_end_reason = Some(reason);
                    if reason == mpv_end_file_reason::Error {
                        self.source_failed(&mut state, active);
                    }
                }
                Event::PropertyChange {
                    reply_userdata,
                    change,
                    ..
                } if active => match (reply_userdata, change) {
                    (OBS_PATH, PropertyData::Str(path)) => self.path_changed(&mut state, path),
                    (OBS_TIME_POS, PropertyData::Double(seconds)) => {
                        if last_position_sent.elapsed() >= interval {
                            last_position_sent = Instant::now();
                            self.send(EngineEvent::Position(secs(seconds)));
                        }
                    }
                    (OBS_DURATION, PropertyData::Double(seconds)) => {
                        self.send(EngineEvent::Duration(secs(seconds)));
                    }
                    (OBS_CACHE_PAUSE, PropertyData::Flag(waiting)) => {
                        self.send(EngineEvent::Buffering(waiting));
                    }
                    // Idle after a natural end (not a stop/replace).
                    (OBS_IDLE, PropertyData::Flag(true))
                        if last_end_reason == Some(mpv_end_file_reason::Eof) =>
                    {
                        last_end_reason = None;
                        if state.next.as_ref().is_some_and(|next| next.fade.is_some()) {
                            // The song ended before its fade could begin.
                            self.start_next(&mut state, None);
                        } else {
                            self.send(EngineEvent::Ended);
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        tracing::debug!(deck = index, "mpv event loop finished");
    }

    fn path_changed(&self, state: &mut State, path: &str) {
        let is_next = state
            .next
            .as_ref()
            .is_some_and(|next| next.standby == Standby::InPlaylist && next.url == path);
        if is_next && let Some(next) = state.next.take() {
            state.current = Some(next.url);
            state.duration_hint = next.duration_hint;
            state.announced = true;
            self.send(EngineEvent::AdvancedToNext);
        } else if state.current.as_deref() == Some(path) && !state.announced {
            state.announced = true;
            self.send(EngineEvent::Started);
        }
    }

    fn source_failed(&self, state: &mut State, active: bool) {
        if !active {
            if let Some(next) = &mut state.next
                && next.standby == Standby::Loading
            {
                next.standby = Standby::Failed;
            }
            return;
        }
        self.send(EngineEvent::Error("the track could not be played".into()));
        match &state.next {
            // mpv moves on by itself.
            Some(next) if next.standby == Standby::InPlaylist => {}
            Some(_) => self.start_next(state, None),
            None => state.failed = true,
        }
    }

    // --- Crossfading ---

    fn run_fades(&self) {
        let mut state = self.lock();
        while !self.closing.load(Ordering::SeqCst) {
            let wait = self.step(&mut state);
            state = self
                .wake
                .wait_timeout(state, wait)
                .expect("mpv state lock poisoned")
                .0;
        }
    }

    /// Do what is due now, and return when to look again.
    fn step(&self, state: &mut State) -> Duration {
        const NOTHING_SOON: Duration = Duration::from_millis(500);
        if state.paused {
            return NOTHING_SOON;
        }
        if let Some(fade) = &mut state.fade {
            let now = Instant::now();
            fade.elapsed += now - fade.last_step;
            fade.last_step = now;
            if fade.elapsed >= fade.length {
                self.clear_other_deck(state);
                return Duration::ZERO;
            }
            let (fade_out, fade_in) = fade::gains(fade.elapsed, fade.length);
            set_fade_gain(self.deck(1 - state.active), fade_out);
            set_fade_gain(self.deck(state.active), fade_in);
            return FADE_STEP;
        }

        let left = self.time_left(state);
        let Some(next) = &mut state.next else {
            return NOTHING_SOON;
        };
        let (Some(length), Some(left)) = (next.fade, left) else {
            return NOTHING_SOON;
        };
        if next.standby == Standby::Queued && left <= length + LOAD_AHEAD {
            let deck = self.deck(1 - state.active);
            let loading = deck
                .set_property("pause", true)
                .and_then(|()| load_file(deck, &next.url, "replace", next.gain_db));
            next.standby = match loading {
                Ok(()) => Standby::Loading,
                Err(error) => {
                    tracing::warn!(%error, "can't load the next song ahead");
                    Standby::Failed
                }
            };
        }
        if next.standby == Standby::Ready && left > length + 2 * LOAD_AHEAD {
            // Somebody went back in the song.
            next.standby = Standby::Queued;
            let _ = self.deck(1 - state.active).command("stop", &[]);
        }
        if next.standby == Standby::Ready && left <= length {
            // A seek may have left less than the full length.
            self.start_next(state, Some(left));
            return Duration::ZERO;
        }
        left.saturating_sub(length)
            .clamp(Duration::from_millis(2), Duration::from_millis(100))
    }

    /// How much of the current source is still to be heard.
    fn time_left(&self, state: &State) -> Option<Duration> {
        if !state.loaded {
            return None;
        }
        let deck = self.deck(state.active);
        // Unknown for streams that are transcoded on the fly.
        let duration = deck
            .get_property::<f64>("duration")
            .ok()
            .map(secs)
            .or(state.duration_hint)?;
        let position = deck.get_property::<f64>("audio-pts").ok()?;
        Some(duration.saturating_sub(secs(position)))
    }

    /// Trade decks: the next source becomes the current one, over a fade or at once.
    fn start_next(&self, state: &mut State, fade: Option<Duration>) {
        let Some(next) = state.next.take() else {
            return;
        };
        let (old, new) = (self.deck(state.active), self.deck(1 - state.active));
        set_fade_gain(new, if fade.is_some() { 0.0 } else { 1.0 });
        let started = match next.standby {
            Standby::Loading | Standby::Ready => Ok(()),
            _ => load_file(new, &next.url, "replace", next.gain_db),
        }
        .and_then(|()| new.set_property("pause", state.paused));
        if let Err(error) = started {
            tracing::warn!(%error, "can't start the next song");
        }

        state.active = 1 - state.active;
        state.current = Some(next.url);
        state.duration_hint = next.duration_hint;
        state.announced = true;
        state.loaded = next.standby == Standby::Ready;
        state.failed = false;
        state.pending_seek = None;
        state.fade = fade.map(|length| Fade {
            length,
            elapsed: Duration::ZERO,
            last_step: Instant::now(),
        });
        if fade.is_none() {
            let _ = old.command("stop", &[]);
        }

        self.send(EngineEvent::AdvancedToNext);
        // mpv reported these while the song was waiting, when nobody was interested.
        if state.loaded {
            if let Ok(seconds) = new.get_property::<f64>("duration") {
                self.send(EngineEvent::Duration(secs(seconds)));
            }
            if new.get_property("paused-for-cache").unwrap_or(false) {
                self.send(EngineEvent::Buffering(true));
            }
        }
    }
}

/// Every device mpv knows, of every driver it could use.
fn list_devices(deck: &Mpv) -> Result<Vec<AudioDevice>> {
    let list = deck
        .get_property::<String>("audio-device-list")
        .map_err(mpv_err("audio-device-list"))?;
    serde_json::from_str(&list).map_err(|e| EngineError::Command(format!("audio-device-list: {e}")))
}

/// mpv lists the same devices again for each driver, as `driver/device`. Keeps those of the
/// driver it uses, or else the first one with any, which is the one it tries first. The chosen
/// one always stays.
fn of_one_driver(
    devices: Vec<AudioDevice>,
    current: Option<String>,
    chosen: Option<String>,
) -> Vec<AudioDevice> {
    let driver_of = |device: &AudioDevice| Some(device.name.split_once('/')?.0.to_owned());
    let drivers: Vec<String> = devices.iter().filter_map(driver_of).collect();
    let driver = current
        .filter(|current| drivers.contains(current))
        .or_else(|| drivers.first().cloned());
    devices
        .into_iter()
        .filter(|device| {
            chosen.as_ref() == Some(&device.name) || driver.is_some() && driver_of(device) == driver
        })
        .collect()
}

/// The filter for a song's own level. mpv's volume settings would change what's still to be heard
/// of the song before it too, when songs follow each other without a gap.
fn gain_filter(gain_db: Option<f32>) -> String {
    gain_db.map_or_else(String::new, |db| format!("lavfi=[volume={db:.2}dB]"))
}

fn load_file(
    deck: &Mpv,
    url: &str,
    how: &str,
    gain_db: Option<f32>,
) -> std::result::Result<(), libmpv2::Error> {
    let filter = gain_filter(gain_db);
    // `%length%` lets the value have any characters in it.
    let options = format!("af=%{}%{filter}", filter.len());
    deck.command("loadfile", &[url, how, "-1", &options])
}

/// Set how loud a deck is within a fade, 0.0 to 1.0. Separate from the volume and the song's own
/// level.
fn set_fade_gain(deck: &Mpv, gain: f64) {
    let db = (HEADROOM_DB + 20.0 * gain.log10()).max(SILENCE_DB);
    if let Err(error) = deck.set_property("volume-gain", db) {
        tracing::debug!(%error, "could not set the fade volume");
    }
}

fn secs(seconds: f64) -> Duration {
    Duration::from_secs_f64(seconds.max(0.0))
}

/// The string handed to `loadfile`. mpv reports it back verbatim in `path`, except that it
/// turns `file://` URLs into plain paths, so pass those as paths to begin with.
pub(crate) fn mpv_target(source: &MediaSource) -> String {
    if source.url.scheme() == "file"
        && let Ok(path) = source.url.to_file_path()
    {
        return path.to_string_lossy().into_owned();
    }
    source.url.to_string()
}

fn seek_to(mpv: &Mpv, position: Duration) -> Result<()> {
    let seconds = format!("{:.3}", position.as_secs_f64());
    mpv.command("seek", &[&seconds, "absolute"])
        .map_err(mpv_err("seek"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_the_devices_of_one_driver() {
        let list: Vec<AudioDevice> = [
            "auto",
            "pipewire",
            "pipewire/speakers",
            "pipewire/screen",
            "pulse/speakers",
            "alsa",
            "alsa/front:CARD=Generic,DEV=0",
        ]
        .map(|name| AudioDevice {
            name: name.into(),
            description: name.to_uppercase(),
        })
        .into();
        let names = |current: Option<&str>, chosen: Option<&str>| {
            let devices = of_one_driver(
                list.clone(),
                current.map(Into::into),
                chosen.map(Into::into),
            );
            devices.into_iter().map(|d| d.name).collect::<Vec<_>>()
        };
        let pipewire = ["pipewire/speakers", "pipewire/screen"];
        assert_eq!(names(None, None), pipewire);
        assert_eq!(names(Some("null"), Some("gone")), pipewire);
        assert_eq!(names(Some("pulse"), None), ["pulse/speakers"]);
        // One from another driver, chosen in the settings file.
        assert_eq!(
            names(Some("pulse"), Some("alsa")),
            ["pulse/speakers", "alsa"]
        );
        assert!(of_one_driver(Vec::new(), None, None).is_empty());
    }
}
