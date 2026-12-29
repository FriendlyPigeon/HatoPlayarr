//! The controller against a scripted engine and an in-memory library.

use std::sync::Arc;
use std::time::Duration;

use audio_engine::fake::{FakeCall, FakeEngine, FakeMeter};
use audio_engine::{EngineEvent, Transition};
use music_core::memory::MemoryLibrary;
use music_core::{LibraryProvider, Mbid, Song, SongId};
use player::{
    AutoDjSettings, Crossfade, Gap, LevelStore, Origin, PlaybackStatus, PlayerCommand,
    PlayerConfig, PlayerEvent, PlayerHandle, PlayerSnapshot, Queue, Repeat, Sleep, SleepTimer,
    WaitingAlbum, When,
};

struct Harness {
    engine: Arc<FakeEngine>,
    meter: Arc<FakeMeter>,
    library: Arc<MemoryLibrary>,
    player: PlayerHandle,
}

fn harness(library: MemoryLibrary, config: PlayerConfig) -> Harness {
    measuring_harness(library, config, FakeMeter::default())
}

fn measuring_harness(library: MemoryLibrary, config: PlayerConfig, meter: FakeMeter) -> Harness {
    let engine = Arc::new(FakeEngine::new());
    let meter = Arc::new(meter);
    let library = Arc::new(library);
    let player = player::spawn(
        engine.clone(),
        meter.clone(),
        library.clone() as Arc<dyn LibraryProvider>,
        None,
        config,
    );
    Harness {
        engine,
        meter,
        library,
        player,
    }
}

/// Wait until the snapshot satisfies `check`.
async fn until(
    player: &PlayerHandle,
    check: impl Fn(&PlayerSnapshot) -> bool,
) -> Arc<PlayerSnapshot> {
    let mut watch = player.watch();
    let result = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            {
                let snapshot = watch.borrow_and_update().clone();
                if check(&snapshot) {
                    return snapshot;
                }
            }
            watch.changed().await.expect("controller stopped");
        }
    })
    .await;
    result.unwrap_or_else(|_| panic!("timed out; last snapshot: {:?}", player.snapshot()))
}

fn current_title(snapshot: &PlayerSnapshot) -> Option<String> {
    snapshot.current_song().map(|song| song.title.clone())
}

fn loads_and_preloads(calls: &[FakeCall]) -> Vec<String> {
    calls
        .iter()
        .filter_map(|call| match call {
            FakeCall::Load { url, .. } => Some(format!("load {}", url.rsplit('/').next()?)),
            FakeCall::SetNext(Some(url), _) => Some(format!("next {}", url.rsplit('/').next()?)),
            FakeCall::SetNext(None, _) => Some("next -".into()),
            _ => None,
        })
        .collect()
}

fn album(library: &MemoryLibrary) -> Vec<music_core::Song> {
    library.songs.clone()
}

#[tokio::test]
async fn play_now_loads_and_preloads_then_advances_gaplessly() {
    let h = harness(
        MemoryLibrary::generate(1, 1, 3, &["Rock"]),
        PlayerConfig::default(),
    );
    let mut events = h.player.subscribe();

    h.player.send(PlayerCommand::PlayNow {
        songs: album(&h.library),
        start: 0,
    });
    until(&h.player, |s| s.status == PlaybackStatus::Playing).await;
    assert_eq!(
        loads_and_preloads(&h.engine.take_calls()),
        ["load so1.1.1", "next so1.1.2"]
    );

    h.engine.emit(EngineEvent::AdvancedToNext);
    let snapshot = until(&h.player, |s| s.queue.current_index() == Some(1)).await;
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.1.2"));
    assert_eq!(snapshot.status, PlaybackStatus::Playing);
    assert_eq!(loads_and_preloads(&h.engine.take_calls()), ["next so1.1.3"]);

    // The last track: the engine used up its preload and there is nothing new to set.
    h.engine.emit(EngineEvent::AdvancedToNext);
    until(&h.player, |s| s.queue.current_index() == Some(2)).await;
    assert!(loads_and_preloads(&h.engine.take_calls()).is_empty());
    h.engine.emit(EngineEvent::Ended);
    let snapshot = until(&h.player, |s| s.status == PlaybackStatus::Stopped).await;
    assert_eq!(
        snapshot.queue.current_index(),
        Some(2),
        "stays on the last track"
    );

    let mut changed = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let PlayerEvent::TrackChanged(Some(item)) = event {
            changed.push(item.song().unwrap().title.clone());
        }
    }
    assert_eq!(changed, ["Song 1.1.1", "Song 1.1.2", "Song 1.1.3"]);
}

#[tokio::test]
async fn previous_restarts_after_three_seconds_else_goes_back() {
    let h = harness(
        MemoryLibrary::generate(1, 1, 3, &["Rock"]),
        PlayerConfig::default(),
    );
    h.player.send(PlayerCommand::PlayNow {
        songs: album(&h.library),
        start: 1,
    });
    until(&h.player, |s| s.status == PlaybackStatus::Playing).await;

    h.engine
        .emit(EngineEvent::Position(Duration::from_secs(10)));
    h.player.send(PlayerCommand::Previous);
    h.player.send(PlayerCommand::Previous);
    let snapshot = until(&h.player, |s| s.queue.current_index() == Some(0)).await;
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.1.1"));

    let calls = h.engine.take_calls();
    assert!(
        calls.contains(&FakeCall::Seek(Duration::ZERO)),
        "first press restarts: {calls:?}"
    );
    assert!(loads_and_preloads(&calls).contains(&"load so1.1.1".to_owned()));
}

