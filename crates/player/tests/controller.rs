//! The controller against a scripted engine and an in-memory library.

use std::sync::Arc;
use std::time::Duration;

use audio_engine::EngineEvent;
use audio_engine::fake::{FakeCall, FakeEngine};
use music_core::memory::MemoryLibrary;
use music_core::{LibraryProvider, SongId};
use player::{
    AutoDjSettings, Origin, PlaybackStatus, PlayerCommand, PlayerConfig, PlayerEvent, PlayerHandle,
    PlayerSnapshot, Repeat,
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
    snapshot.current().map(|item| item.song.title.clone())
}

fn loads_and_preloads(calls: &[FakeCall]) -> Vec<String> {
    calls
        .iter()
        .filter_map(|call| match call {
            FakeCall::Load { url, .. } => Some(format!("load {}", url.rsplit('/').next()?)),
            FakeCall::SetNext(Some(url)) => Some(format!("next {}", url.rsplit('/').next()?)),
            FakeCall::SetNext(None) => Some("next -".into()),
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
            changed.push(item.song.title);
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
    let mut ids: Vec<&SongId> = items.iter().map(|i| &i.song.id).collect();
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
    let next = &snapshot.queue.items()[2].song.id;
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
    let next = &snapshot.queue.items()[1].song.id;
    let calls = loads_and_preloads(&h.engine.take_calls());
    if next.as_str() != "so1.1.2" {
        assert_eq!(calls, [format!("next {next}")]);
    }
}
