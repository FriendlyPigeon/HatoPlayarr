//! libmpv backend: HTTP streaming, caching, every codec, gapless playback and ReplayGain.
//!
//! mpv's playlist is kept as `[current, next?]`. Each source URL is unique (the library signs
//! it with a fresh salt), so watching mpv's `path` property tells us whether mpv started the
//! file we loaded or moved on to the preloaded one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use libmpv2::events::{Event, PropertyData};
use libmpv2::{Format, Mpv, mpv_end_file_reason};

use crate::{EngineError, EngineEvent, MediaSource, PlaybackEngine, ReplayGainMode, Result};

/// Startup settings for [`MpvEngine`].
#[derive(Debug, Clone)]
pub struct MpvOptions {
    /// mpv `audio-device` name; `None` uses the default output.
    pub audio_device: Option<String>,
    /// mpv `ao` driver override, e.g. `"null"` for tests. `None` lets mpv pick.
    pub audio_output: Option<String>,
    pub replay_gain: ReplayGainMode,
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
            replay_gain: ReplayGainMode::Off,
            volume: 1.0,
            position_interval: Duration::from_millis(250),
        }
    }
}

#[derive(Debug, Default)]
struct Tracks {
    current: Option<String>,
    next: Option<String>,
    /// mpv finished opening the current file and accepts seeks.
    loaded: bool,
    /// A seek requested before the file was loaded, applied on `FileLoaded`.
    pending_seek: Option<Duration>,
}

pub struct MpvEngine {
    mpv: Arc<Mpv>,
    tracks: Arc<Mutex<Tracks>>,
    events: flume::Receiver<EngineEvent>,
    closing: Arc<AtomicBool>,
}

// Property observation IDs.
const OBS_PATH: u64 = 1;
const OBS_TIME_POS: u64 = 2;
const OBS_DURATION: u64 = 3;
const OBS_PAUSE: u64 = 4;
const OBS_CACHE_PAUSE: u64 = 5;
const OBS_IDLE: u64 = 6;

/// Loud songs peak a few dB above full scale once they are decoded and converted to the sound
/// card's sample rate. Windows squashes anything above it, which distorts, so everything is
/// turned down a little to leave room for those peaks.
const WINDOWS_HEADROOM_DB: f64 = -4.0;

fn mpv_err(context: &str) -> impl Fn(libmpv2::Error) -> EngineError + '_ {
    move |e| EngineError::Command(format!("{context}: {e}"))
}

fn replay_gain_value(mode: ReplayGainMode) -> &'static str {
    match mode {
        ReplayGainMode::Off => "no",
        ReplayGainMode::Track => "track",
        ReplayGainMode::Album => "album",
    }
}

impl MpvEngine {
    pub fn new(options: MpvOptions) -> Result<Self> {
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
            init.set_option("replaygain", replay_gain_value(options.replay_gain))?;
            init.set_option("volume", f64::from(options.volume.clamp(0.0, 1.0) * 100.0))?;
            if cfg!(windows) {
                init.set_option("volume-gain", WINDOWS_HEADROOM_DB)?;
            }
            if let Some(device) = &options.audio_device {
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
        observe("pause", Format::Flag, OBS_PAUSE)?;
        observe("paused-for-cache", Format::Flag, OBS_CACHE_PAUSE)?;
        observe("idle-active", Format::Flag, OBS_IDLE)?;

        let mpv = Arc::new(mpv);
        let tracks = Arc::new(Mutex::new(Tracks::default()));
        let closing = Arc::new(AtomicBool::new(false));
        let (sender, events) = flume::unbounded();

        let worker = EventLoop {
            mpv: mpv.clone(),
            tracks: tracks.clone(),
            closing: closing.clone(),
            sender,
            position_interval: options.position_interval,
        };
        thread::Builder::new()
            .name("mpv-events".into())
            .spawn(move || worker.run())
            .map_err(|e| EngineError::Init(e.to_string()))?;

        Ok(Self {
            mpv,
            tracks,
            events,
            closing,
        })
    }

    fn tracks(&self) -> std::sync::MutexGuard<'_, Tracks> {
        self.tracks.lock().expect("mpv track lock poisoned")
    }
}

impl Drop for MpvEngine {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::SeqCst);
        // Makes mpv emit Shutdown, which ends the event thread and frees the handle.
        let _ = self.mpv.command("quit", &[]);
    }
}

impl PlaybackEngine for MpvEngine {
    fn load(&self, source: &MediaSource, paused: bool) -> Result<()> {
        let url = mpv_target(source);
        {
            let mut tracks = self.tracks();
            *tracks = Tracks {
                current: Some(url.clone()),
                ..Tracks::default()
            };
        }
        self.mpv
            .set_property("pause", paused)
            .map_err(mpv_err("pause"))?;
        self.mpv
            .command("loadfile", &[&url, "replace"])
            .map_err(mpv_err("loadfile"))
    }

    fn set_next(&self, source: Option<&MediaSource>) -> Result<()> {
        // Drops every entry except the one playing (also an already-finished previous one).
        self.mpv
            .command("playlist-clear", &[])
            .map_err(mpv_err("playlist-clear"))?;
        let url = source.map(mpv_target);
        self.tracks().next = url.clone();
        if let Some(url) = url {
            self.mpv
                .command("loadfile", &[&url, "append"])
                .map_err(mpv_err("loadfile append"))?;
        }
        Ok(())
    }