#[tokio::test]
async fn removing_the_current_track_plays_the_next_one() {
    let h = harness(
        MemoryLibrary::generate(1, 1, 3, &["Rock"]),
        PlayerConfig::default(),
    );
    h.player.send(PlayerCommand::PlayNow {
        songs: album(&h.library),
        start: 0,
    });
    let snapshot = until(&h.player, |s| s.status == PlaybackStatus::Playing).await;
    let current = snapshot.current().unwrap().uid;
    h.engine.take_calls();

    h.player.send(PlayerCommand::Remove(vec![current]));
    let snapshot = until(&h.player, |s| s.queue.len() == 2).await;
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.1.2"));
    assert_eq!(
        loads_and_preloads(&h.engine.take_calls()),
        ["load so1.1.2", "next so1.1.3"]
    );
}

#[tokio::test]
async fn repeat_one_preloads_the_same_track_again() {
    let h = harness(
        MemoryLibrary::generate(1, 1, 2, &["Rock"]),
        PlayerConfig::default(),
    );
    h.player.send(PlayerCommand::SetRepeat(Repeat::One));
    h.player.send(PlayerCommand::PlayNow {
        songs: album(&h.library),
        start: 0,
    });
    until(&h.player, |s| s.status == PlaybackStatus::Playing).await;
    assert_eq!(
        loads_and_preloads(&h.engine.take_calls()),
        ["load so1.1.1", "next so1.1.1"]
    );

    h.engine.emit(EngineEvent::AdvancedToNext);
    // Each repeat consumes the preload, so it must be set again.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(loads_and_preloads(&h.engine.take_calls()), ["next so1.1.1"]);
    assert_eq!(h.player.snapshot().queue.current_index(), Some(0));
}

#[tokio::test]
async fn auto_dj_tops_up_the_queue_near_the_end() {
    let config = PlayerConfig {
        auto_dj: AutoDjSettings {
            enabled: true,
            timing: 2,
            item_count: 4,
            ..AutoDjSettings::default()
        },
        ..PlayerConfig::default()
    };
    let h = harness(MemoryLibrary::generate(3, 2, 4, &["Rock"]), config);
    let mut events = h.player.subscribe();
    let first_two: Vec<_> = h.library.songs[..2].to_vec();

    h.player.send(PlayerCommand::PlayNow {
        songs: first_two,
        start: 0,
    });
    let snapshot = until(&h.player, |s| s.queue.len() == 6).await;

    let items = snapshot.queue.items();
    assert!(items[..2].iter().all(|i| i.origin == Origin::User));
    assert!(items[2..].iter().all(|i| i.origin == Origin::AutoDj));
    let mut ids: Vec<&SongId> = snapshot.queue.songs().map(|song| &song.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 6, "no duplicates");

    let added = loop {
        match tokio::time::timeout(Duration::from_secs(1), events.recv()).await {
            Ok(Ok(PlayerEvent::AutoDjAdded { count, .. })) => break count,
            Ok(Ok(_)) => continue,
            other => panic!("no AutoDjAdded event: {other:?}"),
        }
    };
    assert_eq!(added, 4);

    // The new items are preloaded once they follow the current track.
    h.engine.emit(EngineEvent::AdvancedToNext);
    let snapshot = until(&h.player, |s| s.queue.current_index() == Some(1)).await;
    let next = &snapshot.queue.items()[2].song().unwrap().id;
    let calls = loads_and_preloads(&h.engine.calls());
    assert!(calls.contains(&format!("next {next}")), "{calls:?}");
}

#[tokio::test]
async fn auto_dj_does_nothing_when_disabled() {
    let h = harness(
        MemoryLibrary::generate(3, 2, 4, &["Rock"]),
        PlayerConfig::default(),
    );
    h.player.send(PlayerCommand::PlayNow {
        songs: h.library.songs[..1].to_vec(),
        start: 0,
    });
    until(&h.player, |s| s.status == PlaybackStatus::Playing).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(h.player.snapshot().queue.len(), 1);
}

#[tokio::test]
async fn scrobbles_now_playing_and_submission() {
    let h = harness(
        MemoryLibrary::generate(1, 1, 1, &["Rock"]),
        PlayerConfig::default(),
    );
    h.player.send(PlayerCommand::PlayNow {
        songs: album(&h.library),
        start: 0,
    });
    until(&h.player, |s| s.status == PlaybackStatus::Playing).await;
    h.engine.emit(EngineEvent::Started);
    // 180 s song: counts after 90 s of listening.
    for second in 0..=91 {
        h.engine
            .emit(EngineEvent::Position(Duration::from_secs(second)));
    }
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(
        h.library.scrobbles(),
        [
            (SongId::from("so1.1.1"), false),
            (SongId::from("so1.1.1"), true)
        ]
    );
}

#[tokio::test]
async fn shuffle_keeps_the_current_track_and_preloads_the_new_next() {
    let h = harness(
        MemoryLibrary::generate(1, 2, 10, &["Rock"]),
        PlayerConfig::default(),
    );
    h.player.send(PlayerCommand::PlayNow {
        songs: album(&h.library),
        start: 0,
    });
    until(&h.player, |s| s.status == PlaybackStatus::Playing).await;
    h.engine.take_calls();

    h.player.send(PlayerCommand::SetShuffle(true));
    let snapshot = until(&h.player, |s| s.queue.is_shuffled()).await;
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.1.1"));
    let next = &snapshot.queue.items()[1].song().unwrap().id;
    let calls = loads_and_preloads(&h.engine.take_calls());
    if next.as_str() != "so1.1.2" {
        assert_eq!(calls, [format!("next {next}")]);
    }
}

// --- Radio ---

fn radio(h: &Harness, song: &str) -> PlayerCommand {
    PlayerCommand::StartRadio {
        seed: Box::new(h.library.song_by_id(song)),
        name: "Test".into(),
    }
}

