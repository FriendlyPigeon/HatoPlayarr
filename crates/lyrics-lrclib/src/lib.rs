//! [`LyricsProvider`] backed by LRCLIB (lrclib.net), the open synced-lyrics database Feishin
//! also looks lyrics up in. No account or key needed.
//!
//! A song is looked up by its exact signature first (title, artist, album and duration, which
//! LRCLIB matches within a couple of seconds); failing that, a search by title and artist is
//! narrowed to results with the same title, artist and length.

use std::time::Duration;

use async_trait::async_trait;
use music_core::text::normalize_name;
use music_core::{Lyrics, LyricsProvider, ProviderError, Result, Song};
use reqwest::StatusCode;
use serde::Deserialize;
use url::Url;

pub const DEFAULT_URL: &str = "https://lrclib.net/api/";
/// Search results further off than this are another edit or recording, so their timings
/// wouldn't line up.
const DURATION_TOLERANCE_SECS: f64 = 3.0;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Record {
    track_name: String,
    artist_name: String,
    /// Seconds.
    duration: Option<f64>,
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

impl Record {
    fn synced(&self) -> Option<&str> {
        self.synced_lyrics
            .as_deref()
            .filter(|t| !t.trim().is_empty())
    }

    fn plain(&self) -> Option<&str> {
        self.plain_lyrics
            .as_deref()
            .filter(|t| !t.trim().is_empty())
    }

    /// Synced lyrics if the record has them, else plain.
    fn lyrics(&self) -> Option<Lyrics> {
        self.synced()
            .map(Lyrics::from_lrc)
            .filter(|lyrics| !lyrics.lines.is_empty())
            .or_else(|| self.plain().map(Lyrics::plain))
    }
}

pub struct LrcLib {
    http: reqwest::Client,
    base: Url,
}

impl LrcLib {
    pub fn new() -> Self {
        Self::with_url(DEFAULT_URL.parse().expect("valid URL"))
    }

    /// For tests or a self-hosted instance; `base` is the API root, ending in `/api/`.
    pub fn with_url(base: Url) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("desktop-player/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            // `/get` may consult other sources before answering.
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        Self { http, base }
    }

    async fn request<T: serde::de::DeserializeOwned>(
        &self,
        endpoint: &str,
        query: &[(&str, String)],
    ) -> Result<Option<T>> {
        let url = self
            .base
            .join(endpoint)
            .map_err(|e| ProviderError::Other(e.to_string()))?;
        let response = self
            .http
            .get(url)
            .query(query)
            .send()
            .await
            .map_err(|e| ProviderError::Network(e.to_string()))?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(ProviderError::Server {
                code: i64::from(status.as_u16()),
                message: format!("LRCLIB answered {status}"),
            });
        }
        response
            .json()
            .await
            .map(Some)
            .map_err(|e| ProviderError::Decode(e.to_string()))
    }
}

impl Default for LrcLib {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl LyricsProvider for LrcLib {
    fn name(&self) -> &str {
        "lrclib.net"
    }

    async fn lyrics(&self, song: &Song) -> Result<Option<Lyrics>> {
        let Some(artist) = song.artists.first().map(|a| a.name.as_str()) else {
            return Ok(None);
        };
        if song.title.trim().is_empty() || artist.trim().is_empty() {
            return Ok(None);
        }
        let duration = song.duration.map(|d| d.as_secs_f64());

        if let (Some(album), Some(seconds)) = (song.album.as_deref(), duration) {
            let query = [
                ("track_name", song.title.clone()),
                ("artist_name", artist.to_owned()),
                ("album_name", album.to_owned()),
                ("duration", format!("{}", seconds.round() as u64)),
            ];
            let exact: Option<Record> = self.request("get", &query).await?;
            if let Some(lyrics) = exact.and_then(|record| record.lyrics()) {
                return Ok(Some(lyrics));
            }
        }

        let query = [
            ("track_name", song.title.clone()),
            ("artist_name", artist.to_owned()),
        ];
        let results: Vec<Record> = self.request("search", &query).await?.unwrap_or_default();
        Ok(best_match(&results, song, duration).and_then(Record::lyrics))
    }
}

/// The closest search result: same title (or the same apart from a "(Remastered)"-style
/// suffix), one of the song's artists, and a similar length when both are known. Synced lyrics
/// win, then the nearest length.
fn best_match<'a>(results: &'a [Record], song: &Song, duration: Option<f64>) -> Option<&'a Record> {
    let title = normalize_name(&song.title);
    let base = normalize_name(base_title(&song.title));
    let artists: Vec<String> = song
        .artists
        .iter()
        .map(|a| normalize_name(&a.name))
        .filter(|a| !a.is_empty())
        .collect();
    let same_title = |record: &Record| {
        normalize_name(&record.track_name) == title
            || normalize_name(base_title(&record.track_name)) == base
    };
    let same_artist = |record: &Record| {
        let theirs = normalize_name(&record.artist_name);
        !theirs.is_empty()
            && artists
                .iter()
                .any(|ours| theirs.contains(ours.as_str()) || ours.contains(theirs.as_str()))
    };
    let distance = |record: &Record| match (duration, record.duration) {
        (Some(ours), Some(theirs)) => (ours - theirs).abs(),
        _ => 0.0,
    };
    results
        .iter()
        .filter(|r| !r.instrumental && (r.synced().is_some() || r.plain().is_some()))
        .filter(|r| same_title(r) && same_artist(r))
        .filter(|r| distance(r) <= DURATION_TOLERANCE_SECS)
        .min_by(|a, b| {
            (a.synced().is_none(), distance(a))
                .partial_cmp(&(b.synced().is_none(), distance(b)))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
}

/// "Song (Remastered 2011)", "Song [Live]" and "Song - Single Edit" are all "Song".
fn base_title(title: &str) -> &str {
    let cut = [title.find('('), title.find('['), title.find(" - ")]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(title.len());
    match title[..cut].trim() {
        "" => title,
        base => base,
    }
}

#[cfg(test)]
mod tests {
    use super::base_title;

    #[test]
    fn base_title_drops_version_suffixes() {
        assert_eq!(base_title("Song (Remastered 2011)"), "Song");
        assert_eq!(base_title("Song [Live]"), "Song");
        assert_eq!(base_title("Song - Single Edit"), "Song");
        assert_eq!(base_title("(Intro)"), "(Intro)");
        assert_eq!(base_title("Plain"), "Plain");
    }
}
