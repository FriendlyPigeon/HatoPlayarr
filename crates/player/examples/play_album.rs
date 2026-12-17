//! Headless player: streams a Navidrome album through mpv with gapless playback.
//!
//! ```sh
//! NAVIDROME_URL=… NAVIDROME_USER=… NAVIDROME_PASS=… \
//!     cargo run -p player --example play_album -- "in rainbows"
//! ```
//! Without a search term it plays a random album. Type a command and press Enter:
//! `p` pause/resume, `n` next, `b` previous, `s 90` seek to 90 s, `+`/`-` volume,
//! `r` cycle repeat, `x` toggle shuffle, `a` toggle Auto DJ, `q` quit.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use audio_engine::{MpvEngine, MpvOptions};
use library_subsonic::{NavidromeConfig, NavidromeProvider};
use music_core::{AlbumQuery, AlbumSort, LibraryProvider, SearchLimits};
use player::{AutoDjSettings, PlaybackStatus, PlayerCommand, PlayerConfig, PlayerEvent};
use tokio::io::{AsyncBufReadExt, BufReader};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn,player=info".into()),
        )
        .init();

    let library = Arc::new(NavidromeProvider::new(NavidromeConfig {
        url: std::env::var("NAVIDROME_URL")
            .context("set NAVIDROME_URL")?
            .parse()?,
        username: std::env::var("NAVIDROME_USER").context("set NAVIDROME_USER")?,
        password: std::env::var("NAVIDROME_PASS").context("set NAVIDROME_PASS")?,
        client_name: "desktop-player-cli".into(),
    })?);
    library.ping().await.context("can't reach Navidrome")?;

    let term = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let album = if term.is_empty() {
        library
            .albums(&AlbumQuery::new(AlbumSort::Random, 0, 1))
            .await?
            .items
            .into_iter()
            .next()
    } else {
        library
            .search(
                &term,
                SearchLimits {
                    artists: 0,
                    albums: 1,
                    songs: 0,
                },
            )
            .await?
            .albums
            .into_iter()
            .next()
    };
    let Some(album) = album else {
        bail!("no album found");
    };
    let detail = library.album(&album.id).await?;
    println!(
        "▶ {} — {} ({} tracks)",
        album.artist_line(),
        album.name,
        detail.songs.len()
    );

    let engine = Arc::new(MpvEngine::new(MpvOptions::default())?);
    let player = player::spawn(engine, library.clone(), None, PlayerConfig::default());
    let mut events = player.subscribe();
    player.send(PlayerCommand::PlayNow {
        songs: detail.songs,
        start: 0,
    });

    tokio::spawn(async move {
        while let Ok(event) = events.recv().await {
            match event {
                PlayerEvent::TrackChanged(Some(item)) => println!(
                    "♪ {}. {} — {}",
                    item.song.track.unwrap_or(0),
                    item.song.title,
                    item.song.artist_line()
                ),
                PlayerEvent::AutoDjAdded { count, suggestions } => {
                    println!("Auto DJ added {count} songs");
                    if !suggestions.is_empty() {
                        let names: Vec<_> = suggestions.iter().map(|a| a.name.as_str()).collect();
                        println!("  not in library: {}", names.join(", "));
                    }
                }
                PlayerEvent::Error(error) => eprintln!("error: {error}"),
                _ => {}
            }
        }
    });

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let snapshot = player.snapshot();
        let mut parts = line.split_whitespace();
        match parts.next() {
            Some("p") => player.send(PlayerCommand::TogglePause),
            Some("n") => player.send(PlayerCommand::Next),
            Some("b") => player.send(PlayerCommand::Previous),
            Some("s") => {
                if let Some(seconds) = parts.next().and_then(|s| s.parse().ok()) {
                    player.send(PlayerCommand::Seek(Duration::from_secs(seconds)));
                }
            }
            Some("+") => player.send(PlayerCommand::SetVolume(snapshot.volume + 0.1)),
            Some("-") => player.send(PlayerCommand::SetVolume(snapshot.volume - 0.1)),
            Some("r") => {
                let repeat = snapshot.queue.repeat().cycle();
                println!("repeat: {repeat:?}");
                player.send(PlayerCommand::SetRepeat(repeat));
            }
            Some("x") => player.send(PlayerCommand::SetShuffle(!snapshot.queue.is_shuffled())),
            Some("a") => {
                let enabled = !snapshot.auto_dj.enabled;
                println!("Auto DJ: {}", if enabled { "on" } else { "off" });
                player.send(PlayerCommand::SetAutoDj(AutoDjSettings {
                    enabled,
                    ..snapshot.auto_dj.clone()
                }));
            }
            Some("q") => break,
            _ => {
                let status = match snapshot.status {
                    PlaybackStatus::Playing => "playing",
                    PlaybackStatus::Paused => "paused",
                    PlaybackStatus::Stopped => "stopped",
                };
                println!(
                    "{status} {:.0}s / {:.0}s, volume {:.0}%",
                    snapshot.position.as_secs_f32(),
                    snapshot.duration.unwrap_or_default().as_secs_f32(),
                    snapshot.volume * 100.0
                );
            }
        }
    }
    Ok(())
}
