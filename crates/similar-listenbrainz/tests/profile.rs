use music_core::{AlbumAcquisitionState, ArtistProfileProvider, Mbid, ProviderError};
use serde_json::json;
use similar_listenbrainz::ListenBrainzProfiles;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn provider(server: &MockServer) -> ListenBrainzProfiles {
    // No trailing slash: the provider adds it so endpoints join under /1/.
    ListenBrainzProfiles::with_url(format!("{}/1", server.uri()).parse().unwrap())
}

async fn mount_listeners(server: &MockServer, response: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path("/1/popularity/artist"))
        .and(body_json(json!({ "artist_mbids": ["seed"] })))
        .respond_with(response)
        .mount(server)
        .await;
}

#[tokio::test]
async fn reads_genres_links_and_releases_once() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1/metadata/artist/"))
        .and(query_param("artist_mbids", "seed"))
        .and(query_param("inc", "tag release_group"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "artist_mbid": "seed",
            "name": "Seed Band",
            "type": "Group",
            "area": "Finland",
            "begin_year": 2004,
            "end_year": null,
            "rels": {
                "wikidata": "https://www.wikidata.org/wiki/Q1",
                "streaming": "https://open.spotify.com/artist/x",
                "bandcamp": "https://seedband.bandcamp.com/",
                "official homepage": "https://seed.example/",
                "youtube": "javascript:alert(1)",
                "free streaming": "https://www.deezer.com/artist/1"
            },
            "tag": { "artist": [
                { "tag": "seen live", "count": 40 },
                { "tag": "shoegaze", "count": 3, "genre_mbid": "g1" },
                { "tag": "dream pop", "count": 9, "genre_mbid": "g2" },
                { "tag": "Dream Pop", "count": 2, "genre_mbid": "g2" },
                { "tag": "nu metal", "count": -1, "genre_mbid": "g3" }
            ]},
            "release_group": [
                { "mbid": "rg-old", "name": "First", "type": "Album", "date": "2006-03-01",
                  "caa_id": 123, "caa_release_mbid": "rel-1", "artist_credit_name": "Seed Band" },
                { "mbid": "rg-undated", "name": "Demos", "type": "EP" },
                { "mbid": "rg-new", "name": "Live at Home", "type": "Album",
                  "secondary_types": ["Live"], "date": "2019", "artist_credit_name": "Seed Band & Friend" },
                { "mbid": "rg-mid", "name": "Odds", "type": null, "date": "2006-11-20" },
                { "mbid": "", "name": "No ID" }
            ]
        }])))
        .expect(1)
        .mount(&server)
        .await;
    mount_listeners(
        &server,
        ResponseTemplate::new(200).set_body_json(json!([
            { "artist_mbid": "seed", "total_listen_count": 99, "total_user_count": 1234 }
        ])),
    )
    .await;
    let provider = provider(&server);

    let profile = provider
        .artist_profile(&Mbid::new("seed"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(profile.name, "Seed Band");
    assert_eq!(profile.kind.as_deref(), Some("Group"));
    assert_eq!(profile.area.as_deref(), Some("Finland"));
    assert_eq!((profile.begin_year, profile.end_year), (Some(2004), None));
    assert_eq!(profile.listeners, Some(1234));
    // Genres only, most voted first, without repeats or down-voted ones.
    assert_eq!(profile.genres, ["dream pop", "shoegaze"]);
    // Web links only, in a fixed order, with friendly names.
    let links: Vec<_> = profile
        .links
        .iter()
        .map(|l| (l.label.as_str(), l.url.as_str()))
        .collect();
    assert_eq!(
        links,
        [
            ("Website", "https://seed.example/"),
            ("Bandcamp", "https://seedband.bandcamp.com/"),
            ("Spotify", "https://open.spotify.com/artist/x"),
            ("Deezer", "https://www.deezer.com/artist/1"),
        ]
    );
    // Newest first, undated last, nameless ones dropped.
    let titles: Vec<_> = profile.releases.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(titles, ["Live at Home", "Odds", "First", "Demos"]);
    let live = &profile.releases[0];
    assert_eq!(live.release_type, "album");
    assert_eq!(live.secondary_types, ["live"]);
    assert_eq!(live.year, Some(2019));
    assert_eq!(live.artist_name, "Seed Band & Friend");
    assert_eq!(live.artist_mbid, Some(Mbid::new("seed")));
    assert_eq!(live.state, AlbumAcquisitionState::NotTracked);
    assert_eq!(live.cover_url, None);
    assert_eq!(profile.releases[1].release_type, "other");
    assert_eq!(profile.releases[1].artist_name, "Seed Band");
    assert_eq!(
        profile.releases[2].cover_url.as_deref(),
        Some("https://coverartarchive.org/release/rel-1/123-500.jpg")
    );

    // Served from the cache: the metadata mock expects one request.
    let again = provider.artist_profile(&Mbid::new("seed")).await.unwrap();
    assert_eq!(again, Some(profile));
}

#[tokio::test]
async fn unknown_artists_have_no_profile() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1/metadata/artist/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    mount_listeners(
        &server,
        ResponseTemplate::new(200).set_body_json(json!([null])),
    )
    .await;

    let profile = provider(&server)
        .artist_profile(&Mbid::new("seed"))
        .await
        .unwrap();
    assert_eq!(profile, None);
}

