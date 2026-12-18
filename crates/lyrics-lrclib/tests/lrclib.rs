use std::time::Duration;

use lyrics_lrclib::LrcLib;
use music_core::{ArtistRef, LyricsProvider, Song, SongId};
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn song(title: &str, artist: &str, album: Option<&str>, seconds: u64) -> Song {
    Song {
        id: SongId::new("s1"),
        title: title.into(),
        album: album.map(Into::into),
        album_id: None,
        artists: vec![ArtistRef {
            id: None,
            name: artist.into(),
            mbid: None,
        }],
        album_artists: Vec::new(),
        duration: Some(Duration::from_secs(seconds)),
        track: None,
        disc: None,
        year: None,
        genres: Vec::new(),
        cover_art: None,
        replay_gain: None,
        bitrate_kbps: None,
        suffix: None,
        starred: false,
        rating: None,
        play_count: None,
        mbid: None,
    }
}

async fn provider(server: &MockServer) -> LrcLib {
    LrcLib::with_url(format!("{}/api/", server.uri()).parse().unwrap())
}

#[tokio::test]
async fn exact_signature_match() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/get"))
        .and(query_param("track_name", "Glass Song"))
        .and(query_param("artist_name", "Glass Harbor"))
        .and(query_param("album_name", "Vol. 1"))
        .and(query_param("duration", "201"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7, "trackName": "Glass Song", "artistName": "Glass Harbor",
            "albumName": "Vol. 1", "duration": 201.0, "instrumental": false,
            "plainLyrics": "first\nsecond",
            "syncedLyrics": "[00:01.00] first\n[00:04.50] second"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/api/search"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;

    let lyrics = provider(&server)
        .await
        .lyrics(&song("Glass Song", "Glass Harbor", Some("Vol. 1"), 201))
        .await
        .unwrap()
        .unwrap();
    assert!(lyrics.synced);
    assert_eq!(lyrics.lines.len(), 2);
    assert_eq!(lyrics.lines[1].start, Some(Duration::from_millis(4500)));
    assert_eq!(lyrics.lines[1].text, "second");
}

#[tokio::test]
async fn search_fallback_picks_the_matching_synced_result() {
    let server = MockServer::start().await;
    Mock::given(path("/api/get"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "code": 404, "name": "TrackNotFound", "message": "Failed to find specified track"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/search"))
        .and(query_param("track_name", "Glass Song (Remastered)"))
        .and(query_param("artist_name", "Glass Harbor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            // Plain only: loses to a synced match.
            { "trackName": "Glass Song", "artistName": "Glass Harbor", "duration": 200.0,
              "plainLyrics": "plain" },
            // Synced, but a much longer recording.
            { "trackName": "Glass Song", "artistName": "Glass Harbor", "duration": 260.0,
              "syncedLyrics": "[00:01.00] live" },
            // Synced, but another artist.
            { "trackName": "Glass Song", "artistName": "Someone Else", "duration": 200.0,
              "syncedLyrics": "[00:01.00] cover" },
            // Instrumental.
            { "trackName": "Glass Song", "artistName": "Glass Harbor", "duration": 200.0,
              "instrumental": true },
            // The one: title differs only by the suffix, artist credit includes a guest.
            { "trackName": "Glass Song", "artistName": "Glass Harbor feat. Guest",
              "duration": 199.0, "syncedLyrics": "[00:01.00] studio" }
        ])))
        .expect(1)
        .mount(&server)
        .await;

    let lyrics = provider(&server)
        .await
        .lyrics(&song(
            "Glass Song (Remastered)",
            "Glass Harbor",
            Some("Vol. 1"),
            200,
        ))
        .await
        .unwrap()
        .unwrap();
    assert!(lyrics.synced);
    assert_eq!(lyrics.lines[0].text, "studio");
}

#[tokio::test]
async fn no_album_searches_and_nothing_matching_is_none() {
    let server = MockServer::start().await;
    Mock::given(path("/api/get"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    Mock::given(path("/api/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "trackName": "Other Song", "artistName": "Glass Harbor", "duration": 200.0,
              "syncedLyrics": "[00:01.00] nope" }
        ])))
        .expect(1)
        .mount(&server)
        .await;

    let found = provider(&server)
        .await
        .lyrics(&song("Glass Song", "Glass Harbor", None, 200))
        .await
        .unwrap();
    assert_eq!(found, None);
}

#[tokio::test]
async fn server_errors_surface() {
    let server = MockServer::start().await;
    Mock::given(path("/api/search"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let error = provider(&server)
        .await
        .lyrics(&song("Glass Song", "Glass Harbor", None, 200))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("503"), "{error}");
}
