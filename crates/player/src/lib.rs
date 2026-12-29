//! Everything about playing music that isn't UI: the queue, the controller actor that drives
//! the audio engine, scrobbling and Auto DJ. Depends only on `music-core` traits, so it works
//! with any library, similarity or audio backend.

pub mod auto_dj;
mod controller;
mod levels;
mod measure;
pub mod queue;
pub mod scrobble;
mod transition;

pub use auto_dj::{AutoDjMode, AutoDjSettings, AutoDjStrategy};
pub use controller::{
    PlaybackStatus, PlayerCommand, PlayerConfig, PlayerEvent, PlayerHandle, PlayerSnapshot, Sleep,
    SleepTimer, spawn,
};
pub use levels::{LevelStore, Levels, MeasuringProgress};
pub use queue::{
    Content, Gap, Origin, Queue, QueueItem, Repeat, Taken, WaitingAlbum, WaitingTrack, When,
};
pub use transition::Crossfade;
