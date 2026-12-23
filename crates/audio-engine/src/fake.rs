//! A scriptable engine for tests: records every call and lets the test emit events.

use std::sync::Mutex;
use std::time::Duration;

use crate::{EngineEvent, MediaSource, PlaybackEngine, ReplayGainMode, Result, Transition};

#[derive(Debug, Clone, PartialEq)]
pub enum FakeCall {
    Load { url: String, paused: bool },
    SetNext(Option<String>, Transition),
    SetPaused(bool),
    Stop,
    Seek(Duration),
    SetVolume(f32),
    SetMuted(bool),
    SetReplayGain(ReplayGainMode),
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
}

impl PlaybackEngine for FakeEngine {
    fn load(&self, source: &MediaSource, paused: bool) -> Result<()> {
        self.record(FakeCall::Load {
            url: source.url.to_string(),
            paused,
        })
    }

    fn set_next(&self, source: Option<&MediaSource>, transition: Transition) -> Result<()> {
        self.record(FakeCall::SetNext(
            source.map(|s| s.url.to_string()),
            transition,
        ))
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

    fn set_replay_gain(&self, mode: ReplayGainMode) -> Result<()> {
        self.record(FakeCall::SetReplayGain(mode))
    }

    fn events(&self) -> flume::Receiver<EngineEvent> {
        self.receiver.clone()
    }
}
