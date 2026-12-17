//! Drives the real libmpv backend with generated WAV files and mpv's null audio output.
#![cfg(feature = "mpv")]

use std::path::PathBuf;
use std::time::Duration;

use audio_engine::{EngineEvent, MediaSource, MpvEngine, MpvOptions, PlaybackEngine};

/// Write a mono 16-bit sine wave WAV and return its path.
fn sine_wav(name: &str, seconds: f32) -> PathBuf {
    let rate = 8_000u32;
    let samples = (rate as f32 * seconds) as u32;
    let mut data = Vec::with_capacity(44 + samples as usize * 2);
    let data_len = samples * 2;
    data.extend_from_slice(b"RIFF");
    data.extend_from_slice(&(36 + data_len).to_le_bytes());
    data.extend_from_slice(b"WAVEfmt ");
    data.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    data.extend_from_slice(&1u16.to_le_bytes()); // PCM
    data.extend_from_slice(&1u16.to_le_bytes()); // mono
    data.extend_from_slice(&rate.to_le_bytes());
    data.extend_from_slice(&(rate * 2).to_le_bytes()); // byte rate
    data.extend_from_slice(&2u16.to_le_bytes()); // block align
    data.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    data.extend_from_slice(b"data");
    data.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..samples {
        let t = i as f32 / rate as f32;
        let sample = ((t * 440.0 * std::f32::consts::TAU).sin() * 8_000.0) as i16;
        data.extend_from_slice(&sample.to_le_bytes());
    }

    let dir = std::env::temp_dir().join(format!("audio-engine-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, data).unwrap();
    path
}

fn source(path: &std::path::Path) -> MediaSource {
    MediaSource::from_url(url::Url::from_file_path(path).unwrap())
}

/// Collect events until `stop` matches or the timeout passes.
fn collect_until(
    events: &flume::Receiver<EngineEvent>,
    timeout: Duration,
    stop: impl Fn(&EngineEvent) -> bool,
) -> Vec<EngineEvent> {
    let deadline = std::time::Instant::now() + timeout;
    let mut seen = Vec::new();
    while let Ok(event) = events.recv_deadline(deadline) {
        let done = stop(&event);
        seen.push(event);
        if done {
            break;
        }
    }
    seen
}

fn engine() -> MpvEngine {
    MpvEngine::new(MpvOptions {
        audio_output: Some("null".into()),
        ..MpvOptions::default()
    })
    .expect("libmpv should start")
}

#[test]
fn plays_then_advances_gaplessly_then_ends() {
    let first = sine_wav("first.wav", 0.6);
    let second = sine_wav("second.wav", 0.6);
    let engine = engine();
    let events = engine.events();

    engine.load(&source(&first), false).unwrap();
    engine.set_next(Some(&source(&second))).unwrap();

    let seen = collect_until(&events, Duration::from_secs(10), |e| {
        *e == EngineEvent::Ended
    });
    let milestones: Vec<_> = seen
        .iter()
        .filter(|e| {
            matches!(
                e,
                EngineEvent::Started | EngineEvent::AdvancedToNext | EngineEvent::Ended
            )
        })
        .collect();
    assert_eq!(
        milestones,
        [
            &EngineEvent::Started,
            &EngineEvent::AdvancedToNext,
            &EngineEvent::Ended
        ],
        "all events: {seen:?}"
    );
    assert!(
        seen.iter()
            .any(|e| matches!(e, EngineEvent::Duration(d) if d.as_millis() > 500)),
        "duration reported: {seen:?}"
    );
}

#[test]
fn replacing_the_track_does_not_report_ended() {
    let first = sine_wav("long.wav", 3.0);
    let second = sine_wav("short.wav", 0.3);
    let engine = engine();
    let events = engine.events();

    engine.load(&source(&first), false).unwrap();
    collect_until(&events, Duration::from_secs(5), |e| {
        *e == EngineEvent::Started
    });

    // Skipping to another track mid-play stops the first one; that's not "the queue ended".
    engine.load(&source(&second), false).unwrap();
    let seen = collect_until(&events, Duration::from_secs(5), |e| {
        *e == EngineEvent::Ended
    });
    let started = seen.iter().filter(|e| **e == EngineEvent::Started).count();
    let ended = seen.iter().filter(|e| **e == EngineEvent::Ended).count();
    assert_eq!((started, ended), (1, 1), "events: {seen:?}");
}

#[test]
fn pause_and_seek_are_reported() {
    let path = sine_wav("pause.wav", 3.0);
    let engine = engine();
    let events = engine.events();

    engine.load(&source(&path), true).unwrap();
    let seen = collect_until(&events, Duration::from_secs(5), |e| {
        *e == EngineEvent::Started
    });
    assert!(seen.contains(&EngineEvent::Started));

    engine.seek(Duration::from_millis(1500)).unwrap();
    engine.set_paused(false).unwrap();
    let seen = collect_until(
        &events,
        Duration::from_secs(5),
        |e| matches!(e, EngineEvent::Position(p) if *p >= Duration::from_millis(1500)),
    );
    assert!(
        seen.contains(&EngineEvent::Paused(false)),
        "events: {seen:?}"
    );
}
