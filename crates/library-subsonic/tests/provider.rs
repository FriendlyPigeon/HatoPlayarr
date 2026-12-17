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