    fn set_paused(&self, paused: bool) -> Result<()> {
        self.mpv
            .set_property("pause", paused)
            .map_err(mpv_err("pause"))
    }

    fn stop(&self) -> Result<()> {
        *self.tracks() = Tracks::default();
        self.mpv.command("stop", &[]).map_err(mpv_err("stop"))
    }

    fn seek(&self, position: Duration) -> Result<()> {
        let mut tracks = self.tracks();
        if !tracks.loaded {
            tracks.pending_seek = Some(position);
            return Ok(());
        }
        seek_to(&self.mpv, position)
    }

    fn set_volume(&self, volume: f32) -> Result<()> {
        // mpv's volume curve is already cubic (perceptual), so map linearly.
        self.mpv
            .set_property("volume", f64::from(volume.clamp(0.0, 1.0) * 100.0))
            .map_err(mpv_err("volume"))
    }

    fn set_muted(&self, muted: bool) -> Result<()> {
        self.mpv
            .set_property("mute", muted)
            .map_err(mpv_err("mute"))
    }

    fn set_replay_gain(&self, mode: ReplayGainMode) -> Result<()> {
        self.mpv
            .set_property("replaygain", replay_gain_value(mode))
            .map_err(mpv_err("replaygain"))
    }

    fn events(&self) -> flume::Receiver<EngineEvent> {
        self.events.clone()
    }
}

struct EventLoop {
    mpv: Arc<Mpv>,
    tracks: Arc<Mutex<Tracks>>,
    closing: Arc<AtomicBool>,
    sender: flume::Sender<EngineEvent>,
    position_interval: Duration,
}

impl EventLoop {
    fn run(self) {
        let mut last_position_sent = Instant::now() - self.position_interval;
        let mut last_end_reason = None;

        loop {
            let Some(event) = self.mpv.wait_event(0.5) else {
                if self.closing.load(Ordering::SeqCst) {
                    break;
                }
                continue;
            };
            let event = match event {
                Ok(event) => event,
                Err(error) => {
                    tracing::debug!(%error, "mpv event error");
                    continue;
                }
            };

            let out = match event {
                Event::Shutdown => break,
                Event::StartFile => {
                    self.lock_tracks().loaded = false;
                    None
                }
                Event::FileLoaded => {
                    let mut tracks = self.lock_tracks();
                    tracks.loaded = true;
                    if let Some(position) = tracks.pending_seek.take()
                        && let Err(error) = seek_to(&self.mpv, position)
                    {
                        tracing::warn!(%error, "deferred seek failed");
                    }
                    None
                }
                Event::EndFile(reason) => {
                    last_end_reason = Some(reason);
                    (reason == mpv_end_file_reason::Error)
                        .then(|| EngineEvent::Error("the track could not be played".into()))
                }
                Event::PropertyChange {
                    reply_userdata,
                    change,
                    ..
                } => match (reply_userdata, change) {
                    (OBS_PATH, PropertyData::Str(path)) => self.path_changed(path),
                    (OBS_TIME_POS, PropertyData::Double(seconds)) => {
                        if last_position_sent.elapsed() >= self.position_interval {
                            last_position_sent = Instant::now();
                            Some(EngineEvent::Position(secs(seconds)))
                        } else {
                            None
                        }
                    }
                    (OBS_DURATION, PropertyData::Double(seconds)) => {
                        Some(EngineEvent::Duration(secs(seconds)))
                    }
                    (OBS_PAUSE, PropertyData::Flag(paused)) => Some(EngineEvent::Paused(paused)),
                    (OBS_CACHE_PAUSE, PropertyData::Flag(waiting)) => {
                        Some(EngineEvent::Buffering(waiting))
                    }
                    // Idle after a natural end (not a stop/replace): the queue ran out.
                    (OBS_IDLE, PropertyData::Flag(true))
                        if last_end_reason == Some(mpv_end_file_reason::Eof) =>
                    {
                        last_end_reason = None;
                        Some(EngineEvent::Ended)
                    }
                    _ => None,
                },
                _ => None,
            };

            if let Some(out) = out
                && self.sender.send(out).is_err()
            {
                // Nobody listens any more.
                break;
            }
        }
        tracing::debug!("mpv event loop finished");
    }

    fn lock_tracks(&self) -> std::sync::MutexGuard<'_, Tracks> {
        self.tracks.lock().expect("mpv track lock poisoned")
    }

    fn path_changed(&self, path: &str) -> Option<EngineEvent> {
        let mut tracks = self.lock_tracks();
        if tracks.next.as_deref() == Some(path) {
            tracks.current = tracks.next.take();
            Some(EngineEvent::AdvancedToNext)
        } else if tracks.current.as_deref() == Some(path) {
            Some(EngineEvent::Started)
        } else {
            None
        }
    }
}

fn secs(seconds: f64) -> Duration {
    Duration::from_secs_f64(seconds.max(0.0))
}

/// The string handed to `loadfile`. mpv reports it back verbatim in `path`, except that it
/// turns `file://` URLs into plain paths, so pass those as paths to begin with.
fn mpv_target(source: &MediaSource) -> String {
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