/// How many songs the radio got.
async fn radio_ready(events: &mut tokio::sync::broadcast::Receiver<PlayerEvent>) -> usize {
    let found = async {
        loop {
            if let Ok(PlayerEvent::RadioReady { name, count }) = events.recv().await {
                assert_eq!(name, "Test");
                return count;
            }
        }
    };
    let found = tokio::time::timeout(Duration::from_secs(2), found).await;
    found.expect("no radio")
}

#[tokio::test]
async fn a_radio_takes_over_the_queue() {
    // Auto DJ is on, but the radio's own songs are enough.
    let config = PlayerConfig {
        auto_dj: AutoDjSettings {
            enabled: true,
            ..AutoDjSettings::default()
        },
        ..PlayerConfig::default()
    };
    let h = harness(MemoryLibrary::generate(3, 2, 4, &["Rock"]), config);
    let mut events = h.player.subscribe();
    h.player.send(PlayerCommand::PlayNow {
        songs: h.library.songs[..5].to_vec(),
        start: 0,
    });
    until(&h.player, |s| s.status == PlaybackStatus::Playing).await;
    h.engine.take_calls();

    h.player.send(radio(&h, "so2.1.1"));
    let added = radio_ready(&mut events).await;
    assert_eq!(added, 22, "all but this one and the one that just played");
    let snapshot = h.player.snapshot();
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 2.1.1"));
    assert_eq!(snapshot.queue.current_index(), Some(0));
    assert_eq!(snapshot.queue.len(), 23);
    let items = snapshot.queue.items();
    assert!(items.iter().all(|item| item.origin == Origin::User));
    assert_eq!(
        loads_and_preloads(&h.engine.take_calls())[0],
        "load so2.1.1"
    );
}

#[tokio::test]
async fn a_radio_of_the_playing_song_lets_it_play_on() {
    let h = harness(
        MemoryLibrary::generate(3, 1, 4, &["Rock"]),
        PlayerConfig::default(),
    );
    let mut events = h.player.subscribe();
    h.player.send(PlayerCommand::PlayNow {
        songs: h.library.songs[..4].to_vec(),
        start: 1,
    });
    h.player.send(PlayerCommand::Pause);
    until(&h.player, |s| s.status == PlaybackStatus::Paused).await;
    h.engine.take_calls();

    h.player.send(radio(&h, "so1.1.2"));
    assert_eq!(radio_ready(&mut events).await, 11);
    let snapshot = h.player.snapshot();
    assert_eq!(snapshot.status, PlaybackStatus::Playing);
    assert_eq!(snapshot.queue.current_index(), Some(0));
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.1.2"));
    let calls = h.engine.take_calls();
    assert!(
        !calls.iter().any(|c| matches!(c, FakeCall::Load { .. })),
        "started over: {calls:?}"
    );
}

