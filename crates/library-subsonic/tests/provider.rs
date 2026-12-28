//! Provider behaviour against a mock Navidrome (wiremock), using recorded-shape fixtures.

use std::time::Duration;

use library_subsonic::{NavidromeConfig, NavidromeProvider};
use music_core::{AlbumId, AlbumQuery, AlbumSort, LibraryProvider, Mbid, ProviderError};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn json(name: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(fixture(name), "application/json")
}

fn provider(server: &MockServer) -> NavidromeProvider {
    NavidromeProvider::new(NavidromeConfig {
        url: server.uri().parse().unwrap(),
        username: "alice".into(),
        password: "sesame".into(),
        client_name: "test".into(),
    })
    .unwrap()
}

async fn mount_login(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/auth/login"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "u1", "isAdmin": true, "name": "Alice", "username": "alice",
            "token": "jwt-1", "subsonicSalt": "x", "subsonicToken": "y"
        })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn album_merges_release_group_from_native_api() {
    let server = MockServer::start().await;
    mount_login(&server).await;
    Mock::given(method("GET"))
        .and(path("/rest/getAlbum"))
        .and(query_param("id", "5uWpPFWlBn4KMRcV8fsQ5U"))
        .and(query_param("u", "alice"))
        .and(query_param("f", "json"))
        .respond_with(json("getAlbum.json"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/album"))
        .and(header("x-nd-authorization", "Bearer jwt-1"))
        .and(query_param("id", "5uWpPFWlBn4KMRcV8fsQ5U"))
        .respond_with(json("native_album.json").insert_header("x-total-count", "1"))
        .mount(&server)
        .await;

    let detail = provider(&server)
        .album(&AlbumId::new("5uWpPFWlBn4KMRcV8fsQ5U"))
        .await
        .unwrap();

    let album = &detail.album;
    assert_eq!(album.name, "In Rainbows");
    assert_eq!(album.year, Some(2007));
    assert_eq!(album.release_types, vec!["album"]);
    assert_eq!(album.genres, vec!["Alternative Rock", "Art Rock"]);
    assert_eq!(
        album.mbid,
        Some(Mbid::new("6e335887-60ba-38f0-95af-fae7774336bf"))
    );
    assert_eq!(album.rating, None, "rating 0 means unrated");

    assert_eq!(detail.songs.len(), 2);
    let first = &detail.songs[0];
    assert_eq!(first.title, "15 Step");
    assert_eq!(first.duration, Some(Duration::from_secs(237)));
    assert!(first.starred);
    assert_eq!(first.replay_gain.unwrap().track_gain_db, Some(-8.2));
    assert_eq!(first.album_artists[0].name, "Radiohead");
    // Empty MBIDs are treated as missing.
    assert_eq!(detail.songs[1].mbid, None);
}

#[tokio::test]
async fn albums_use_native_api_with_totals() {
    let server = MockServer::start().await;
    mount_login(&server).await;
    Mock::given(method("GET"))
        .and(path("/api/album"))
        .and(query_param("_sort", "recently_added"))
        .and(query_param("_order", "DESC"))
        .and(query_param("_start", "0"))
        .and(query_param("_end", "50"))
        .respond_with(json("native_album.json").insert_header("x-total-count", "1234"))
        .mount(&server)
        .await;

    let page = provider(&server)
        .albums(&AlbumQuery::new(AlbumSort::RecentlyAdded, 0, 50))
        .await
        .unwrap();

    assert_eq!(page.total, Some(1234));
    let album = &page.items[0];
    assert_eq!(album.artists[0].name, "Radiohead");
    assert_eq!(
        album.artists[0].mbid,
        Some(Mbid::new("a74b1b7f-71a5-4011-9441-d0b5e4122711"))
    );
    assert!(album.starred);
    assert_eq!(album.rating, Some(4));
    assert_eq!(album.duration, Some(Duration::from_secs_f64(2559.3)));
}

#[tokio::test]
async fn albums_fall_back_to_subsonic_when_native_api_is_missing() {
    let server = MockServer::start().await;
    // No /auth/login mock: wiremock answers 404, like a non-Navidrome server.
    Mock::given(method("GET"))
        .and(path("/rest/getAlbumList2"))
        .and(query_param("type", "newest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "subsonic-response": {"status": "ok", "version": "1.16.1",
                "albumList2": {"album": [{"id": "a1", "name": "Homogenic", "artist": "Björk", "artistId": "b1", "year": 1997}]}}
        })))
        .mount(&server)
        .await;

    let page = provider(&server)
        .albums(&AlbumQuery::new(AlbumSort::RecentlyAdded, 0, 50))
        .await
        .unwrap();

    assert_eq!(page.total, None);
    assert_eq!(page.items[0].name, "Homogenic");
    assert_eq!(page.items[0].artists[0].name, "Björk");
}

