//! Live smoke test against a real Navidrome server (read-only).
//!
//! ```sh
//! NAVIDROME_URL=https://music.example.com NAVIDROME_USER=me NAVIDROME_PASS=secret \
//!     cargo run -p library-subsonic --example smoke
//! ```

use anyhow::{Context, Result};
use library_subsonic::{NavidromeConfig, NavidromeProvider};
use music_core::{AlbumQuery, AlbumSort, LibraryProvider, StreamOptions};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let provider = NavidromeProvider::new(NavidromeConfig {
        url: std::env::var("NAVIDROME_URL")
            .context("set NAVIDROME_URL")?
            .parse()?,
        username: std::env::var("NAVIDROME_USER").context("set NAVIDROME_USER")?,
        password: std::env::var("NAVIDROME_PASS").context("set NAVIDROME_PASS")?,
        client_name: "desktop-player-smoke".into(),
    })?;

    let hello = provider.hello().await?;
    println!(
        "Connected: {} {} (OpenSubsonic: {})",
        hello.server_type.as_deref().unwrap_or("unknown server"),
        hello.server_version.as_deref().unwrap_or("?"),
        hello.open_subsonic
    );

    let artists = provider.artists().await?;
    println!("{} artists, first 5:", artists.len());
    for artist in artists.iter().take(5) {
        println!(
            "  {} (mbid: {:?})",
            artist.name,
            artist.mbid.as_ref().map(|m| m.as_str())
        );
    }

    let page = provider
        .albums(&AlbumQuery::new(AlbumSort::RecentlyAdded, 0, 5))
        .await?;
    println!("Recently added (total {:?}):", page.total);
    for album in &page.items {
        println!(
            "  {} - {} ({:?}) release group: {:?}",
            album.artist_line(),
            album.name,
            album.year,
            album.mbid.as_ref().map(|m| m.as_str())
        );
    }

    if let Some(album) = page.items.first() {
        let detail = provider.album(&album.id).await?;
        if let Some(song) = detail.songs.first() {
            let source = provider.stream_source(song, &StreamOptions::default())?;
            let mut url = source.url.clone();
            // Don't print credentials.
            url.set_query(Some("id=…&u=…&t=…&s=…"));
            println!("First track: {} → stream {url}", song.title);
        }
    }
    Ok(())
}
