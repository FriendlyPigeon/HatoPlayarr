//! The controller against a scripted engine and an in-memory library.

use std::sync::Arc;
use std::time::Duration;

use audio_engine::fake::{FakeCall, FakeEngine};
use audio_engine::{EngineEvent, Transition};
use music_core::memory::MemoryLibrary;
use music_core::{LibraryProvider, Mbid, Song, SongId};
use player::{
    AutoDjSettings, Crossfade, Origin, PlaybackStatus, PlayerCommand, PlayerConfig, PlayerEvent,
    PlayerHandle, PlayerSnapshot, Queue, Repeat, WaitingAlbum, When,
};

struct Harness {
    engine: Arc<FakeEngine>,
    library: Arc<MemoryLibrary>,
    player: PlayerHandle,
}

fn harness(library: MemoryLibrary, config: PlayerConfig) -> Harness {
    let engine = Arc::new(FakeEngine::new());
    let library = Arc::new(library);
    let player = player::spawn(
        engine.clone(),
        library.clone() as Arc<dyn LibraryProvider>,
        None,
        config,
    );
    Harness {
        engine,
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