#[tokio::test]
async fn a_radio_that_was_replaced_adds_nothing() {
    let h = harness(
        MemoryLibrary::generate(3, 1, 4, &["Rock"]),
        PlayerConfig::default(),
    );
    h.player.send(radio(&h, "so1.1.1"));
    h.player.send(PlayerCommand::PlayNow {
        songs: h.library.songs[4..6].to_vec(),
        start: 0,
    });
    until(&h.player, |s| {
        current_title(s).as_deref() == Some("Song 2.1.1")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(h.player.snapshot().queue.len(), 2);
}

// --- Albums that aren't in the library yet ---

/// Two songs of album 1 playing, and album 2 (songs `so1.2.*`) to wait for.
async fn waiting(when: When, config: PlayerConfig) -> Harness {
    let h = harness(MemoryLibrary::generate(1, 2, 2, &["Rock"]), config);
    h.player.send(PlayerCommand::PlayNow {
        songs: h.library.songs[..2].to_vec(),
        start: 0,
    });
    h.player.send(wait(when));
    until(&h.player, |s| s.queue.len() >= 3).await;
    h.engine.take_calls();
    h
}

fn wait(when: When) -> PlayerCommand {
    PlayerCommand::Wait(WaitingAlbum {
        mbid: Mbid::new("rg"),
        artist_mbid: None,
        title: "Album 1.2".into(),
        artist: "Artist 1".into(),
        year: None,
        when,
        requested_at: 0,
    })
}

fn arrived(h: &Harness) -> PlayerCommand {
    PlayerCommand::Arrived {
        album: Mbid::new("rg"),
        songs: h.library.songs[2..].to_vec(),
    }
}

async fn all_arrived(h: &Harness) -> Arc<PlayerSnapshot> {
    until(&h.player, |s| s.queue.waiting().is_empty()).await
}

fn ids(snapshot: &PlayerSnapshot) -> Vec<&str> {
    snapshot
        .queue
        .songs()
        .map(|song| song.id.as_str())
        .collect()
}

/// Whether the last thing loaded was loaded paused.
fn loaded_paused(calls: &[FakeCall]) -> Option<bool> {
    calls.iter().rev().find_map(|call| match call {
        FakeCall::Load { paused, .. } => Some(*paused),
        _ => None,
    })
}

#[tokio::test]
async fn an_album_to_play_now_interrupts_and_the_queue_goes_on_after_it() {
    let h = waiting(When::Now, PlayerConfig::default()).await;
    h.player.send(arrived(&h));
    let snapshot = all_arrived(&h).await;
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.2.1"));
    assert_eq!(snapshot.status, PlaybackStatus::Playing);
    assert_eq!(ids(&snapshot), ["so1.1.1", "so1.2.1", "so1.2.2", "so1.1.2"]);
    assert_eq!(
        loads_and_preloads(&h.engine.take_calls()),
        ["load so1.2.1", "next so1.2.2"]
    );
}

#[tokio::test]
async fn an_album_to_play_now_stays_paused_if_playback_is() {
    let h = waiting(When::Now, PlayerConfig::default()).await;
    h.player.send(PlayerCommand::Pause);
    h.player.send(arrived(&h));
    let snapshot = all_arrived(&h).await;
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.2.1"));
    assert_eq!(snapshot.status, PlaybackStatus::Paused);
    assert_eq!(loaded_paused(&h.engine.take_calls()), Some(true));
}

#[tokio::test]
async fn an_album_to_play_next_replaces_the_preloaded_song() {
    let h = waiting(When::Next, PlayerConfig::default()).await;
    h.player.send(arrived(&h));
    let snapshot = all_arrived(&h).await;
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.1.1"));
    assert_eq!(ids(&snapshot), ["so1.1.1", "so1.2.1", "so1.2.2", "so1.1.2"]);
    assert_eq!(loads_and_preloads(&h.engine.take_calls()), ["next so1.2.1"]);
}

#[tokio::test]
async fn waiting_albums_are_skipped_and_never_played() {
    let h = waiting(When::Next, PlayerConfig::default()).await;
    h.engine.emit(EngineEvent::AdvancedToNext);
    let snapshot = until(&h.player, |s| s.queue.current_index() == Some(1)).await;
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.1.2"));
    assert!(snapshot.queue.items()[2].waiting().is_some());
    // Nothing playable is left: pressing next stays put, and so does playing the row itself.
    let row = snapshot.queue.items()[2].uid;
    h.engine.take_calls();
    h.player.send(PlayerCommand::Next);
    h.player.send(PlayerCommand::JumpTo(row));
    h.player.send(PlayerCommand::SetVolume(0.5));
    until(&h.player, |s| s.volume == 0.5).await;
    assert_eq!(loaded_paused(&h.engine.take_calls()), None);
}

#[tokio::test]
async fn playback_goes_on_by_itself_after_running_out() {
    for when in [When::Next, When::InPlace] {
        let h = waiting(when, PlayerConfig::default()).await;
        h.engine.emit(EngineEvent::AdvancedToNext);
        h.engine.emit(EngineEvent::Ended);
        until(&h.player, |s| s.status == PlaybackStatus::Stopped).await;
        h.player.send(arrived(&h));
        let snapshot = all_arrived(&h).await;
        assert_eq!(snapshot.status, PlaybackStatus::Playing, "{when:?}");
        assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.2.1"));
    }
}

#[tokio::test]
async fn stopping_or_pausing_keeps_an_arriving_album_quiet() {
    for command in [PlayerCommand::Stop, PlayerCommand::Pause] {
        let h = waiting(When::Next, PlayerConfig::default()).await;
        h.engine.emit(EngineEvent::AdvancedToNext);
        h.engine.emit(EngineEvent::Ended);
        until(&h.player, |s| s.status == PlaybackStatus::Stopped).await;
        h.player.send(command.clone());
        h.player.send(arrived(&h));
        let snapshot = all_arrived(&h).await;
        assert_eq!(snapshot.status, PlaybackStatus::Stopped, "{command:?}");
        assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.1.2"));
    }
}

#[tokio::test]
async fn with_nothing_playing_only_an_album_to_play_now_starts() {
    for (when, status) in [
        (When::Now, PlaybackStatus::Playing),
        (When::Next, PlaybackStatus::Stopped),
        (When::InPlace, PlaybackStatus::Stopped),
    ] {
        let h = harness(
            MemoryLibrary::generate(1, 2, 2, &["Rock"]),
            PlayerConfig::default(),
        );
        h.player.send(wait(when));
        h.player.send(arrived(&h));
        let snapshot = until(&h.player, |s| s.queue.has_songs()).await;
        assert_eq!(snapshot.status, status, "{when:?}");
        // The queue is there to be played either way.
        h.player.send(PlayerCommand::Play);
        let snapshot = until(&h.player, |s| s.status == PlaybackStatus::Playing).await;
        assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.2.1"));
    }
}

#[tokio::test]
async fn a_restored_queue_makes_no_sound_by_itself() {
    // One with a song that was playing, and one with only the waiting album.
    for songs in [2, 0] {
        let h = harness(
            MemoryLibrary::generate(1, 2, 2, &["Rock"]),
            PlayerConfig::default(),
        );
        let mut queue = Queue::new();
        queue.replace(h.library.songs[..songs].to_vec(), 0);
        let PlayerCommand::Wait(album) = wait(When::Now) else {
            unreachable!()
        };
        queue.wait(album);
        h.player.send(PlayerCommand::Restore {
            queue,
            position: Duration::ZERO,
        });
        until(&h.player, |s| {
            !s.queue.waiting().is_empty() && s.holds_arrivals()
        })
        .await;
        h.player.send(arrived(&h));
        let snapshot = until(&h.player, |s| {
            s.queue.has_songs() && s.queue.waiting().is_empty()
        })
        .await;
        assert_eq!(snapshot.status, PlaybackStatus::Paused);
        assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.2.1"));
        assert_eq!(loaded_paused(&h.engine.take_calls()), Some(true));
    }
}

#[tokio::test]
async fn auto_dj_tops_up_while_an_album_is_waiting() {
    let config = PlayerConfig {
        auto_dj: AutoDjSettings {
            enabled: true,
            timing: 2,
            item_count: 2,
            ..AutoDjSettings::default()
        },
        ..PlayerConfig::default()
    };
    let h = harness(MemoryLibrary::generate(3, 2, 4, &["Rock"]), config);
    h.player.send(wait(When::InPlace));
    let one: Vec<Song> = h.library.songs[..1].to_vec();
    h.player.send(PlayerCommand::PlayNow {
        songs: one,
        start: 0,
    });
    let snapshot = until(&h.player, |s| s.queue.remaining() >= 2).await;
    let items = snapshot.queue.items();
    assert!(
        items[1].waiting().is_some(),
        "still ahead of what was added"
    );
    assert_eq!(items[2].origin, Origin::AutoDj);
}

/// The songs preloaded, and how the engine is to get to them.
fn transitions(calls: &[FakeCall]) -> Vec<(String, Transition)> {
    calls
        .iter()
        .filter_map(|call| match call {
            FakeCall::SetNext(Some(url), transition) => {
                Some((url.rsplit('/').next()?.to_owned(), *transition))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn crossfade_can_leave_albums_alone() {
    let fade = Transition::Crossfade(Duration::from_secs(5));
    let crossfade = |within_albums| {
        Some(Crossfade {
            length: Duration::from_secs(5),
            within_albums,
        })
    };
    let h = harness(
        MemoryLibrary::generate(1, 2, 2, &["Rock"]),
        PlayerConfig {
            crossfade: crossfade(false),
            ..PlayerConfig::default()
        },
    );
    h.player.send(PlayerCommand::PlayNow {
        songs: album(&h.library),
        start: 0,
    });
    until(&h.player, |s| s.status == PlaybackStatus::Playing).await;
    h.engine.emit(EngineEvent::AdvancedToNext);
    until(&h.player, |s| s.queue.current_index() == Some(1)).await;
    assert_eq!(
        transitions(&h.engine.take_calls()),
        [
            ("so1.1.2".to_owned(), Transition::Gapless),
            ("so1.2.1".to_owned(), fade)
        ]
    );

    // Turning it off and on applies to the song that's playing.
    h.player.send(PlayerCommand::SetCrossfade(None));
    h.player.send(PlayerCommand::SetCrossfade(crossfade(false)));
    // The same again changes nothing, and neither do edits further down the queue.
    h.player.send(PlayerCommand::SetCrossfade(crossfade(false)));
    h.player
        .send(PlayerCommand::AddLast(h.library.songs[..1].to_vec()));
    until(&h.player, |s| s.queue.len() == 5).await;
    assert_eq!(
        transitions(&h.engine.take_calls()),
        [
            ("so1.2.1".to_owned(), Transition::Gapless),
            ("so1.2.1".to_owned(), fade)
        ]
    );

    // Editing the queue changes what comes next, and with it how to get there.
    let next = h.player.snapshot().queue.items()[2].uid;
    h.player.send(PlayerCommand::Remove(vec![next]));
    until(&h.player, |s| s.queue.len() == 4).await;
    assert_eq!(
        transitions(&h.engine.take_calls()),
        [("so1.2.2".to_owned(), fade)]
    );
}

#[tokio::test]
async fn crossfade_works_within_an_album() {
    let crossfade = Crossfade {
        length: Duration::from_secs(5),
        within_albums: true,
    };
    let h = harness(
        MemoryLibrary::generate(1, 1, 3, &["Rock"]),
        PlayerConfig {
            crossfade: Some(crossfade),
            ..PlayerConfig::default()
        },
    );
    h.player.send(PlayerCommand::PlayNow {
        songs: album(&h.library),
        start: 0,
    });
    until(&h.player, |s| s.status == PlaybackStatus::Playing).await;
    // Leaving albums alone from now on counts for the song that's playing.
    h.player.send(PlayerCommand::SetCrossfade(Some(Crossfade {
        within_albums: false,
        ..crossfade
    })));
    h.player.send(PlayerCommand::SetVolume(0.5));
    until(&h.player, |s| s.volume == 0.5).await;
    assert_eq!(
        transitions(&h.engine.take_calls()),
        [
            (
                "so1.1.2".to_owned(),
                Transition::Crossfade(Duration::from_secs(5))
            ),
            ("so1.1.2".to_owned(), Transition::Gapless)
        ]
    );
}

/// Two albums of two songs: a loud and a quiet one each.
const LOUDNESS: [(&str, f32); 4] = [
    ("so1.1.1", -8.0),
    ("so1.1.2", -28.0),
    ("so1.2.1", -10.0),
    ("so1.2.2", -9.0),
];

fn even_volume(meter: FakeMeter) -> (Harness, LevelStore) {
    let levels = LevelStore::default();
    let config = PlayerConfig {
        even_volume: true,
        levels: levels.clone(),
        ..PlayerConfig::default()
    };
    let library = MemoryLibrary::generate(1, 2, 2, &["Rock"]);
    (measuring_harness(library, config, meter), levels)
}

/// Every song or preload the engine got, with its gain in whole dB.
fn gains(calls: &[FakeCall]) -> Vec<(String, Option<i32>)> {
    let mut gains: Vec<(String, Option<i32>)> = Vec::new();
    for call in calls {
        match call {
            FakeCall::Load { url, .. } | FakeCall::SetNext(Some(url), _) => {
                gains.push((url.rsplit('/').next().unwrap().to_owned(), None));
            }
            FakeCall::Gain(db) => gains.last_mut().unwrap().1 = Some(db.round() as i32),
            _ => {}
        }
    }
    gains
}

fn gain(song: &str, db: i32) -> (String, Option<i32>) {
    (song.to_owned(), Some(db))
}

/// Wait until `check` holds for something that isn't in the snapshot.
async fn eventually(what: &str, check: impl Fn() -> bool) {
    for _ in 0..400 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("timed out waiting until {what}");
}

#[tokio::test]
async fn songs_are_measured_before_they_play() {
    let (h, levels) = even_volume(FakeMeter::new(LOUDNESS));
    // From different albums, so each has its own level.
    h.player.send(PlayerCommand::PlayNow {
        songs: vec![
            h.library.song_by_id("so1.1.1"),
            h.library.song_by_id("so1.2.1"),
        ],
        start: 0,
    });
    eventually("both are measured", || levels.measured() == 2).await;
    eventually("the next one is known", || {
        gains(&h.engine.calls()).last() == Some(&gain("so1.2.1", -4))
    })
    .await;
    // The first one went to the engine once, at the right level.
    assert_eq!(gains(&h.engine.calls())[0], gain("so1.1.1", -6));
    let loads = |c: &&FakeCall| matches!(c, FakeCall::Load { .. });
    assert_eq!(h.engine.calls().iter().filter(loads).count(), 1);
    assert!(
        !h.engine
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::SetGain(_)))
    );
    assert_eq!(h.meter.measured(), ["so1.1.1", "so1.2.1"]);
}

#[tokio::test]
async fn albums_in_order_are_levelled_as_a_whole() {
    let (h, _) = even_volume(FakeMeter::new(LOUDNESS));
    let songs = h.library.songs[..2].to_vec();
    h.player.send(PlayerCommand::PlayNow {
        songs: songs.clone(),
        start: 0,
    });
    // Alone the first song would be at -6 and the second could be raised. Together: -3.
    eventually("the album is measured", || {
        gains(&h.engine.calls()).last() == Some(&gain("so1.1.2", -3))
    })
    .await;
    h.engine.take_calls();
    h.player.send(PlayerCommand::PlayNow {
        songs: songs.clone(),
        start: 0,
    });
    eventually("it plays again", || gains(&h.engine.calls()).len() == 2).await;
    assert_eq!(
        gains(&h.engine.take_calls()),
        [gain("so1.1.1", -3), gain("so1.1.2", -3)]
    );

    // Shuffled, each song has its own level.
    h.player.send(PlayerCommand::PlayNow {
        songs: songs.into_iter().rev().collect(),
        start: 0,
    });
    eventually("it plays backwards", || gains(&h.engine.calls()).len() == 2).await;
    assert_eq!(
        gains(&h.engine.take_calls()),
        [gain("so1.1.2", 0), gain("so1.1.1", -6)]
    );
}

#[tokio::test]
async fn a_song_waits_only_briefly_to_be_measured() {
    let (h, levels) = even_volume(FakeMeter::new(LOUDNESS));
    h.meter.hold(true);
    let begun = std::time::Instant::now();
    h.player.send(PlayerCommand::PlayNow {
        songs: vec![h.library.song_by_id("so1.2.1")],
        start: 0,
    });
    let snapshot = until(&h.player, |s| s.status == PlaybackStatus::Playing).await;
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.2.1"));
    assert!(gains(&h.engine.calls()).is_empty());
    // Moving within the song counts once it starts.
    h.player.send(PlayerCommand::Seek(Duration::from_secs(30)));
    eventually("it plays", || !gains(&h.engine.calls()).is_empty()).await;
    assert!(begun.elapsed() >= Duration::from_millis(450));
    // Like most songs, since nothing is known.
    assert_eq!(gains(&h.engine.calls()), [gain("so1.2.1", -6)]);
    eventually("it moves", || {
        h.engine
            .calls()
            .contains(&FakeCall::Seek(Duration::from_secs(30)))
    })
    .await;

    // Measured too late: the level doesn't change during the song.
    h.meter.hold(false);
    eventually("it's measured", || levels.measured() == 1).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(gains(&h.engine.calls()), [gain("so1.2.1", -6)]);
    assert!(
        !h.engine
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::SetGain(_)))
    );
}

#[tokio::test]
async fn songs_can_be_paused_and_skipped_while_they_wait() {
    let (h, levels) = even_volume(FakeMeter::new(LOUDNESS));
    h.meter.hold(true);
    let songs: Vec<Song> = [0, 2, 1].map(|i| h.library.songs[i].clone()).into();
    h.player.send(PlayerCommand::PlayNow { songs, start: 0 });
    h.player.send(PlayerCommand::Next);
    h.player.send(PlayerCommand::Pause);
    until(&h.player, |s| s.status == PlaybackStatus::Paused).await;
    // Paused, it can wait as long as it takes.
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(gains(&h.engine.calls()).is_empty());

    h.meter.hold(false);
    eventually("the second song is loaded", || {
        gains(&h.engine.calls()).first() == Some(&gain("so1.2.1", -4))
    })
    .await;
    assert_eq!(loaded_paused(&h.engine.calls()), Some(true));
    // What's playing comes first, and the skipped song isn't measured.
    eventually("the rest is measured", || levels.measured() == 2).await;
    assert_eq!(h.meter.measured(), ["so1.2.1", "so1.1.2"]);

    h.player.send(PlayerCommand::Play);
    eventually("it plays", || {
        h.engine.calls().contains(&FakeCall::SetPaused(false))
    })
    .await;
}

#[tokio::test]
async fn unmeasurable_songs_still_play() {
    let (h, _) = even_volume(FakeMeter::default());
    h.player.send(PlayerCommand::PlayNow {
        songs: vec![h.library.song_by_id("so1.1.1")],
        start: 0,
    });
    eventually("it plays", || {
        gains(&h.engine.calls()) == [gain("so1.1.1", -6)]
    })
    .await;
    assert_eq!(h.meter.measured(), ["so1.1.1"], "tried only once");
}

#[tokio::test]
async fn even_volume_can_be_switched_during_a_song() {
    let meter = FakeMeter::new(LOUDNESS);
    let library = MemoryLibrary::generate(1, 2, 2, &["Rock"]);
    let h = measuring_harness(library, PlayerConfig::default(), meter);
    h.player.send(PlayerCommand::PlayNow {
        songs: vec![h.library.song_by_id("so1.1.1")],
        start: 0,
    });
    eventually("it plays", || !gains(&h.engine.calls()).is_empty()).await;
    // Off: nothing is touched or measured.
    assert_eq!(gains(&h.engine.take_calls()), [("so1.1.1".into(), None)]);
    assert!(h.meter.measured().is_empty());

    h.player.send(PlayerCommand::SetEvenVolume(true));
    let set = |db| FakeCall::SetGain(db);
    eventually("the song is levelled", || {
        h.engine.calls().contains(&set(Some(-6.0)))
    })
    .await;
    h.player.send(PlayerCommand::SetEvenVolume(false));
    eventually("it's back to normal", || {
        h.engine.calls().contains(&set(None))
    })
    .await;
    assert_eq!(h.engine.take_calls().len(), 2, "and nothing else happened");
}

#[tokio::test]
async fn the_whole_library_can_be_measured() {
    let (h, levels) = even_volume(FakeMeter::new(LOUDNESS));
    h.meter.hold(true);
    h.player.send(PlayerCommand::MeasureLibrary(true));
    let progress = |done, total| {
        let levels = levels.clone();
        move || {
            levels
                .progress()
                .is_some_and(|p| (p.done, p.total) == (done, total))
        }
    };
    eventually("the songs are listed", progress(0, 4)).await;
    h.player.send(PlayerCommand::MeasureLibrary(false));
    eventually("it stops", || levels.progress().is_none()).await;
    h.meter.hold(false);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(levels.measured(), 0);

    let mut events = h.player.subscribe();
    h.player.send(PlayerCommand::MeasureLibrary(true));
    eventually("everything is measured", || {
        levels.measured() == 4 && levels.progress().is_none()
    })
    .await;
    let done = async {
        loop {
            if let PlayerEvent::LibraryMeasured(result) = events.recv().await.unwrap() {
                return result;
            }
        }
    };
    let done = tokio::time::timeout(Duration::from_secs(2), done).await;
    assert_eq!(done.unwrap(), Ok(()));
    // Nothing needs measuring anymore, albums included.
    h.player.send(PlayerCommand::PlayNow {
        songs: h.library.songs[..2].to_vec(),
        start: 0,
    });
    eventually("it plays", || gains(&h.engine.calls()).len() == 2).await;
    assert_eq!(
        gains(&h.engine.calls()),
        [gain("so1.1.1", -3), gain("so1.1.2", -3)]
    );
    assert_eq!(h.meter.measured().len(), 4);
}

fn sleep(timer: SleepTimer) -> PlayerCommand {
    PlayerCommand::SetSleep(Some(timer))
}

#[tokio::test]
async fn the_sleep_timer_pauses_when_the_time_is_up() {
    let h = playing_three().await;
    h.player
        .send(sleep(SleepTimer::After(Duration::from_millis(60))));
    let snapshot = until(&h.player, |s| s.sleep.is_some()).await;
    assert!(matches!(snapshot.sleep, Some(Sleep::At(_))));
    assert_eq!(snapshot.status, PlaybackStatus::Playing);

    let snapshot = until(&h.player, |s| s.sleep.is_none()).await;
    assert_eq!(snapshot.status, PlaybackStatus::Paused);
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.1.1"));
    assert_eq!(h.engine.take_calls(), [FakeCall::SetPaused(true)]);

    // Turned off in time, it does nothing.
    h.player.send(PlayerCommand::Play);
    h.player
        .send(sleep(SleepTimer::After(Duration::from_millis(60))));
    h.player.send(PlayerCommand::SetSleep(None));
    tokio::time::sleep(Duration::from_millis(120)).await;
    let snapshot = h.player.snapshot();
    assert_eq!(
        (snapshot.status, snapshot.sleep),
        (PlaybackStatus::Playing, None)
    );
}

#[tokio::test]
async fn sleeping_after_a_song_leaves_the_next_one_ready() {
    let h = playing_three().await;
    h.player.send(sleep(SleepTimer::EndOfSong));
    until(&h.player, |s| s.sleep == Some(Sleep::EndOfSong)).await;
    // Turned off, the next song follows as usual.
    h.player.send(PlayerCommand::SetSleep(None));
    until(&h.player, |s| s.sleep.is_none()).await;
    assert_eq!(
        loads_and_preloads(&h.engine.take_calls()),
        ["next -", "next so1.1.2"]
    );

    h.player.send(sleep(SleepTimer::EndOfSong));
    // Editing the queue doesn't bring the next song back.
    h.player
        .send(PlayerCommand::AddLast(h.library.songs[..1].to_vec()));
    until(&h.player, |s| s.queue.len() == 4).await;
    h.engine.emit(EngineEvent::Ended);
    let snapshot = until(&h.player, |s| s.sleep.is_none()).await;
    assert_eq!(snapshot.status, PlaybackStatus::Paused);
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.1.2"));
    let calls = h.engine.take_calls();
    assert_eq!(loaded_paused(&calls), Some(true));
    assert_eq!(
        loads_and_preloads(&calls),
        ["next -", "load so1.1.2", "next so1.1.3"]
    );
}

#[tokio::test]
async fn sleeping_after_a_song_ends_with_it() {
    let h = playing_three().await;
    // Skipping keeps it for the song that plays then.
    h.player.send(sleep(SleepTimer::EndOfSong));
    h.player.send(PlayerCommand::Next);
    let snapshot = until(&h.player, |s| s.queue.current_index() == Some(1)).await;
    assert_eq!(snapshot.sleep, Some(Sleep::EndOfSong));
    // There's no end to wait for anymore.
    h.player.send(PlayerCommand::Stop);
    let snapshot = until(&h.player, |s| s.status == PlaybackStatus::Stopped).await;
    assert_eq!(snapshot.sleep, None);
    h.player.send(sleep(SleepTimer::EndOfSong));
    h.player.send(PlayerCommand::SetVolume(0.5));
    let snapshot = until(&h.player, |s| s.volume == 0.5).await;
    assert_eq!(snapshot.sleep, None);
}

#[tokio::test]
async fn an_arriving_album_doesnt_wake_anyone() {
    for (timer, when) in [
        (SleepTimer::EndOfSong, When::Now),
        (SleepTimer::EndOfSong, When::Next),
        (SleepTimer::After(Duration::from_millis(30)), When::Now),
        (SleepTimer::After(Duration::from_millis(30)), When::Next),
    ] {
        let h = waiting(when, PlayerConfig::default()).await;
        h.engine.emit(EngineEvent::AdvancedToNext);
        until(&h.player, |s| {
            s.queue.current_index() == Some(1) || current_title(s).as_deref() == Some("Song 1.1.2")
        })
        .await;
        if timer == SleepTimer::EndOfSong {
            h.player.send(sleep(timer));
            until(&h.player, |s| s.sleep.is_some()).await;
            h.engine.emit(EngineEvent::Ended);
        } else {
            // The queue runs out before the time is up.
            h.engine.emit(EngineEvent::Ended);
            until(&h.player, |s| s.status == PlaybackStatus::Stopped).await;
            h.player.send(sleep(timer));
            until(&h.player, |s| s.sleep.is_some()).await;
        }
        let snapshot = until(&h.player, |s| s.sleep.is_none()).await;
        assert_eq!(snapshot.status, PlaybackStatus::Stopped);
        h.player.send(arrived(&h));
        let snapshot = all_arrived(&h).await;
        assert_ne!(
            snapshot.status,
            PlaybackStatus::Playing,
            "{timer:?} {when:?}"
        );
        assert_ne!(loaded_paused(&h.engine.take_calls()), Some(false));
        // Awake again.
        h.player.send(PlayerCommand::Play);
        until(&h.player, |s| {
            s.status == PlaybackStatus::Playing && !s.quiet
        })
        .await;
    }
}

/// Three songs of an album, with the first one playing.
async fn playing_three() -> Harness {
    let h = harness(
        MemoryLibrary::generate(1, 1, 3, &["Rock"]),
        PlayerConfig::default(),
    );
    h.player.send(PlayerCommand::PlayNow {
        songs: album(&h.library),
        start: 0,
    });
    until(&h.player, |s| s.status == PlaybackStatus::Playing).await;
    h.engine.take_calls();
    h
}

#[tokio::test]
async fn moved_songs_play_next() {
    let h = playing_three().await;
    let queue = h.player.snapshot().queue.clone();
    let uid = |row: usize| queue.items()[row].uid;
    h.player.send(PlayerCommand::Move {
        uids: vec![uid(2)],
        gap: Gap {
            after: Some(uid(0)),
            before: Some(uid(1)),
        },
    });
    let last = uid(1);
    until(&h.player, |s| s.queue.items()[2].uid == last).await;
    assert_eq!(loads_and_preloads(&h.engine.take_calls()), ["next so1.1.3"]);
}

#[tokio::test]
async fn a_queue_that_was_removed_and_put_back_plays_on_from_the_same_song() {
    let h = playing_three().await;
    h.player.send(PlayerCommand::Next);
    until(&h.player, |s| s.queue.current_index() == Some(1)).await;
    let queue = h.player.snapshot().queue.clone();
    let all: Vec<u64> = queue.items().iter().map(|item| item.uid).collect();
    let taken = Box::new(queue.taken(&all));
    h.player.send(PlayerCommand::Remove(all));
    until(&h.player, |s| {
        s.queue.is_empty() && s.status == PlaybackStatus::Stopped
    })
    .await;
    h.player.send(PlayerCommand::PutBack(taken));
    until(&h.player, |s| s.queue.len() == 3).await;
    assert_eq!(h.player.snapshot().status, PlaybackStatus::Stopped);
    h.engine.take_calls();
    h.player.send(PlayerCommand::Play);
    until(&h.player, |s| s.status == PlaybackStatus::Playing).await;
    assert_eq!(
        current_title(&h.player.snapshot()).as_deref(),
        Some("Song 1.1.2")
    );
    assert_eq!(
        loads_and_preloads(&h.engine.take_calls()),
        ["load so1.1.2", "next so1.1.3"]
    );
}

#[tokio::test]
async fn songs_dropped_after_the_current_one_play_next() {
    let h = playing_three().await;
    let mut events = h.player.subscribe();
    let queue = h.player.snapshot().queue.clone();
    let gap = Gap {
        after: Some(queue.items()[0].uid),
        before: Some(queue.items()[1].uid),
    };
    let songs = h.library.songs[2..].to_vec();
    h.player.send(PlayerCommand::Insert { songs, gap });
    let inserted = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(PlayerEvent::Inserted(uids)) = events.recv().await {
                return uids;
            }
        }
    })
    .await
    .unwrap();
    let snapshot = h.player.snapshot();
    assert_eq!(snapshot.queue.len(), 4);
    assert_eq!(snapshot.queue.items()[1].uid, inserted[0]);
    assert_eq!(current_title(&snapshot).as_deref(), Some("Song 1.1.1"));
    assert_eq!(loads_and_preloads(&h.engine.take_calls()), ["next so1.1.3"]);

    // Taken out again, what was next before is next.
    h.player.send(PlayerCommand::Remove(inserted));
    until(&h.player, |s| s.queue.len() == 3).await;
    assert_eq!(loads_and_preloads(&h.engine.take_calls()), ["next so1.1.2"]);
}
