//! Drives the real libmpv backend with generated WAV files and mpv's null audio output.
#![cfg(feature = "mpv")]

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use audio_engine::{
    EngineEvent, LoudnessMeter, MediaSource, MpvEngine, MpvMeter, MpvOptions, PlaybackEngine,
    Transition,
};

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
    engine
        .set_next(Some(&source(&second)), Transition::Gapless)
        .unwrap();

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

const FADE: Transition = Transition::Crossfade(Duration::from_millis(600));

/// The events that say where playback is, without positions and the like.
fn milestones(events: &[EngineEvent]) -> Vec<&EngineEvent> {
    events
        .iter()
        .filter(|event| {
            matches!(
                event,
                EngineEvent::Started
                    | EngineEvent::AdvancedToNext
                    | EngineEvent::Ended
                    | EngineEvent::Error(_)
            )
        })
        .collect()
}

/// Play `first`, crossfading into `second`, and return once the fade has begun.
fn into_a_fade(engine: &MpvEngine, first: &std::path::Path, second: &std::path::Path) {
    let events = engine.events();
    engine.load(&source(first), false).unwrap();
    engine.set_next(Some(&source(second)), FADE).unwrap();
    let seen = collect_until(&events, Duration::from_secs(10), |e| {
        *e == EngineEvent::AdvancedToNext
    });
    assert_eq!(
        milestones(&seen),
        [&EngineEvent::Started, &EngineEvent::AdvancedToNext],
        "events: {seen:?}"
    );
}

#[test]
fn crossfaded_songs_overlap() {
    let songs = ["fade-1.wav", "fade-2.wav", "fade-3.wav", "fade-4.wav"]
        .map(|name| source(&sine_wav(name, 1.5)));
    let engine = engine();
    let events = engine.events();
    let advanced = |e: &EngineEvent| *e == EngineEvent::AdvancedToNext;

    engine.load(&songs[0], false).unwrap();
    engine.set_next(Some(&songs[1]), FADE).unwrap();
    collect_until(&events, Duration::from_secs(10), |e| {
        *e == EngineEvent::Started
    });
    let start = std::time::Instant::now();
    collect_until(&events, Duration::from_secs(10), advanced);
    // Set while the first song is still fading out, so both players are busy.
    engine.set_next(Some(&songs[2]), FADE).unwrap();
    let second = collect_until(&events, Duration::from_secs(10), advanced);
    engine
        .set_next(Some(&songs[3]), Transition::Gapless)
        .unwrap();
    let rest = collect_until(&events, Duration::from_secs(10), |e| {
        *e == EngineEvent::Ended
    });

    // Six seconds of music with two overlaps of 0.6 s. The last two songs don't overlap.
    let took = start.elapsed().as_secs_f32();
    assert!((4.4..5.4).contains(&took), "took {took} s");
    // The new song counts from its beginning, and reports how long it is.
    let position = second.iter().find_map(|e| match e {
        EngineEvent::Position(position) => Some(*position),
        _ => None,
    });
    assert!(position.unwrap() < Duration::from_millis(500), "{second:?}");
    assert!(
        second.iter().any(|e| matches!(e, EngineEvent::Duration(_))),
        "{second:?}"
    );
    assert_eq!(
        milestones(&rest),
        [&EngineEvent::AdvancedToNext, &EngineEvent::Ended]
    );
}

#[test]
fn pausing_holds_a_fade() {
    let (first, second) = (sine_wav("hold-1.wav", 1.2), sine_wav("hold-2.wav", 1.2));
    let engine = engine();
    let events = engine.events();
    into_a_fade(&engine, &first, &second);

    engine.set_paused(true).unwrap();
    let paused = collect_until(&events, Duration::from_millis(900), |e| {
        *e == EngineEvent::Ended
    });
    assert!(milestones(&paused).is_empty(), "went on: {paused:?}");
    assert!(paused.contains(&EngineEvent::Paused(true)), "{paused:?}");

    engine.set_paused(false).unwrap();
    let rest = collect_until(&events, Duration::from_secs(10), |e| {
        *e == EngineEvent::Ended
    });
    assert_eq!(milestones(&rest), [&EngineEvent::Ended]);
}

#[test]
fn seeking_or_skipping_ends_a_fade() {
    let (first, second) = (sine_wav("cut-1.wav", 1.2), sine_wav("cut-2.wav", 2.0));
    let third = sine_wav("cut-3.wav", 0.8);
    let engine = engine();
    let events = engine.events();

    into_a_fade(&engine, &first, &second);
    engine.seek(Duration::from_millis(1500)).unwrap();
    let rest = collect_until(&events, Duration::from_secs(10), |e| {
        *e == EngineEvent::Ended
    });
    assert_eq!(milestones(&rest), [&EngineEvent::Ended]);

    into_a_fade(&engine, &first, &second);
    engine.load(&source(&third), false).unwrap();
    let rest = collect_until(&events, Duration::from_secs(10), |e| {
        *e == EngineEvent::Ended
    });
    assert_eq!(
        milestones(&rest),
        [&EngineEvent::Started, &EngineEvent::Ended]
    );

    into_a_fade(&engine, &first, &second);
    engine.stop().unwrap();
    let rest = collect_until(&events, Duration::from_millis(900), |_| false);
    assert!(milestones(&rest).is_empty(), "{rest:?}");
}

