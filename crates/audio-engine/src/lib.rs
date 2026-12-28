//! Audio playback behind a small trait, so the backend can be swapped (libmpv today; a
//! pure-Rust engine later).
//!
//! The engine holds at most two sources: the current one and a preloaded "next" one. When the
//! current source ends, the engine moves to the next, without a gap or over a crossfade, and
//! reports [`EngineEvent::AdvancedToNext`]; the owner then preloads the following track.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

pub use music_core::MediaSource;
use serde::{Deserialize, Serialize};

#[cfg(feature = "mpv")]
mod fade;
pub mod fake;
#[cfg(feature = "mpv")]
mod meter;
#[cfg(feature = "mpv")]
mod mpv;

#[cfg(feature = "mpv")]
pub use crate::meter::MpvMeter;
#[cfg(feature = "mpv")]
pub use crate::mpv::{MpvEngine, MpvOptions};

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum EngineError {
    #[error("audio engine failed to start: {0}")]
    Init(String),
    #[error("audio engine command failed: {0}")]
    Command(String),
}

pub type Result<T> = std::result::Result<T, EngineError>;

/// Things the engine reports, in order, on its event channel.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// The source passed to [`PlaybackEngine::load`] started playing.
    Started,
    /// The preloaded next source took over: the current one ended, or began to fade into it.
    AdvancedToNext,
    /// Playback position, a few times per second while playing.
    Position(Duration),
    /// The real duration, once the engine knows it.
    Duration(Duration),
    Paused(bool),
    /// Waiting for the network.
    Buffering(bool),
    /// The last source finished and there was nothing preloaded.
    Ended,
    /// The current source failed. The engine moves on to the preloaded source if there is one.
    Error(String),
}

/// How the engine gets from the current source to the next one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Transition {
    #[default]
    Gapless,
    /// The next source fades in over the last moments of the current one.
    Crossfade(Duration),
}

/// Something sound can come out of: speakers, headphones, a screen.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AudioDevice {
    /// Identifies it, also the next time the app runs.
    pub name: String,
    /// For people.
    pub description: String,
}

/// An audio backend.
pub trait PlaybackEngine: Send + Sync {
    /// Replace everything and start (or prepare, if `paused`) this source.
    fn load(&self, source: &MediaSource, paused: bool) -> Result<()>;
    /// Preload what plays after the current source (`None` clears it). `transition` only applies
    /// when the current source ends by itself.
    fn set_next(&self, source: Option<&MediaSource>, transition: Transition) -> Result<()>;
    fn set_paused(&self, paused: bool) -> Result<()>;
    fn stop(&self) -> Result<()>;
    /// Seek in the current source. Ends a crossfade.
    fn seek(&self, position: Duration) -> Result<()>;
    /// 0.0 to 1.0, perceptual.
    fn set_volume(&self, volume: f32) -> Result<()>;
    fn set_muted(&self, muted: bool) -> Result<()>;
    /// Change the current source's [`MediaSource::gain_db`] while it plays.
    fn set_gain(&self, gain_db: Option<f32>) -> Result<()>;
    /// The devices that are connected now. May take a moment.
    fn devices(&self) -> Result<Vec<AudioDevice>>;
    /// Play through the device with this name, also when it's connected later; until then, and
    /// for `None`, through the system's default. May take a moment.
    fn set_device(&self, name: Option<&str>) -> Result<()>;
    /// Events, in order. Each engine has one receiver; clone it to share.
    fn events(&self) -> flume::Receiver<EngineEvent>;
}

/// How loud a whole song is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Loudness {
    /// Integrated loudness (EBU R 128), -70 for silence.
    pub lufs: f32,
    /// The highest sample; 1.0 is full scale. Compressed formats can go above it.
    pub peak: f32,
}

/// Measures songs without playing them.
pub trait LoudnessMeter: Send + Sync {
    /// Reads the whole source as fast as it arrives, so it blocks. Gives up with an error soon
    /// after `cancelled` is set.
    fn measure(&self, source: &MediaSource, cancelled: &AtomicBool) -> Result<Loudness>;
}