/// "Rock" also finds "Art Rock" when asking for genres by name.
#[tokio::test]
async fn a_genres_albums_are_sorted_and_counted() {
    let server = MockServer::start().await;
    mount_login(&server).await;
    Mock::given(method("GET"))
        .and(path("/api/genre"))
        .and(query_param("name", "rock"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
            {"id": "g1", "name": "Art Rock"}, {"id": "g2", "name": "Rock"}
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/album"))
        .and(query_param("_sort", "max_year"))
        .and(query_param("genre_id", "g2"))
        .respond_with(json("native_album.json").insert_header("x-total-count", "12"))
        .mount(&server)
        .await;

    let mut query = AlbumQuery::new(AlbumSort::Year, 0, 50);
    query.genre = Some("rock".into());
    let page = provider(&server).albums(&query).await.unwrap();
    assert_eq!(page.total, Some(12));
    assert_eq!(page.items[0].name, "In Rainbows");
}

#[tokio::test]
async fn a_genres_albums_fall_back_to_subsonic() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/getAlbumList2"))
        .and(query_param("type", "byGenre"))
        .and(query_param("genre", "Rock"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "subsonic-response": {"status": "ok", "version": "1.16.1",
                "albumList2": {"album": [{"id": "a1", "name": "Homogenic"}]}}
        })))
        .mount(&server)
        .await;

    let mut query = AlbumQuery::new(AlbumSort::Name, 0, 50);
    query.genre = Some("Rock".into());
    let page = provider(&server).albums(&query).await.unwrap();
    assert_eq!(page.items[0].name, "Homogenic");
}

/// Errors are shown and logged, and every Subsonic address logs in by itself.
#[tokio::test]
async fn errors_dont_tell_how_to_log_in() {
    let server = MockServer::start().await;
    Mock::given(path("/rest/getGenres"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>"))
        .mount(&server)
        .await;
    let garbled = provider(&server).genres().await.unwrap_err();
    assert!(matches!(garbled, ProviderError::Decode(_)), "{garbled:?}");

    let offline = NavidromeProvider::new(NavidromeConfig {
        url: "http://127.0.0.1:1/music".parse().unwrap(),
        username: "alice".into(),
        password: "sesame".into(),
        client_name: "test".into(),
    })
    .unwrap();
    let offline = offline.genres().await.unwrap_err();
    assert!(matches!(offline, ProviderError::Network(_)), "{offline:?}");

    for error in [garbled, offline] {
        let error = format!("{error} {error:?}");
        assert!(error.contains("/rest/getGenres"), "{error}");
        for secret in ["alice", "sesame", "t=", "s=", "?"] {
            assert!(!error.contains(secret), "{secret} in {error}");
        }
    }
}

#[tokio::test]
async fn artists_are_flattened_from_indexes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/getArtists"))
        .respond_with(json("getArtists.json"))
        .mount(&server)
        .await;

    let artists = provider(&server).artists().await.unwrap();
    let names: Vec<_> = artists.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Björk", "Radiohead"]);
    assert!(artists[1].starred);
    assert_eq!(
        artists[0].image_url.as_deref(),
        Some("https://example.com/bjork.jpg")
    );
}

#[tokio::test]
async fn lyrics_prefer_synced_and_apply_offset() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/getLyricsBySongId"))
        .respond_with(json("getLyricsBySongId.json"))
        .mount(&server)
        .await;
    let provider = provider(&server);
    let song = music_core::Song {
        id: "2b8e0c1f".into(),
        title: "15 Step".into(),
        album: None,
        album_id: None,
        artists: vec![],
        album_artists: vec![],
        duration: None,
        track: None,
        disc: None,
        year: None,
        genres: vec![],
        cover_art: None,
        replay_gain: None,
        bitrate_kbps: None,
        suffix: None,
        starred: false,
        rating: None,
        play_count: None,
        mbid: None,
    };

    let lyrics = provider.lyrics(&song).await.unwrap().unwrap();
    assert!(lyrics.synced);
    assert_eq!(lyrics.lines[0].start, Some(Duration::from_millis(900)));
    assert_eq!(lyrics.lines[1].text, "How come I end up where I went wrong");
}