#[tokio::test]
async fn a_missing_listener_count_keeps_the_profile() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1/metadata/artist/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "name": "Seed Band" }])))
        .mount(&server)
        .await;
    mount_listeners(
        &server,
        ResponseTemplate::new(401).set_body_json(json!({ "code": 401, "error": "token" })),
    )
    .await;

    let profile = provider(&server)
        .artist_profile(&Mbid::new("seed"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(profile.name, "Seed Band");
    assert_eq!(profile.listeners, None);
    assert!(profile.genres.is_empty() && profile.releases.is_empty());
}

#[tokio::test]
async fn refused_metadata_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1/metadata/artist/"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    mount_listeners(&server, ResponseTemplate::new(503)).await;

    let error = provider(&server)
        .artist_profile(&Mbid::new("seed"))
        .await
        .unwrap_err();
    assert!(matches!(error, ProviderError::Server { code: 503, .. }));
}

#[tokio::test]
async fn lists_an_albums_songs_by_disc_once() {
    let server = MockServer::start().await;
    let track = |name: &str, position: u32, length: Option<u64>| {
        json!({ "name": name, "position": position, "length": length, "recording_mbid": "r",
                "artists": [{ "artist_credit_name": "Seed Band" }] })
    };
    Mock::given(method("GET"))
        .and(path("/1/metadata/release_group/"))
        .and(query_param("release_group_mbids", "rg"))
        .and(query_param("inc", "recording"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "rg": {
            "release_group": { "name": "Double Album", "type": "Album" },
            "recording": { "release_mbid": "release", "mediums": [
                { "position": 2, "format": "CD", "name": "", "tracks": [
                    track("Third", 1, Some(280_946))
                ]},
                { "position": 1, "format": "CD", "name": "", "tracks": [
                    track("Second", 2, None),
                    track("First", 1, Some(199_560))
                ]}
            ]}
        }})))
        .expect(1)
        .mount(&server)
        .await;

    let provider = provider(&server);
    let songs = provider.album_tracks(&Mbid::new("rg")).await.unwrap();
    let rows: Vec<_> = songs
        .iter()
        .map(|song| {
            (
                song.title.as_str(),
                song.disc,
                song.track_number.as_deref(),
                song.duration.map(|duration| duration.as_millis()),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("First", Some(1), Some("1"), Some(199_560)),
            ("Second", Some(1), Some("2"), None),
            ("Third", Some(2), Some("1"), Some(280_946)),
        ]
    );
    // Cached: the mock allows only one request.
    let again = provider.album_tracks(&Mbid::new("rg")).await.unwrap();
    assert_eq!(again, songs);
}

#[tokio::test]
async fn albums_without_songs() {
    let server = MockServer::start().await;
    let answer = |mbid: &'static str, response| {
        Mock::given(method("GET"))
            .and(path("/1/metadata/release_group/"))
            .and(query_param("release_group_mbids", mbid))
            .respond_with(response)
    };
    let ok = |body| ResponseTemplate::new(200).set_body_json(body);
    answer("unknown", ok(json!({}))).mount(&server).await;
    let bare = json!({ "bare": { "release_group": {}, "recording": { "mediums": null } } });
    answer("bare", ok(bare)).mount(&server).await;
    answer("down", ResponseTemplate::new(503))
        .mount(&server)
        .await;

    let provider = provider(&server);
    for mbid in ["unknown", "bare"] {
        let songs = provider.album_tracks(&Mbid::new(mbid)).await.unwrap();
        assert!(songs.is_empty(), "{mbid}");
    }
    let error = provider.album_tracks(&Mbid::new("down")).await.unwrap_err();
    assert!(matches!(error, ProviderError::Server { code: 503, .. }));
}