#[test]
fn seeking_into_the_fade_shortens_it() {
    let (first, second) = (sine_wav("late-1.wav", 3.0), sine_wav("late-2.wav", 0.8));
    let engine = engine();
    let events = engine.events();
    engine.load(&source(&first), false).unwrap();
    engine.set_next(Some(&source(&second)), FADE).unwrap();
    collect_until(
        &events,
        Duration::from_secs(10),
        |e| matches!(e, EngineEvent::Position(p) if *p > Duration::from_millis(100)),
    );

    engine.seek(Duration::from_millis(2800)).unwrap();
    let start = std::time::Instant::now();
    let rest = collect_until(&events, Duration::from_secs(10), |e| {
        *e == EngineEvent::Ended
    });
    assert_eq!(
        milestones(&rest),
        [&EngineEvent::AdvancedToNext, &EngineEvent::Ended]
    );
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn an_unplayable_song_does_not_stop_the_music() {
    let (first, last) = (sine_wav("bad-1.wav", 1.2), sine_wav("bad-3.wav", 0.8));
    let missing = first.with_file_name("not-there.wav");
    let engine = engine();
    let events = engine.events();
    engine.load(&source(&first), false).unwrap();
    engine.set_next(Some(&source(&missing)), FADE).unwrap();
    let seen = collect_until(&events, Duration::from_secs(10), |e| {
        *e == EngineEvent::AdvancedToNext
    });
    assert_eq!(
        milestones(&seen),
        [&EngineEvent::Started, &EngineEvent::AdvancedToNext]
    );

    // What the player does then: preload the song after it.
    engine.set_next(Some(&source(&last)), FADE).unwrap();
    let rest = collect_until(&events, Duration::from_secs(10), |e| {
        *e == EngineEvent::Ended
    });
    let rest = milestones(&rest);
    assert_eq!(rest.len(), 3, "{rest:?}");
    assert!(rest.iter().any(|e| matches!(e, EngineEvent::Error(_))));
    assert!(rest.contains(&&EngineEvent::AdvancedToNext));
    assert_eq!(rest.last(), Some(&&EngineEvent::Ended));
}

#[test]
fn an_unplayable_song_is_reported() {
    let missing = sine_wav("missing-1.wav", 0.1).with_file_name("not-there-either.wav");
    let engine = engine();
    engine.load(&source(&missing), false).unwrap();
    let seen = collect_until(&engine.events(), Duration::from_secs(10), |e| {
        matches!(e, EngineEvent::Error(_))
    });
    assert!(
        matches!(seen.last(), Some(EngineEvent::Error(_))),
        "{seen:?}"
    );
}

fn measure(source: &MediaSource) -> audio_engine::Result<audio_engine::Loudness> {
    MpvMeter.measure(source, &AtomicBool::new(false))
}

#[test]
fn measures_a_song_without_playing_it() {
    let path = sine_wav("loudness.wav", 30.0);
    let begun = std::time::Instant::now();
    let loudness = measure(&source(&path)).unwrap();
    assert!(
        begun.elapsed() < Duration::from_secs(10),
        "not in real time"
    );
    // 8000 of 32768 is -12.2 dB. A 440 Hz tone at 0 dB on one channel is about -3.7 LUFS.
    assert!((loudness.peak - 0.244).abs() < 0.002, "{loudness:?}");
    assert!((loudness.lufs + 16.0).abs() < 1.0, "{loudness:?}");
}

#[test]
fn only_whole_songs_are_measured() {
    let path = sine_wav("half.wav", 10.0);
    let whole = MediaSource {
        duration_hint: Some(Duration::from_secs(10)),
        ..source(&path)
    };
    measure(&whole).unwrap();
    let half = MediaSource {
        duration_hint: Some(Duration::from_secs(20)),
        ..source(&path)
    };
    measure(&half).unwrap_err();
    measure(&source(&path.with_file_name("missing.wav"))).unwrap_err();
    MpvMeter
        .measure(&whole, &AtomicBool::new(true))
        .unwrap_err();
}

#[test]
fn plays_on_when_the_chosen_device_is_missing() {
    let song = sine_wav("device.wav", 1.0);
    let missing = "nothing/like-this";
    let engine = MpvEngine::new(MpvOptions {
        audio_output: Some("null".into()),
        audio_device: Some(missing.into()),
        ..MpvOptions::default()
    })
    .unwrap();
    let listed = engine.devices().unwrap();
    assert!(
        listed.iter().all(|d| d.name != missing && d.name != "auto"),
        "{listed:?}"
    );

    let events = engine.events();
    engine.load(&source(&song), false).unwrap();
    let seen = collect_until(
        &events,
        Duration::from_secs(10),
        |e| matches!(e, EngineEvent::Position(at) if at.as_millis() > 200),
    );
    engine.set_device(None).unwrap();
    engine.set_device(Some(missing)).unwrap();
    let rest = collect_until(&events, Duration::from_secs(10), |e| {
        *e == EngineEvent::Ended
    });
    assert_eq!(rest.last(), Some(&EngineEvent::Ended), "{seen:?} {rest:?}");
    let failed = |e: &EngineEvent| matches!(e, EngineEvent::Error(_));
    assert!(!seen.iter().chain(&rest).any(failed), "{seen:?} {rest:?}");
}
