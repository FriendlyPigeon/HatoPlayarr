//! Lidarr provider against a mock server: request flows, discography state, activity.

use acquire_lidarr::{LidarrConfig, LidarrProvider};
use music_core::{
    AcquisitionProvider, AlbumAcquisitionState, Mbid, ProviderError, RequestOptions, RequestTarget,
};
use serde_json::{Value, json};
use wiremock::matchers::{body_partial_json, header, method, path, query_param};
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
                "addOptions": { "monitor": "none" }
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
            "monitored": false,
            "monitorNewItems": "none",
            "rootFolderPath": "/music",
            "addOptions": { "monitor": "none", "searchForMissingAlbums": false }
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
    assert_eq!(items[0].album_mbid, Some(Mbid::new("rg-new")));
    assert_eq!(
        items[0].time_left,
        Some(std::time::Duration::from_secs(120))
    );
    assert_eq!(items[0].error, None);
    assert_eq!(items[1].status, "importPending");
    assert_eq!(
        items[1].error.as_deref(),
        Some("Album match is not close enough")
    );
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
              "album": { "title": "Newer", "foreignAlbumId": "rg-2" } },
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
}

#[tokio::test]
async fn web_link_points_at_the_artist_page() {
    let (_server, lidarr) = setup().await;
    let url = lidarr.web_url_for_artist(&Mbid::new("abc")).unwrap();
    assert!(url.ends_with("/lidarr/artist/abc"), "{url}");
}