#[tokio::test]
async fn wrong_password_is_unauthorized() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/ping"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "subsonic-response": {"status": "failed", "version": "1.16.1",
                "error": {"code": 40, "message": "Wrong username or password"}}
        })))
        .mount(&server)
        .await;

    assert_eq!(
        provider(&server).ping().await,
        Err(ProviderError::Unauthorized)
    );
}

#[tokio::test]
async fn expired_native_token_triggers_one_relogin() {
    let server = MockServer::start().await;
    mount_login(&server).await;
    // First request with the token fails, as if it expired; the retry succeeds.
    Mock::given(method("GET"))
        .and(path("/api/album"))
        .respond_with(ResponseTemplate::new(401))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/album"))
        .respond_with(json("native_album.json").insert_header("x-total-count", "1"))
        .mount(&server)
        .await;

    let page = provider(&server)
        .albums(&AlbumQuery::new(AlbumSort::Name, 0, 10))
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
}

#[test]
fn stream_url_is_signed() {
    let provider = NavidromeProvider::new(NavidromeConfig {
        url: "https://music.example.com".parse().unwrap(),
        username: "alice".into(),
        password: "sesame".into(),
        client_name: "test".into(),
    })
    .unwrap();
    let song = music_core::Song {
        id: "s1".into(),
        title: "t".into(),
        album: None,
        album_id: None,
        artists: vec![],
        album_artists: vec![],
        duration: Some(Duration::from_secs(10)),
        track: None,
        disc: None,
        year: None,
        genres: vec![],
        cover_art: None,
        replay_gain: None,
        bitrate_kbps: None,
        suffix: None,
        starred: false,
        rating: None,
        play_count: None,
        mbid: None,
    };
    let source = provider
        .stream_source(
            &song,
            &music_core::StreamOptions {
                max_bitrate_kbps: Some(320),
                format: None,
            },
        )
        .unwrap();
    let query: std::collections::HashMap<_, _> = source.url.query_pairs().into_owned().collect();
    assert_eq!(source.url.path(), "/rest/stream");
    assert_eq!(query["id"], "s1");
    assert_eq!(query["maxBitRate"], "320");
    assert!(query.contains_key("t") && query.contains_key("s"));
    assert_eq!(source.duration_hint, Some(Duration::from_secs(10)));
}

fn subsonic_ok(key: &str, value: serde_json::Value) -> ResponseTemplate {
    let mut body = serde_json::json!({ "status": "ok", "version": "1.16.1" });
    if !key.is_empty() {
        body[key] = value;
    }
    ResponseTemplate::new(200).set_body_json(serde_json::json!({ "subsonic-response": body }))
}

