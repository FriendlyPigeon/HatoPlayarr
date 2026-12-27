//! Lidarr provider against a mock server: request flows, discography state, activity.

use std::time::Duration;

use acquire_lidarr::{LidarrConfig, LidarrProvider};
use music_core::{
    AcquisitionProvider, AlbumAcquisitionState, ArtistChanges, DownloadState, Mbid, MonitorMode,
    NewAlbums, ProviderError, Release, ReleaseSource, RequestOptions, RequestTarget,
};
use serde_json::{Value, json};
use wiremock::matchers::{body_json, body_partial_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "secret-key";

async fn setup() -> (MockServer, LidarrProvider) {
    let server = MockServer::start().await;
    let provider = LidarrProvider::new(LidarrConfig {
        url: format!("{}/lidarr", server.uri()).parse().unwrap(),
        api_key: KEY.into(),
    })
    .unwrap();
    (server, provider)
}

fn ok(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

async fn mount_defaults(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/rootfolder"))
        .respond_with(ok(json!([{
            "id": 1, "path": "/music", "defaultQualityProfileId": 2, "defaultMetadataProfileId": 3
        }])))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/qualityprofile"))
        .respond_with(ok(
            json!([{ "id": 1, "name": "Any" }, { "id": 2, "name": "Lossless" }]),
        ))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/metadataprofile"))
        .respond_with(ok(json!([{ "id": 3, "name": "Standard" }])))
        .mount(server)
        .await;
}

#[tokio::test]
async fn status_sends_api_key_under_base_path() {
    let (server, lidarr) = setup().await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/system/status"))
        .and(header("X-Api-Key", KEY))
        .respond_with(ok(json!({ "appName": "Lidarr", "version": "2.9.6.4552" })))
        .expect(1)
        .mount(&server)
        .await;
    let status = lidarr.status().await.unwrap();
    assert_eq!(status.version.as_deref(), Some("2.9.6.4552"));
}

#[tokio::test]
async fn wrong_key_is_unauthorized() {
    let (server, lidarr) = setup().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    assert_eq!(
        lidarr.status().await.unwrap_err(),
        ProviderError::Unauthorized
    );
}

#[tokio::test]
async fn discography_merges_statistics_and_queue() {
    let (server, lidarr) = setup().await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/artist"))
        .and(query_param("mbId", "artist-mbid"))
        .respond_with(ok(json!([{
            "id": 7, "artistName": "Glass Harbor", "foreignArtistId": "artist-mbid", "monitored": true,
            "images": [{ "coverType": "poster", "url": "/MediaCover/7/poster.jpg", "remoteUrl": "https://img/poster.jpg" }],
            "statistics": { "albumCount": 3, "trackFileCount": 15 }
        }])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/album"))
        .and(query_param("artistId", "7"))
        .respond_with(ok(json!([
            {
                "id": 11, "title": "Have It", "foreignAlbumId": "rg-have", "monitored": true,
                "albumType": "Album", "secondaryTypes": [], "releaseDate": "2015-04-01T00:00:00Z",
                "images": [{ "coverType": "cover", "url": "/MediaCover/Albums/11/cover.jpg?lastWrite=1" }],
                "statistics": { "trackFileCount": 10, "trackCount": 10, "totalTrackCount": 12 }
            },
            {
                "id": 12, "title": "Want It", "foreignAlbumId": "rg-want", "monitored": false,
                "albumType": "EP", "secondaryTypes": ["Live"], "releaseDate": "2019-01-01T00:00:00Z",
                "images": [], "statistics": { "trackFileCount": 0, "trackCount": 5 }
            },
            {
                "id": 13, "title": "Getting It", "foreignAlbumId": "rg-getting", "monitored": true,
                "albumType": "Single", "secondaryTypes": [{ "id": 1, "name": "Compilation" }],
                "images": [], "statistics": { "trackFileCount": 0, "trackCount": 2 }
            }
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/queue"))
        .respond_with(ok(json!({ "records": [
            { "id": 99, "albumId": 13, "size": 100.0, "sizeleft": 25.0, "timeleft": "00:01:30",
              "status": "downloading", "trackedDownloadState": "downloading", "trackedDownloadStatus": "ok" }
        ]})))
        .mount(&server)
        .await;

    let albums = lidarr.discography(&Mbid::new("artist-mbid")).await.unwrap();
    assert_eq!(albums.len(), 3);
    assert_eq!(albums[0].state, AlbumAcquisitionState::Available);
    assert_eq!(albums[0].year, Some(2015));
    assert_eq!(albums[0].release_type, "album");
    assert_eq!(albums[0].artist_name, "Glass Harbor");
    // Local covers go through the API with the key.
    let cover = albums[0].cover_url.as_deref().unwrap();
    assert!(
        cover.contains("/lidarr/MediaCover/Albums/11/cover.jpg")
            && cover.contains("apikey=secret-key"),
        "{cover}"
    );
    assert_eq!(
        albums[1].state,
        AlbumAcquisitionState::Missing { monitored: false }
    );
    assert_eq!(albums[1].secondary_types, ["live"]);
    assert_eq!(
        albums[2].state,
        AlbumAcquisitionState::Downloading { progress: 0.75 }
    );
    assert_eq!(albums[2].secondary_types, ["compilation"]);
}

#[tokio::test]
async fn untracked_artist_has_no_discography() {
    let (server, lidarr) = setup().await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/artist"))
        .respond_with(ok(json!([])))
        .mount(&server)
        .await;
    assert!(
        lidarr
            .discography(&Mbid::new("nope"))
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn requesting_a_tracked_album_monitors_and_searches_it() {
    let (server, lidarr) = setup().await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/album"))
        .and(query_param("foreignAlbumId", "rg-want"))
        .respond_with(ok(json!([{ "id": 12, "title": "Want It", "foreignAlbumId": "rg-want", "monitored": false }])))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/lidarr/api/v1/album/monitor"))
        .and(body_partial_json(
            json!({ "albumIds": [12], "monitored": true }),
        ))
        .respond_with(ok(json!([])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/lidarr/api/v1/command"))
        .and(body_partial_json(
            json!({ "name": "AlbumSearch", "albumIds": [12] }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 1 })))
        .expect(1)
        .mount(&server)
        .await;

    let options = RequestOptions {
        search_now: true,
        ..RequestOptions::default()
    };
    let target = RequestTarget::Album {
        mbid: Mbid::new("rg-want"),
        artist_mbid: Mbid::new("artist-mbid"),
    };
    lidarr.request(&target, &options).await.unwrap();
}

#[tokio::test]
async fn requesting_an_untracked_album_adds_only_that_album() {
    let (server, lidarr) = setup().await;
    mount_defaults(&server).await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/album"))
        .and(query_param("foreignAlbumId", "rg-new"))
        .respond_with(ok(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/album/lookup"))
        .and(query_param("term", "lidarr:rg-new"))
        .respond_with(ok(json!([{
            "title": "New One", "foreignAlbumId": "rg-new", "albumType": "Album", "monitored": false,
            "artist": { "artistName": "Somebody", "foreignArtistId": "artist-new", "monitored": false }
        }])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/lidarr/api/v1/album"))
        .and(body_partial_json(json!({
            "foreignAlbumId": "rg-new",
            "monitored": true,
            "addOptions": { "searchForNewAlbum": false },
            "artist": {
                "foreignArtistId": "artist-new",
                "rootFolderPath": "/music",
                "qualityProfileId": 2,
                "metadataProfileId": 3,
                "monitorNewItems": "none",
                "monitored": true,
                "addOptions": { "monitor": "existing", "albumsToMonitor": ["rg-new"] }
            }
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 40 })))
        .expect(1)
        .mount(&server)
        .await;

    // A track request resolves to its album.
    let target = RequestTarget::Track {
        recording_mbid: Mbid::new("rec"),
        album_mbid: Mbid::new("rg-new"),
        artist_mbid: Mbid::new("artist-new"),
    };
    lidarr
        .request(&target, &RequestOptions::default())
        .await
        .unwrap();
}

#[tokio::test]
async fn album_tracks_come_in_order_and_searches_are_noticed() {
    let (server, lidarr) = setup().await;
    let album = |searched: Option<&str>| {
        json!([{ "id": 12, "title": "Double", "foreignAlbumId": "rg-2cd", "monitored": true,
                 "lastSearchTime": searched, "statistics": { "trackFileCount": 0, "trackCount": 3 } }])
    };
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/album"))
        .and(query_param("foreignAlbumId", "rg-2cd"))
        .respond_with(ok(album(None)))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/album"))
        .and(query_param("foreignAlbumId", "rg-2cd"))
        .respond_with(ok(album(Some("2026-12-21T18:00:00Z"))))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/track"))
        .and(query_param("albumId", "12"))
        .respond_with(ok(json!([
            { "title": "Second disc", "trackNumber": "1", "mediumNumber": 2, "absoluteTrackNumber": 1, "duration": 1000 },
            { "title": "Two", "trackNumber": "2", "mediumNumber": 1, "absoluteTrackNumber": 2, "duration": 2000 },
            { "title": "One", "trackNumber": "1", "mediumNumber": 1, "absoluteTrackNumber": 1, "duration": 0 }
        ])))
        .mount(&server)
        .await;

    let mbid = Mbid::new("rg-2cd");
    let album = lidarr.album(&mbid).await.unwrap().unwrap();
    assert_eq!(album.last_search, None);
    let album = lidarr.album(&mbid).await.unwrap().unwrap();
    assert!(album.last_search.is_some());
    let tracks = lidarr.album_tracks(&mbid).await.unwrap();
    let titles: Vec<_> = tracks.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["One", "Two", "Second disc"]);
    let discs: Vec<_> = tracks.iter().map(|t| t.disc).collect();
    assert_eq!(discs, [Some(1), Some(1), Some(2)]);
    assert_eq!(tracks[0].duration, None);
}

#[tokio::test]
async fn adding_an_artist_wants_nothing_by_default() {
    let (server, lidarr) = setup().await;
    mount_defaults(&server).await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/artist"))
        .and(query_param("mbId", "artist-new"))
        .respond_with(ok(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/artist/lookup"))
        .and(query_param("term", "lidarr:artist-new"))
        .respond_with(ok(json!([
            { "artistName": "Somebody Else", "foreignArtistId": "other" },
            { "artistName": "Somebody", "foreignArtistId": "artist-new", "images": [] }
        ])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/lidarr/api/v1/artist"))
        .and(body_partial_json(json!({
            "artistName": "Somebody",
            "foreignArtistId": "artist-new",
            "monitored": true,
            "monitorNewItems": "none",
            "rootFolderPath": "/music",
            "addOptions": {
                "monitor": "existing",
                "albumsToMonitor": ["00000000-0000-0000-0000-000000000000"],
                "searchForMissingAlbums": false
            }
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 8 })))
        .expect(1)
        .mount(&server)
        .await;

    let target = RequestTarget::Artist {
        mbid: Mbid::new("artist-new"),
    };
    lidarr
        .request(&target, &RequestOptions::default())
        .await
        .unwrap();
}

#[tokio::test]
async fn activity_reports_progress_and_problems() {
    let (server, lidarr) = setup().await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/queue"))
        .respond_with(ok(json!({ "records": [
            {
                "id": 1, "title": "Somebody - New One (2024) [FLAC]", "size": 200.0, "sizeleft": 50.0,
                "timeleft": "00:02:00", "status": "downloading", "trackedDownloadState": "downloading",
                "trackedDownloadStatus": "ok",
                "album": { "title": "New One", "foreignAlbumId": "rg-new" },
                "artist": { "artistName": "Somebody", "foreignArtistId": "artist-new" }
            },
            {
                "id": 2, "title": "Bad.Release", "size": 10.0, "sizeleft": 0.0, "status": "completed",
                "trackedDownloadState": "importPending", "trackedDownloadStatus": "warning",
                "statusMessages": [{ "title": "Bad.Release", "messages": ["Album match is not close enough"] }]
            }
        ]})))
        .mount(&server)
        .await;

    let items = lidarr.activity().await.unwrap();
    assert_eq!(items[0].progress, 0.75);
    assert_eq!(items[0].albums[0].mbid, Mbid::new("rg-new"));
    assert_eq!(items[0].state, DownloadState::Downloading);
    assert_eq!(
        items[0].time_left,
        Some(std::time::Duration::from_secs(120))
    );
    assert_eq!(items[0].message, None);
    assert!(!items[0].needs_attention());
    assert_eq!(items[1].state, DownloadState::ImportPending);
    assert_eq!(
        items[1].message.as_deref(),
        Some("Album match is not close enough")
    );
    assert!(items[1].needs_attention());
}

async fn mount_queue(server: &MockServer, records: Value) {
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/queue"))
        .respond_with(ok(json!({ "records": records })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn activity_tells_what_the_download_client_is_doing() {
    let (server, lidarr) = setup().await;
    // Until all files are in, Lidarr's own state is "downloading" whatever the client says.
    let tracked = |id: i64, status: &str, message: &str| {
        json!({
            "id": id, "title": format!("r{id}"), "status": status,
            "trackedDownloadState": "downloading", "trackedDownloadStatus": "ok",
            "errorMessage": message
        })
    };
    mount_queue(
        &server,
        json!([
            tracked(1, "paused", ""),
            tracked(2, "queued", "qBittorrent is downloading metadata"),
            tracked(3, "warning", "The download is stalled with no connections"),
            // Held-back releases have no tracked download.
            { "id": 4, "title": "r4", "status": "delay", "timeleft": "01:00:00" },
            { "id": 5, "title": "r5", "status": "downloadClientUnavailable" },
            { "id": 6, "title": "r6", "status": "completed", "trackedDownloadState": "importBlocked" },
            { "id": 7, "title": "r7", "status": "sideways", "trackedDownloadState": "downloading" }
        ]),
    )
    .await;

    let items = lidarr.activity().await.unwrap();
    let states: Vec<_> = items.iter().map(|item| item.state.clone()).collect();
    assert_eq!(
        states,
        [
            DownloadState::Paused,
            DownloadState::Queued,
            DownloadState::Stalled,
            DownloadState::Delayed,
            DownloadState::ClientUnavailable,
            DownloadState::ImportBlocked,
            DownloadState::Other("sideways".into()),
        ]
    );
    assert_eq!(
        items[1].message.as_deref(),
        Some("qBittorrent is downloading metadata")
    );
    let stuck: Vec<_> = items
        .iter()
        .filter(|item| item.needs_attention())
        .map(|item| item.id.as_str())
        .collect();
    assert_eq!(stuck, ["6"], "a stalled torrent may recover by itself");
}

/// Two downloads, the first holding two albums.
fn two_downloads() -> Value {
    json!([
        {
            "id": 31, "downloadId": "ABC", "title": "Somebody - Discography", "albumId": 12,
            "size": 100.0, "sizeleft": 60.0, "status": "downloading",
            "album": { "title": "Second", "foreignAlbumId": "rg-2" },
            "artist": { "artistName": "Somebody", "foreignArtistId": "artist-1" }
        },
        { "id": 40, "downloadId": "DEF", "title": "Other", "albumId": 20, "status": "queued" },
        {
            "id": 30, "downloadId": "ABC", "title": "Somebody - Discography", "albumId": 11,
            "size": 100.0, "sizeleft": 60.0, "status": "downloading",
            "album": { "title": "First", "foreignAlbumId": "rg-1" }
        }
    ])
}

#[tokio::test]
async fn a_release_with_several_albums_is_one_download() {
    let (server, lidarr) = setup().await;
    mount_queue(&server, two_downloads()).await;
    let items = lidarr.activity().await.unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].id, "30", "the same ID whatever the order");
    let titles: Vec<_> = items[0].albums.iter().map(|a| a.title.as_str()).collect();
    assert_eq!(titles, ["Second", "First"]);
    assert_eq!(items[0].progress, 0.4);
    assert_eq!(items[0].artist_mbid, Some(Mbid::new("artist-1")));
    assert_eq!(items[1].id, "40");
    assert_eq!(items[1].artist_mbid, None);
}

#[tokio::test]
async fn refreshing_asks_lidarr_to_check_its_download_clients() {
    let (server, lidarr) = setup().await;
    Mock::given(method("POST"))
        .and(path("/lidarr/api/v1/command"))
        .and(body_json(json!({ "name": "RefreshMonitoredDownloads" })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 1 })))
        .expect(1)
        .mount(&server)
        .await;
    lidarr.refresh_downloads().await.unwrap();
}

#[tokio::test]
async fn removing_a_download_deletes_it_without_blocking_or_searching() {
    let (server, lidarr) = setup().await;
    Mock::given(method("DELETE"))
        .and(path("/lidarr/api/v1/queue/30"))
        .and(query_param("removeFromClient", "true"))
        .and(query_param("blocklist", "false"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&server)
        .await;
    lidarr.remove_download("30").await.unwrap();
    // Anything else has left the queue.
    assert_eq!(
        lidarr.remove_download("99").await.unwrap_err(),
        ProviderError::NotFound
    );
}

#[tokio::test]
async fn retrying_blocks_the_release_and_searches_once_for_all_its_albums() {
    let (server, lidarr) = setup().await;
    mount_queue(&server, two_downloads()).await;
    Mock::given(method("DELETE"))
        .and(path("/lidarr/api/v1/queue/30"))
        .and(query_param("removeFromClient", "true"))
        .and(query_param("blocklist", "true"))
        // Lidarr's own search depends on a setting; ours doesn't.
        .and(query_param("skipRedownload", "true"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/lidarr/api/v1/command"))
        .and(body_json(
            json!({ "name": "AlbumSearch", "albumIds": [11, 12] }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 1 })))
        .expect(1)
        .mount(&server)
        .await;
    lidarr.retry_download("30").await.unwrap();
}

#[tokio::test]
async fn a_failed_retry_says_how_far_it_got() {
    // The release couldn't be removed: no search.
    let (server, lidarr) = setup().await;
    mount_queue(&server, two_downloads()).await;
    Mock::given(method("DELETE"))
        .respond_with(
            ResponseTemplate::new(500).set_body_json(json!({ "message": "client is down" })),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&server)
        .await;
    let error = lidarr.retry_download("30").await.unwrap_err();
    assert!(error.to_string().contains("client is down"), "{error}");
    assert_eq!(
        lidarr.retry_download("99").await.unwrap_err(),
        ProviderError::NotFound
    );

    // Removed and blocked, but no search.
    let (server, lidarr) = setup().await;
    mount_queue(&server, two_downloads()).await;
    Mock::given(method("DELETE"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let error = lidarr.retry_download("40").await.unwrap_err();
    assert!(error.to_string().contains("was blocked"), "{error}");
}

#[tokio::test]
async fn recent_failures_say_why() {
    let (server, lidarr) = setup().await;
    // The latest page is filtered by the event's number.
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/history"))
        .and(query_param("eventType", "4"))
        .respond_with(ok(json!({ "records": [
            { "id": 1, "date": "2026-01-02T10:00:00Z", "eventType": "downloadFailed",
              "sourceTitle": "Somebody.New.One",
              "data": { "message": "Encrypted download detected", "releaseGroup": null },
              "album": { "title": "New One", "foreignAlbumId": "rg-new" },
              "artist": { "artistName": "Somebody", "foreignArtistId": "artist-1" } }
        ]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/history/since"))
        .and(query_param("eventType", "downloadFailed"))
        .respond_with(ok(json!([
            { "id": 2, "date": "2026-01-03T10:00:00Z", "eventType": "downloadFailed",
              "sourceTitle": "Gone.Album", "data": { "message": "Manually marked as failed" } },
            { "id": 1, "date": "2026-01-02T10:00:00Z", "eventType": "downloadFailed",
              "data": { "message": "Failed download detected" } }
        ])))
        .mount(&server)
        .await;

    let latest = lidarr.recent_failures(None).await.unwrap();
    assert_eq!(latest[0].album_title.as_deref(), Some("New One"));
    assert_eq!(latest[0].artist_mbid, Some(Mbid::new("artist-1")));
    assert_eq!(
        latest[0].message.as_deref(),
        Some("Encrypted download detected")
    );
    assert!(!latest[0].by_user);

    let since = lidarr
        .recent_failures(Some("2026-01-02T10:00:00Z"))
        .await
        .unwrap();
    assert_eq!(since[0].album_title.as_deref(), Some("Gone.Album"));
    assert!(since[0].by_user);
    assert_eq!(since[1].message, None, "that's no reason");
}

#[tokio::test]
async fn recent_imports_since_a_date() {
    let (server, lidarr) = setup().await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/history/since"))
        .and(query_param("date", "2026-01-01T00:00:00Z"))
        .and(query_param("eventType", "downloadImported"))
        .respond_with(ok(json!([
            { "id": 5, "date": "2026-01-02T10:00:00Z", "eventType": "downloadImported",
              "album": { "title": "Older", "foreignAlbumId": "rg-1" } },
            { "id": 6, "date": "2026-01-03T10:00:00Z", "eventType": "downloadImported",
              "album": { "title": "Newer", "foreignAlbumId": "rg-2" },
              "artist": { "artistName": "Somebody", "foreignArtistId": "artist-1" } },
            { "id": 7, "date": "2026-01-03T11:00:00Z", "eventType": "grabbed" }
        ])))
        .mount(&server)
        .await;
    let imports = lidarr
        .recent_imports(Some("2026-01-01T00:00:00Z"))
        .await
        .unwrap();
    let titles: Vec<_> = imports
        .iter()
        .filter_map(|i| i.album_title.as_deref())
        .collect();
    assert_eq!(titles, ["Newer", "Older"]);
    let artists: Vec<_> = imports.iter().map(|i| i.artist_mbid.clone()).collect();
    assert_eq!(artists, [Some(Mbid::new("artist-1")), None]);
}

#[tokio::test]
async fn web_link_points_at_the_artist_page() {
    let (_server, lidarr) = setup().await;
    let url = lidarr.web_url_for_artist(&Mbid::new("abc")).unwrap();
    assert!(url.ends_with("/lidarr/artist/abc"), "{url}");
    let url = lidarr.web_url_for_album(&Mbid::new("rg")).unwrap();
    assert!(url.ends_with("/lidarr/album/rg"), "{url}");
    let url = lidarr.web_url_for_downloads().unwrap();
    assert!(url.ends_with("/lidarr/activity/queue"), "{url}");
    let url = lidarr.web_url_for_wanted().unwrap();
    assert!(url.ends_with("/lidarr/wanted/missing"), "{url}");
}

/// Mount a tracked artist, Lidarr ID 5, with these albums.
async fn mount_tracked_artist(server: &MockServer, albums: Value) {
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/artist"))
        .and(query_param("mbId", "band"))
        .respond_with(ok(json!([{
            "id": 5, "artistName": "Band", "foreignArtistId": "band", "monitored": false,
            "monitorNewItems": "new", "qualityProfileId": 2, "metadataProfileId": 3,
            "path": "/music/Band"
        }])))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/album"))
        .and(query_param("artistId", "5"))
        .respond_with(ok(albums))
        .mount(server)
        .await;
    mount_queue(server, json!([])).await;
}

/// Expect one POST or PUT with exactly this body.
async fn expect_sent(server: &MockServer, verb: &str, endpoint: &str, body: Value) {
    Mock::given(method(verb))
        .and(path(format!("/lidarr/api/v1/{endpoint}")))
        .and(body_json(body))
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({})))
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test]
async fn a_tracked_artist_comes_with_its_settings() {
    let (server, lidarr) = setup().await;
    let albums = json!([
        { "id": 1, "title": "Old", "foreignAlbumId": "old", "monitored": true,
          "releaseDate": "2004-03-02T00:00:00Z", "statistics": { "trackCount": 9, "trackFileCount": 9 } },
        { "id": 2, "title": "Undated", "foreignAlbumId": "undated" }
    ]);
    mount_tracked_artist(&server, albums).await;

    let band = Mbid::new("band");
    let artist = lidarr.artist(&band).await.unwrap().unwrap();
    let tracked = artist.tracked.unwrap();
    assert!(!tracked.monitored);
    assert_eq!(tracked.new_albums, NewAlbums::New);
    assert_eq!(tracked.quality_profile_id, Some(2));
    assert_eq!(tracked.metadata_profile_id, Some(3));

    let albums = lidarr.discography(&band).await.unwrap();
    assert!(albums[0].monitored, "also when it's complete");
    assert_eq!(albums[0].release_date.as_deref(), Some("2004-03-02"));
    assert!(!albums[1].monitored);
    assert_eq!(albums[1].release_date, None);
}

#[tokio::test]
async fn changing_an_artist_sends_only_the_changes() {
    let (server, lidarr) = setup().await;
    mount_tracked_artist(&server, json!([])).await;
    let band = Mbid::new("band");

    expect_sent(
        &server,
        "PUT",
        "artist/editor",
        json!({ "artistIds": [5], "monitored": true, "monitorNewItems": "none" }),
    )
    .await;
    let changes = ArtistChanges {
        monitored: Some(true),
        new_albums: Some(NewAlbums::None),
        ..ArtistChanges::default()
    };
    lidarr.change_artist(&band, &changes).await.unwrap();

    // Nothing to change, nothing sent.
    lidarr
        .change_artist(&band, &ArtistChanges::default())
        .await
        .unwrap();
}

#[tokio::test]
async fn another_metadata_profile_lists_the_albums_anew() {
    let (server, lidarr) = setup().await;
    mount_tracked_artist(&server, json!([])).await;
    let band = Mbid::new("band");

    expect_sent(
        &server,
        "PUT",
        "artist/editor",
        json!({ "artistIds": [5], "metadataProfileId": 4 }),
    )
    .await;
    expect_sent(
        &server,
        "POST",
        "command",
        json!({ "name": "RefreshArtist", "artistId": 5 }),
    )
    .await;
    let changes = ArtistChanges {
        metadata_profile_id: Some(4),
        ..ArtistChanges::default()
    };
    lidarr.change_artist(&band, &changes).await.unwrap();
}

#[tokio::test]
async fn monitoring_albums_once_uses_lidarrs_own_rules() {
    let (server, lidarr) = setup().await;
    mount_tracked_artist(&server, json!([])).await;
    expect_sent(
        &server,
        "POST",
        "albumstudio",
        json!({ "artist": [{ "id": 5 }], "monitoringOptions": { "monitor": "missing" } }),
    )
    .await;
    lidarr
        .monitor_albums(&Mbid::new("band"), MonitorMode::Missing)
        .await
        .unwrap();
}

#[tokio::test]
async fn searching_an_artist_looks_for_the_wanted_albums_only() {
    let (server, lidarr) = setup().await;
    let album = |id: i64, date: &str, monitored: bool, files: u32| {
        json!({ "id": id, "title": "Album", "foreignAlbumId": format!("rg-{id}"),
                "monitored": monitored, "releaseDate": date,
                "statistics": { "trackCount": 10, "trackFileCount": files } })
    };
    let albums = json!([
        album(1, "2001-01-01T00:00:00Z", true, 0),
        album(2, "2002-01-01T00:00:00Z", true, 4),
        album(3, "2003-01-01T00:00:00Z", true, 10),
        album(4, "2004-01-01T00:00:00Z", false, 0),
        album(5, "2999-01-01T00:00:00Z", true, 0),
    ]);
    mount_tracked_artist(&server, albums).await;
    expect_sent(
        &server,
        "POST",
        "command",
        json!({ "name": "AlbumSearch", "albumIds": [1, 2] }),
    )
    .await;
    assert_eq!(
        lidarr.search_artist_now(&Mbid::new("band")).await.unwrap(),
        2
    );
}

#[tokio::test]
async fn an_artist_lidarr_lacks_cant_be_changed() {
    let (server, lidarr) = setup().await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/artist"))
        .respond_with(ok(json!([])))
        .mount(&server)
        .await;
    let changes = ArtistChanges {
        monitored: Some(true),
        ..ArtistChanges::default()
    };
    let gone = Mbid::new("gone");
    assert!(matches!(
        lidarr.change_artist(&gone, &changes).await,
        Err(ProviderError::NotFound)
    ));
    assert!(matches!(
        lidarr.monitor_albums(&gone, MonitorMode::All).await,
        Err(ProviderError::NotFound)
    ));
    assert_eq!(lidarr.search_artist_now(&gone).await.unwrap(), 0);
}

#[tokio::test]
async fn wanted_albums_come_in_pages() {
    let (server, lidarr) = setup().await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/wanted/missing"))
        .and(query_param("page", "3"))
        .and(query_param("pageSize", "50"))
        .and(query_param("includeArtist", "true"))
        .and(query_param("monitored", "true"))
        .respond_with(ok(json!({
            "page": 3, "pageSize": 50, "totalRecords": 101,
            "records": [{
                "id": 7, "title": "Album", "foreignAlbumId": "rg", "monitored": true,
                "releaseDate": "2020-05-01T00:00:00Z", "lastSearchTime": "2026-12-01T10:00:00Z",
                "statistics": { "trackCount": 10, "trackFileCount": 4 },
                "artist": { "id": 5, "artistName": "Band", "foreignArtistId": "band" }
            }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let page = lidarr.wanted(100, 50).await.unwrap();
    assert_eq!(page.total, Some(101));
    let album = &page.items[0];
    assert_eq!(album.artist_name, "Band");
    assert_eq!(album.artist_mbid, Some(Mbid::new("band")));
    assert_eq!(
        album.state,
        AlbumAcquisitionState::Partial { have: 4, total: 10 }
    );
    assert_eq!(album.last_search.as_deref(), Some("2026-12-01T10:00:00Z"));
}

#[tokio::test]
async fn upcoming_albums_are_wanted_and_not_out_yet() {
    let (server, lidarr) = setup().await;
    let album = |title: &str, date: String, files: u32| {
        json!({ "id": 1, "title": title, "foreignAlbumId": title, "monitored": true,
                "releaseDate": format!("{date}T00:00:00Z"),
                "statistics": { "trackCount": 10, "trackFileCount": files } })
    };
    let (today, end) = (music_core::today(), music_core::days_from_today(365));
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/calendar"))
        .and(query_param("start", today.as_str()))
        .and(query_param("end", end.as_str()))
        .and(query_param("unmonitored", "false"))
        .and(query_param("includeArtist", "true"))
        .respond_with(ok(json!([
            album("later", music_core::days_from_today(90), 0),
            album("today", today.clone(), 0),
            album("leaked", music_core::days_from_today(5), 10),
            album("next", music_core::days_from_today(3), 0),
        ])))
        .mount(&server)
        .await;
    let upcoming = lidarr.upcoming().await.unwrap();
    let titles: Vec<_> = upcoming.iter().map(|album| album.title.as_str()).collect();
    assert_eq!(titles, ["next", "later"]);
}

#[tokio::test]
async fn searching_for_everything_is_lidarrs_own_command() {
    let (server, lidarr) = setup().await;
    expect_sent(
        &server,
        "POST",
        "command",
        json!({ "name": "MissingAlbumSearch" }),
    )
    .await;
    lidarr.search_wanted_now().await.unwrap();
}

/// Mount a wanted album, Lidarr ID 7.
async fn mount_tracked_album(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/album"))
        .and(query_param("foreignAlbumId", "rg"))
        .respond_with(ok(
            json!([{ "id": 7, "title": "Album", "foreignAlbumId": "rg" }]),
        ))
        .mount(server)
        .await;
}

#[tokio::test]
async fn releases_say_why_lidarr_would_skip_them() {
    let (server, lidarr) = setup().await;
    mount_tracked_album(&server).await;
    Mock::given(method("GET"))
        .and(path("/lidarr/api/v1/release"))
        .and(query_param("albumId", "7"))
        .respond_with(ok(json!([
            {
                "guid": "https://indexer/1_a", "indexerId": 3, "indexer": "Tracker",
                "title": "Band - Album (2020) [FLAC]", "size": 412_000_000,
                "age": 12, "ageMinutes": 17_300.5, "qualityWeight": 2101, "customFormatScore": -5,
                "quality": { "quality": { "id": 6, "name": "FLAC" }, "revision": { "version": 1 } },
                "protocol": "TorrentDownloadProtocol", "seeders": 14, "leechers": 2,
                "approved": true, "rejections": [], "downloadAllowed": true
            },
            {
                "guid": "b", "indexerId": 4, "title": "band_album", "protocol": "usenet",
                "age": -1, "seeders": null, "leechers": -3, "rejections": ["Unknown Artist"],
                "downloadAllowed": false
            }
        ])))
        .mount(&server)
        .await;
    let releases = lidarr.releases(&Mbid::new("rg")).await.unwrap();
    assert_eq!(
        releases[0],
        Release {
            id: "3_https://indexer/1_a".into(),
            title: "Band - Album (2020) [FLAC]".into(),
            indexer: Some("Tracker".into()),
            source: Some(ReleaseSource::Torrent),
            quality: Some("FLAC".into()),
            quality_rank: Some(2101),
            score: -5,
            size: Some(412_000_000),
            age: Some(Duration::from_secs(1_038_030)),
            seeders: Some(14),
            leechers: Some(2),
            rejections: Vec::new(),
        }
    );
    let other = &releases[1];
    assert_eq!(other.source, Some(ReleaseSource::Usenet));
    assert_eq!(other.age, None);
    assert_eq!(other.leechers, None);
    assert_eq!(
        other.rejections,
        ["Unknown Artist", "Lidarr may need your help to import it"]
    );
}

#[tokio::test]
async fn a_chosen_release_is_downloaded_for_its_album() {
    let (server, lidarr) = setup().await;
    mount_tracked_album(&server).await;
    expect_sent(
        &server,
        "POST",
        "release",
        json!({ "guid": "https://indexer/1_a", "indexerId": 3, "albumId": 7 }),
    )
    .await;
    let album = Mbid::new("rg");
    lidarr
        .download_release(&album, "3_https://indexer/1_a")
        .await
        .unwrap();
    // Lidarr answers 404 once it has forgotten the search.
    assert!(matches!(
        lidarr.download_release(&album, "3_old").await,
        Err(ProviderError::NotFound)
    ));
}
