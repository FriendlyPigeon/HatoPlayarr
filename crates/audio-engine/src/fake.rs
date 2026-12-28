//! A scriptable engine for tests: records every call and lets the test emit events.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use crate::{
    AudioDevice, EngineError, EngineEvent, Loudness, LoudnessMeter, MediaSource, PlaybackEngine,
    Result, Transition,
};

#[derive(Debug, Clone, PartialEq)]
pub enum FakeCall {
    Load {
        url: String,
        paused: bool,
    },
    /// The gain of the source in the `Load` or `SetNext` before it, unless it has none.
    Gain(f32),
    SetNext(Option<String>, Transition),
    SetPaused(bool),
    Stop,
    Seek(Duration),
    SetVolume(f32),
    SetMuted(bool),
    SetGain(Option<f32>),
    SetDevice(Option<String>),
}

pub struct FakeEngine {
    calls: Mutex<Vec<FakeCall>>,
    sender: flume::Sender<EngineEvent>,
    receiver: flume::Receiver<EngineEvent>,
}

impl Default for FakeEngine {
    fn default() -> Self {
        let (sender, receiver) = flume::unbounded();
        Self {
            calls: Mutex::new(Vec::new()),
            sender,
            receiver,
        }
    }
}

impl FakeEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Pretend the engine reported `event`.
    pub fn emit(&self, event: EngineEvent) {
        let _ = self.sender.send(event);
    }

    pub fn calls(&self) -> Vec<FakeCall> {
        self.calls.lock().unwrap().clone()
    }

    pub fn take_calls(&self) -> Vec<FakeCall> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }

    fn record(&self, call: FakeCall) -> Result<()> {
        self.calls.lock().unwrap().push(call);
        Ok(())
    }

    fn record_source(&self, call: FakeCall, source: Option<&MediaSource>) -> Result<()> {
        let mut calls = self.calls.lock().unwrap();
        calls.push(call);
        calls.extend(source.and_then(|s| s.gain_db).map(FakeCall::Gain));
        Ok(())
    }
}

impl PlaybackEngine for FakeEngine {
    fn load(&self, source: &MediaSource, paused: bool) -> Result<()> {
        let url = source.url.to_string();
        self.record_source(FakeCall::Load { url, paused }, Some(source))
    }

    fn set_next(&self, source: Option<&MediaSource>, transition: Transition) -> Result<()> {
        let url = source.map(|s| s.url.to_string());
        self.record_source(FakeCall::SetNext(url, transition), source)
    }

    fn set_paused(&self, paused: bool) -> Result<()> {
        self.record(FakeCall::SetPaused(paused))
    }

    fn stop(&self) -> Result<()> {
        self.record(FakeCall::Stop)
    }

    fn seek(&self, position: Duration) -> Result<()> {
        self.record(FakeCall::Seek(position))
    }

    fn set_volume(&self, volume: f32) -> Result<()> {
        self.record(FakeCall::SetVolume(volume))
    }

    fn set_muted(&self, muted: bool) -> Result<()> {
        self.record(FakeCall::SetMuted(muted))
    }

    fn set_gain(&self, gain_db: Option<f32>) -> Result<()> {
        self.record(FakeCall::SetGain(gain_db))
    }

    fn devices(&self) -> Result<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn set_device(&self, name: Option<&str>) -> Result<()> {
        self.record(FakeCall::SetDevice(name.map(Into::into)))
    }

    fn events(&self) -> flume::Receiver<EngineEvent> {
        self.receiver.clone()
    }
}

/// A meter that knows how loud each song is. Songs it wasn't told about can't be measured.
#[derive(Default)]
pub struct FakeMeter {
    state: Mutex<MeterState>,
    released: Condvar,
}

#[derive(Default)]
struct MeterState {
    /// By the last part of the address.
    songs: HashMap<String, Loudness>,
    measured: Vec<String>,
    holding: bool,
}

impl FakeMeter {
    pub fn new<S: Into<String>>(songs: impl IntoIterator<Item = (S, f32)>) -> Self {
        let songs = songs
            .into_iter()
            .map(|(name, lufs)| (name.into(), Loudness { lufs, peak: 1.0 }))
            .collect();
        let state = MeterState {
            songs,
            ..MeterState::default()
        };
        Self {
            state: Mutex::new(state),
            released: Condvar::new(),
        }
    }

    /// While holding, songs take forever to measure.
    pub fn hold(&self, holding: bool) {
        self.state.lock().unwrap().holding = holding;
        self.released.notify_all();
    }

    /// Everything measured so far, in order.
    pub fn measured(&self) -> Vec<String> {
        self.state.lock().unwrap().measured.clone()
    }
}

impl LoudnessMeter for FakeMeter {
    fn measure(&self, source: &MediaSource, cancelled: &AtomicBool) -> Result<Loudness> {
        let mut state = self.state.lock().unwrap();
        while state.holding && !cancelled.load(Ordering::Relaxed) {
            state = self
                .released
                .wait_timeout(state, Duration::from_millis(5))
                .unwrap()
                .0;
        }
        let failed = |why: &str| EngineError::Command(why.into());
        if cancelled.load(Ordering::Relaxed) {
            return Err(failed("cancelled"));
        }
        let name = source.url.path().rsplit('/').next().unwrap_or_default();
        let loudness = state.songs.get(name).copied();
        state.measured.push(name.to_owned());
        loudness.ok_or_else(|| failed("unknown song"))
    }
}
