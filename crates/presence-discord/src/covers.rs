//! Public addresses of album covers. Discord fetches pictures itself, so they have to be on the
//! internet: they come from the Cover Art Archive, found by the album's MusicBrainz ID or,
//! failing that, by looking the album up on MusicBrainz.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use music_core::text::normalize_name;
use music_core::{Mbid, PlayingAlbum};
use reqwest::{Response, StatusCode, redirect};
use serde::Deserialize;
use url::Url;

/// MusicBrainz often answers "busy, try again", for many seconds on end. A cover may still come
/// while its song plays, so ask this many times in all, about a minute.
const ATTEMPTS: u32 = 8;
/// The pauses between them double up to this many times the first.
const LONGEST_PAUSE: u32 = 8;
const SEARCH_LIMIT: &str = "10";
/// "Album (Deluxe Edition)" has the album's own cover. "Album (Live)" doesn't, and neither does
/// "Album (Somebody's Version)".
const EDITION_WORDS: [&str; 10] = [
    "deluxe",
    "edition",
    "remaster",
    "remastered",
    "expanded",
    "anniversary",
    "bonus",
    "reissue",
    "explicit",
    "disc",
];

/// Where covers are looked up.
#[derive(Debug, Clone)]
pub struct CoverSources {
    /// API root, ending in `/ws/2/`.
    pub musicbrainz: Url,
    pub cover_art_archive: Url,
    /// How long to wait after the first "busy". MusicBrainz allows one request a second.
    pub retry: Duration,
}

impl Default for CoverSources {
    fn default() -> Self {
        Self {
            musicbrainz: "https://musicbrainz.org/ws/2/".parse().expect("valid URL"),
            cover_art_archive: "https://coverartarchive.org/".parse().expect("valid URL"),
            retry: Duration::from_millis(1500),
        }
    }
}

/// Nobody could answer; the next song on the album may ask again.
#[derive(Debug)]
struct Unavailable(String);

pub struct Covers {
    http: reqwest::Client,
    sources: CoverSources,
    /// What's been looked up, `None` for albums that have no cover to be found.
    known: Mutex<HashMap<PlayingAlbum, Option<Url>>>,
}

