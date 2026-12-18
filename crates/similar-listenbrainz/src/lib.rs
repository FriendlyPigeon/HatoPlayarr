//! ListenBrainz, needing no account or key:
//! - [`ListenBrainz`]: a [`SimilarityProvider`] using the Labs similar-artists dataset, ported
//!   from the Feishin fork.
//! - [`ListenBrainzProfiles`]: an [`ArtistProfileProvider`](music_core::ArtistProfileProvider) for genres,
//!   links and releases.
//!
//! Results are cached for a day.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use music_core::{Mbid, ProviderError, Result, SimilarArtist, SimilarityProvider};
use serde::Deserialize;
use url::Url;

pub const DEFAULT_URL: &str = "https://labs.api.listenbrainz.org/similar-artists/json";
/// The long-history session model the fork uses; results come back sorted by score.
const ALGORITHM: &str =
    "session_based_days_7500_session_300_contribution_5_threshold_10_limit_100_filter_True_skip_30";
pub(crate) const CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const CACHE_MAX: usize = 500;

mod profile;

pub use profile::{DEFAULT_API_URL, ListenBrainzProfiles};

/// The HTTP client both providers use.
pub(crate) fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("desktop-player/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap_or_default()
}

#[derive(Debug, Deserialize)]
struct WireArtist {
    #[serde(default)]
    artist_mbid: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    score: Option<f32>,
}

pub struct ListenBrainz {
    http: reqwest::Client,
    url: Url,
    cache: Mutex<HashMap<Mbid, (Instant, Vec<SimilarArtist>)>>,
}

impl ListenBrainz {
    pub fn new() -> Self {
        Self::with_url(DEFAULT_URL.parse().expect("valid URL"))
    }

    /// For tests or a self-hosted mirror.
    pub fn with_url(url: Url) -> Self {
        Self {
            http: http_client(),
            url,
            cache: Mutex::new(HashMap::new()),
        }
    }

    fn cached(&self, mbid: &Mbid) -> Option<Vec<SimilarArtist>> {
        let cache = self.cache.lock().ok()?;
        let (at, artists) = cache.get(mbid)?;
        (at.elapsed() < CACHE_TTL).then(|| artists.clone())
    }

    fn store(&self, mbid: &Mbid, artists: &[SimilarArtist]) {
        if let Ok(mut cache) = self.cache.lock() {
            if cache.len() >= CACHE_MAX {
                cache.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
                if cache.len() >= CACHE_MAX {
                    cache.clear();
                }
            }
            cache.insert(mbid.clone(), (Instant::now(), artists.to_vec()));
        }
    }

    async fn fetch(&self, mbid: &Mbid) -> Result<Vec<SimilarArtist>> {
        let response = self
            .http
            .get(self.url.clone())
            .query(&[("algorithm", ALGORITHM), ("artist_mbids", mbid.as_str())])
            .send()
            .await
            .map_err(|e| ProviderError::Network(e.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(ProviderError::Server {
                code: i64::from(status.as_u16()),
                message: format!("ListenBrainz answered {status}"),
            });
        }
        let artists: Vec<WireArtist> = response
            .json()
            .await
            .map_err(|e| ProviderError::Decode(e.to_string()))?;
        Ok(artists
            .into_iter()
            .filter_map(|artist| {
                let id = artist
                    .artist_mbid
                    .filter(|id| !id.is_empty() && id != mbid.as_str())?;
                Some(SimilarArtist {
                    mbid: Mbid::new(id),
                    name: artist.name,
                    score: artist.score,
                })
            })
            .collect())
    }
}

impl Default for ListenBrainz {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl SimilarityProvider for ListenBrainz {
    fn name(&self) -> &str {
        "ListenBrainz"
    }

    async fn similar_artists(&self, artist: &Mbid, limit: u32) -> Result<Vec<SimilarArtist>> {
        let all = match self.cached(artist) {
            Some(all) => all,
            None => {
                let all = self.fetch(artist).await?;
                self.store(artist, &all);
                all
            }
        };
        Ok(all.into_iter().take(limit as usize).collect())
    }
}
