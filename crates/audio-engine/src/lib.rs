//! Audio playback behind a small trait, so the backend can be swapped (libmpv today; a
//! pure-Rust engine later).
//!
//! The engine holds at most two sources: the current one and a preloaded "next" one. When the
//! current source ends, the engine moves to the next without a gap and reports
//! [`EngineEvent::AdvancedToNext`]; the owner then preloads the following track.

use std::time::Duration;

pub use music_core::MediaSource;

pub mod fake;
#[cfg(feature = "mpv")]
mod mpv;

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
    /// The current source ended and the preloaded next source took over, gaplessly.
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ReplayGainMode {
    #[default]
    Off,
    Track,
    Album,
}

/// An audio backend.
pub trait PlaybackEngine: Send + Sync {
    /// Replace everything and start (or prepare, if `paused`) this source.
    fn load(&self, source: &MediaSource, paused: bool) -> Result<()>;
    /// Preload what plays after the current source (`None` clears it).
    fn set_next(&self, source: Option<&MediaSource>) -> Result<()>;
    fn set_paused(&self, paused: bool) -> Result<()>;
    fn stop(&self) -> Result<()>;
    fn seek(&self, position: Duration) -> Result<()>;
    /// 0.0 to 1.0, perceptual.
    fn set_volume(&self, volume: f32) -> Result<()>;
    fn set_muted(&self, muted: bool) -> Result<()>;
    fn set_replay_gain(&self, mode: ReplayGainMode) -> Result<()>;
    /// Events, in order. Each engine has one receiver; clone it to share.
    fn events(&self) -> flume::Receiver<EngineEvent>;
}