impl Covers {
    pub fn new(sources: CoverSources) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("hatoplayarr/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            // The archive redirects to the picture if there is one, and that's all we ask.
            .redirect(redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self {
            http,
            sources,
            known: Mutex::default(),
        }
    }

    /// What an earlier [`find`](Self::find) came up with, if there was one.
    pub fn known(&self, album: &PlayingAlbum) -> Option<Option<Url>> {
        self.known.lock().ok()?.get(album).cloned()
    }

    pub async fn find(&self, album: &PlayingAlbum) -> Option<Url> {
        if let Some(known) = self.known(album) {
            return known;
        }
        match self.look_up(album).await {
            Ok(cover) => {
                if let Ok(mut known) = self.known.lock() {
                    known.insert(album.clone(), cover.clone());
                }
                cover
            }
            Err(Unavailable(error)) => {
                tracing::debug!(%error, "couldn't look for a cover");
                None
            }
        }
    }

    async fn look_up(&self, album: &PlayingAlbum) -> Result<Option<Url>, Unavailable> {
        let ids = [
            ("release", &album.release),
            ("release-group", &album.release_group),
        ];
        for (kind, id) in ids {
            if let Some(id) = id
                && let Some(cover) = self.cover_of(kind, id).await?
            {
                return Ok(Some(cover));
            }
        }
        for id in self.search(album).await? {
            if let Some(cover) = self.cover_of("release-group", &id).await? {
                return Ok(Some(cover));
            }
        }
        Ok(None)
    }

    /// The archive's address for this cover, if it has one.
    async fn cover_of(&self, kind: &str, id: &Mbid) -> Result<Option<Url>, Unavailable> {
        // IDs come from file tags, which can hold anything.
        if !is_uuid(id.as_str()) {
            return Ok(None);
        }
        let url = self
            .sources
            .cover_art_archive
            .join(&format!("{kind}/{id}/front-500"))
            .map_err(|error| Unavailable(error.to_string()))?;
        let status = self.get(&url).await?.status();
        if status.is_success() || status.is_redirection() {
            Ok(Some(url))
        } else if status.is_client_error() {
            Ok(None)
        } else {
            Err(Unavailable(format!("the archive answered {status}")))
        }
    }

    /// Release groups with the album's title and artist, best match first.
    async fn search(&self, album: &PlayingAlbum) -> Result<Vec<Mbid>, Unavailable> {
        let (full, short) = (album.title.trim(), without_edition(&album.title));
        if full.is_empty() || album.artist.trim().is_empty() {
            return Ok(Vec::new());
        }
        let mut titles = format!("releasegroup:{}", quoted(full));
        if short != full {
            titles = format!("({titles} OR releasegroup:{})", quoted(short));
        }
        let query = format!("{titles} AND artist:{}", quoted(&album.artist));
        let mut url = self
            .sources
            .musicbrainz
            .join("release-group/")
            .map_err(|error| Unavailable(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("query", &query)
            .append_pair("limit", SEARCH_LIMIT)
            .append_pair("fmt", "json");
        let response = self.get(&url).await?;
        let status = response.status();
        if !status.is_success() {
            return Err(Unavailable(format!("MusicBrainz answered {status}")));
        }
        let found: Found = response
            .json()
            .await
            .map_err(|error| Unavailable(error.to_string()))?;
        let (exact, others): (Vec<_>, Vec<_>) = found
            .release_groups
            .into_iter()
            .filter(|group| group.is_by(&album.artist))
            .partition(|group| same_name(&group.title, full));
        let same_album = others
            .into_iter()
            .filter(|group| same_name(without_edition(&group.title), short));
        Ok(exact
            .into_iter()
            .chain(same_album)
            .map(|group| Mbid::from(group.id))
            .collect())
    }

    /// Asks again while the server is busy.
    async fn get(&self, url: &Url) -> Result<Response, Unavailable> {
        let mut wait = self.sources.retry;
        let mut attempt = 1;
        loop {
            let response = self.http.get(url.clone()).send().await;
            let busy = match &response {
                Ok(response) => matches!(
                    response.status(),
                    StatusCode::SERVICE_UNAVAILABLE | StatusCode::TOO_MANY_REQUESTS
                ),
                Err(_) => false,
            };
            if !busy || attempt == ATTEMPTS {
                return response.map_err(|error| Unavailable(error.without_url().to_string()));
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(self.sources.retry * LONGEST_PAUSE);
            attempt += 1;
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Found {
    #[serde(default)]
    release_groups: Vec<ReleaseGroup>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct ReleaseGroup {
    id: String,
    title: String,
    #[serde(default)]
    artist_credit: Vec<Credit>,
}

#[derive(Debug, Deserialize)]
struct Credit {
    /// As printed on this album.
    name: String,
    /// What comes between this name and the next, like " & ".
    #[serde(default)]
    joinphrase: String,
    artist: CreditedArtist,
}

#[derive(Debug, Deserialize)]
struct CreditedArtist {
    name: String,
}

impl ReleaseGroup {
    fn is_by(&self, artist: &str) -> bool {
        let full: String = self
            .artist_credit
            .iter()
            .flat_map(|credit| [credit.name.as_str(), credit.joinphrase.as_str()])
            .collect();
        same_name(&full, artist)
            || self.artist_credit.iter().any(|credit| {
                same_name(&credit.name, artist) || same_name(&credit.artist.name, artist)
            })
    }
}

fn same_name(a: &str, b: &str) -> bool {
    let (left, right) = (normalize_name(a), normalize_name(b));
    // Some names are nothing but punctuation.
    if left.is_empty() || right.is_empty() {
        a.trim() == b.trim()
    } else {
        left == right
    }
}

/// "Album (Deluxe Edition) [Remastered]" is "Album".
fn without_edition(title: &str) -> &str {
    let mut title = title.trim();
    loop {
        let open = match title.chars().last() {
            Some(')') => title.rfind('('),
            Some(']') => title.rfind('['),
            _ => title.rfind(" - "),
        };
        let Some(open) = open.filter(|open| *open > 0) else {
            return title;
        };
        let suffix = title[open..].to_lowercase();
        let mut words = suffix.split(|c: char| !c.is_alphanumeric());
        if !words.any(|word| EDITION_WORDS.contains(&word)) {
            return title;
        }
        title = title[..open].trim_end();
    }
}

/// A phrase in MusicBrainz's search syntax.
fn quoted(text: &str) -> String {
    let escaped = text.trim().replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.char_indices().all(|(at, c)| match at {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_editions_are_dropped_from_titles() {
        for (title, album) in [
            ("Album", "Album"),
            ("Album (Deluxe Edition)", "Album"),
            ("Album [2011 Remaster] (Bonus Tracks)", "Album"),
            ("Album - Remastered", "Album"),
            ("Album (Live)", "Album (Live)"),
            ("Album (Artist's Version)", "Album (Artist's Version)"),
            ("Album - Discovery Sessions", "Album - Discovery Sessions"),
            ("Album - Live in Paris", "Album - Live in Paris"),
            ("(Remastered)", "(Remastered)"),
            ("アルバム（初回）", "アルバム（初回）"),
        ] {
            assert_eq!(without_edition(title), album, "{title}");
        }
    }

    #[test]
    fn names_match_loosely_but_not_partly() {
        assert!(same_name("Sigur Rós", "sigur ros"));
        assert!(!same_name("Queen", "Queens of the Stone Age"));
        assert!(same_name("!!!", "!!!"));
        assert!(!same_name("!!!", "???"));
        assert!(!same_name("!!!", "Queen"));
    }

    #[test]
    fn odd_tags_are_not_ids() {
        assert!(is_uuid("48117b90-a16e-34ca-a514-19c702df1158"));
        assert!(!is_uuid("../../../etc/passwd-aaaaaaaaaaaaaaaaaa"));
        assert!(!is_uuid(""));
    }

    #[test]
    fn quotes_in_titles_are_escaped() {
        assert_eq!(quoted(r#"a "b" \ c"#), r#""a \"b\" \\ c""#);
    }
}