#[tokio::test]
async fn only_own_regular_playlists_are_editable() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/getPlaylists"))
        .respond_with(subsonic_ok(
            "playlists",
            serde_json::json!({ "playlist": [
                { "id": "p1", "name": "road trip", "owner": "alice", "songCount": 3 },
                { "id": "p2", "name": "Bob's mix", "owner": "bob", "public": true },
                { "id": "p3", "name": "Recently added", "owner": "alice", "readonly": true },
            ]}),
        ))
        .mount(&server)
        .await;

    let playlists = provider(&server).playlists().await.unwrap();

    let names: Vec<(&str, bool)> = playlists
        .iter()
        .map(|p| (p.name.as_str(), p.editable))
        .collect();
    assert_eq!(
        names,
        vec![
            ("Bob's mix", false),
            ("Recently added", false),
            ("road trip", true)
        ],
        "sorted by name ignoring case; only alice's non-smart playlist is editable"
    );
}

fn song_ids(n: usize) -> Vec<music_core::SongId> {
    (0..n).map(|i| format!("s{i}").into()).collect()
}

/// How many `songIdToAdd` each `updatePlaylist` request carried, in order.
async fn added_batches(server: &MockServer) -> Vec<usize> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/rest/updatePlaylist")
        .map(|r| {
            r.url
                .query_pairs()
                .filter(|(key, _)| key == "songIdToAdd")
                .count()
        })
        .collect()
}

#[tokio::test]
async fn large_additions_go_in_batches() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/updatePlaylist"))
        .and(query_param("playlistId", "p1"))
        .respond_with(subsonic_ok("", serde_json::Value::Null))
        .mount(&server)
        .await;

    provider(&server)
        .add_to_playlist(&"p1".into(), &song_ids(250))
        .await
        .unwrap();

    assert_eq!(added_batches(&server).await, vec![100, 100, 50]);
}

#[tokio::test]
async fn create_sends_the_first_batch_then_adds_the_rest() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/createPlaylist"))
        .and(query_param("name", "Everything"))
        .respond_with(subsonic_ok(
            "playlist",
            serde_json::json!({ "id": "p9", "name": "Everything", "owner": "alice", "songCount": 100 }),
        ))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/rest/updatePlaylist"))
        .and(query_param("playlistId", "p9"))
        .respond_with(subsonic_ok("", serde_json::Value::Null))
        .mount(&server)
        .await;

    let playlist = provider(&server)
        .create_playlist("Everything", &song_ids(130))
        .await
        .unwrap();

    let requests = server.received_requests().await.unwrap();
    let created = requests
        .iter()
        .find(|r| r.url.path() == "/rest/createPlaylist")
        .unwrap();
    assert_eq!(
        created
            .url
            .query_pairs()
            .filter(|(key, _)| key == "songId")
            .count(),
        100
    );
    assert_eq!(added_batches(&server).await, vec![30]);
    assert_eq!(playlist.song_count, 130);
    assert!(playlist.editable);
}

#[tokio::test]
async fn removal_sends_positions() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/updatePlaylist"))
        .and(query_param("playlistId", "p1"))
        .respond_with(subsonic_ok("", serde_json::Value::Null))
        .mount(&server)
        .await;

    provider(&server)
        .remove_from_playlist(&"p1".into(), &[4, 0])
        .await
        .unwrap();

    let requests = server.received_requests().await.unwrap();
    let removed: Vec<String> = requests[0]
        .url
        .query_pairs()
        .filter(|(key, _)| key == "songIndexToRemove")
        .map(|(_, value)| value.into_owned())
        .collect();
    assert_eq!(removed, vec!["4", "0"]);
}

