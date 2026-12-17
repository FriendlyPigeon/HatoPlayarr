use music_core::{Mbid, SimilarityProvider};
use serde_json::json;
use similar_listenbrainz::ListenBrainz;
use wiremock::matchers::{method, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn filters_the_seed_and_caches() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(query_param("artist_mbids", "seed"))
        .and(query_param("algorithm", "session_based_days_7500_session_300_contribution_5_threshold_10_limit_100_filter_True_skip_30"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "artist_mbid": "seed", "name": "Seed", "score": 999 },
            { "artist_mbid": "a", "name": "Alpha", "score": 120, "type": "Group" },
            { "artist_mbid": "", "name": "No ID" },
            { "artist_mbid": "b", "name": "Beta", "score": 80 }
        ])))
        .expect(1)
        .mount(&server)
        .await;
    let provider = ListenBrainz::with_url(
        format!("{}/similar-artists/json", server.uri())
            .parse()
            .unwrap(),
    );

    let similar = provider
        .similar_artists(&Mbid::new("seed"), 10)
        .await
        .unwrap();
    let names: Vec<_> = similar.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Alpha", "Beta"]);
    assert_eq!(similar[0].score, Some(120.0));

    // Second call (smaller limit) is served from the cache: the mock expects one request.
    let top = provider
        .similar_artists(&Mbid::new("seed"), 1)
        .await
        .unwrap();
    assert_eq!(top.len(), 1);
}

#[tokio::test]
async fn server_errors_surface() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let provider = ListenBrainz::with_url(server.uri().parse().unwrap());
    assert!(provider.similar_artists(&Mbid::new("x"), 5).await.is_err());
}