#[tokio::test]
async fn large_removals_go_in_batches_from_the_end() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/updatePlaylist"))
        .respond_with(subsonic_ok("", serde_json::Value::Null))
        .mount(&server)
        .await;

    let positions: Vec<usize> = (10..160).collect();
    provider(&server)
        .remove_from_playlist(&"p1".into(), &positions)
        .await
        .unwrap();

    let batches: Vec<Vec<usize>> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| {
            r.url
                .query_pairs()
                .filter(|(key, _)| key == "songIndexToRemove")
                .map(|(_, value)| value.parse().unwrap())
                .collect()
        })
        .collect();
    assert_eq!(batches.len(), 2);
    assert_eq!(batches[0], (60..160).rev().collect::<Vec<_>>());
    assert_eq!(batches[1], (10..60).rev().collect::<Vec<_>>());
}

#[tokio::test]
async fn renaming_sends_only_the_name() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/rest/updatePlaylist"))
        .and(query_param("playlistId", "p1"))
        .and(query_param("name", "Road Trip & more"))
        .respond_with(subsonic_ok("", serde_json::Value::Null))
        .expect(1)
        .mount(&server)
        .await;

    provider(&server)
        .rename_playlist(&"p1".into(), "Road Trip & more")
        .await
        .unwrap();

    let requests = server.received_requests().await.unwrap();
    let sent: Vec<String> = requests[0]
        .url
        .query_pairs()
        .map(|(key, _)| key.into_owned())
        .collect();
    for other in ["comment", "public", "songIdToAdd", "songIndexToRemove"] {
        assert!(!sent.iter().any(|key| key == other), "{sent:?}");
    }
}

#[tokio::test]
async fn moves_use_navidromes_one_based_positions() {
    let server = MockServer::start().await;
    mount_login(&server).await;
    Mock::given(method("PUT"))
        .and(path("/api/playlist/p1/tracks/3"))
        .and(header("x-nd-authorization", "Bearer jwt-1"))
        .and(wiremock::matchers::body_json(
            serde_json::json!({ "insert_before": "1" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": 3 })))
        .expect(1)
        .mount(&server)
        .await;

    provider(&server)
        .move_in_playlist(&"p1".into(), 2, 0)
        .await
        .unwrap();
}

#[tokio::test]
async fn refused_moves_report_navidromes_reason() {
    let server = MockServer::start().await;
    mount_login(&server).await;
    Mock::given(method("PUT"))
        .and(path("/api/playlist/smart/tracks/1"))
        .respond_with(
            ResponseTemplate::new(409).set_body_string("playlist tracks are not editable\n"),
        )
        .mount(&server)
        .await;

    let error = provider(&server)
        .move_in_playlist(&"smart".into(), 0, 1)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, ProviderError::Server { code: 409, message } if message == "playlist tracks are not editable"),
        "{error:?}"
    );
}

#[tokio::test]
async fn albums_are_found_by_name_or_release_group() {
    let server = MockServer::start().await;
    mount_login(&server).await;
    Mock::given(method("GET"))
        .and(path("/api/album"))
        .and(query_param("name", "6e335887-60ba-38f0-95af-fae7774336bf"))
        .respond_with(json("native_album.json").insert_header("x-total-count", "1"))
        .mount(&server)
        .await;
    let found = provider(&server)
        .find_albums("6e335887-60ba-38f0-95af-fae7774336bf")
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].mbid,
        Some(Mbid::new("6e335887-60ba-38f0-95af-fae7774336bf"))
    );
}

#[tokio::test]
async fn scan_status() {
    let server = MockServer::start().await;
    for scanning in [true, false] {
        Mock::given(method("GET"))
            .and(path("/rest/getScanStatus"))
            .respond_with(subsonic_ok(
                "scanStatus",
                serde_json::json!({ "scanning": scanning, "count": 12, "folderCount": 3 }),
            ))
            .up_to_n_times(1)
            .mount(&server)
            .await;
    }
    let library = provider(&server);
    assert!(library.scanning().await.unwrap());
    assert!(!library.scanning().await.unwrap());
}
