//! Auto DJ: keeps the queue going with library tracks similar to what's playing.
//!
//! A port of Feishin's Auto DJ tiers, plus one new tier: artists similar to the current one
//! (from a [`SimilarityProvider`] such as ListenBrainz) that are also in the library. That tier
//! needs no Last.fm key. Similar artists *not* in the library come back as suggestions for the
//! UI; Auto DJ never requests music itself.

use std::collections::{HashMap, HashSet};

use music_core::text::normalize_name;
use music_core::{
    AlbumId, Artist, ArtistId, LibraryProvider, Mbid, RandomSongsQuery, SimilarArtist,
    SimilarityProvider, Song, SongId,
};
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AutoDjMode {
    #[default]
    Songs,
    Albums,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AutoDjStrategy {
    /// Similar songs, then similar artists, genre, same artist, and random as a last resort.
    #[default]
    Similar,
    LibraryRandom,
}

impl std::fmt::Display for AutoDjMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            AutoDjMode::Songs => "Songs",
            AutoDjMode::Albums => "Whole albums",
        })
    }
}

impl std::fmt::Display for AutoDjStrategy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            AutoDjStrategy::Similar => "Similar music",
            AutoDjStrategy::LibraryRandom => "Random from library",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoDjSettings {
    pub enabled: bool,
    /// Add more when fewer than this many items are left after the current one.
    pub timing: usize,
    /// Songs (or albums, in album mode) to add each time.
    pub item_count: usize,
    pub mode: AutoDjMode,
    pub strategy: AutoDjStrategy,
    /// Stop after the first tier that found anything, instead of filling up with broader tiers.
    pub only_similar: bool,
    pub allow_duplicates: bool,
    /// Recently played songs to avoid repeating.
    pub history: usize,
}

impl Default for AutoDjSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            timing: 2,
            item_count: 10,
            mode: AutoDjMode::Songs,
            strategy: AutoDjStrategy::Similar,
            only_similar: false,
            allow_duplicates: false,
            history: 100,
        }
    }
}

/// Maps similar-artist results (MBID + name) onto library artists.
#[derive(Debug, Clone, Default)]
pub struct LibraryArtistIndex {
    by_mbid: HashMap<Mbid, ArtistId>,
    by_name: HashMap<String, ArtistId>,
    mbid_by_id: HashMap<ArtistId, Mbid>,
}

impl LibraryArtistIndex {
    pub fn new(artists: &[Artist]) -> Self {
        let mut index = Self::default();
        for artist in artists {
            if let Some(mbid) = &artist.mbid {
                index.by_mbid.insert(mbid.clone(), artist.id.clone());
                index.mbid_by_id.insert(artist.id.clone(), mbid.clone());
            }
            let key = normalize_name(&artist.name);
            if !key.is_empty() {
                index
                    .by_name
                    .entry(key)
                    .or_insert_with(|| artist.id.clone());
            }
        }
        index
    }

    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    /// The library artist with this MBID, or failing that, exactly this (normalized) name.
    pub fn find(&self, mbid: &Mbid, name: &str) -> Option<&ArtistId> {
        self.by_mbid
            .get(mbid)
            .or_else(|| self.by_name.get(&normalize_name(name)))
    }

    pub fn mbid_of(&self, id: &ArtistId) -> Option<&Mbid> {
        self.mbid_by_id.get(id)
    }
}

/// What to fill the queue from.
#[derive(Debug, Clone)]
pub struct AutoDjRequest {
    pub seed: Song,
    /// Songs not to add (already queued or recently played).
    pub exclude: HashSet<SongId>,
    /// Albums already queued (album mode).
    pub exclude_albums: HashSet<AlbumId>,
    /// Primary artist of the last queued item, to avoid the same artist back to back.
    pub previous_artist: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AutoDjOutcome {
    pub songs: Vec<Song>,
    /// Similar artists that aren't in the library, most similar first.
    pub suggestions: Vec<SimilarArtist>,
    /// How many songs each tier contributed, for logging.
    pub tiers: Vec<(&'static str, usize)>,
}

const SUGGESTION_LIMIT: usize = 12;
/// Similar artists considered per run, and how many of those to sample songs from.
const SIMILAR_ARTIST_POOL: usize = 15;
const SIMILAR_ARTISTS_SAMPLED: usize = 5;

struct Picker<'a> {
    wanted: usize,
    selected: Vec<Song>,
    chosen: HashSet<SongId>,
    exclude: &'a HashSet<SongId>,
    allow_duplicates: bool,
    tiers: Vec<(&'static str, usize)>,
}

impl Picker<'_> {
    fn remaining(&self) -> usize {
        self.wanted.saturating_sub(self.selected.len())
    }

    fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    /// Shuffle `songs` and take up to `max` that aren't excluded or already chosen.
    fn offer(&mut self, tier: &'static str, mut songs: Vec<Song>, max: usize) {
        songs.shuffle(&mut rand::rng());
        let limit = max.min(self.remaining());
        let mut taken = 0;
        for song in songs {
            if taken >= limit {
                break;
            }
            let duplicate = self.chosen.contains(&song.id) || self.exclude.contains(&song.id);
            if duplicate && !self.allow_duplicates {
                continue;
            }
            self.chosen.insert(song.id.clone());
            self.selected.push(song);
            taken += 1;
        }
        if taken > 0 {
            self.tiers.push((tier, taken));
        }
    }
}

fn log_err<T>(tier: &str, result: music_core::Result<T>) -> Option<T> {
    result
        .map_err(|error| tracing::debug!(tier, %error, "auto dj tier unavailable"))
        .ok()
}

/// Pick songs to append. Never fails: unavailable tiers are skipped.
pub async fn collect(
    library: &dyn LibraryProvider,
    similarity: Option<&dyn SimilarityProvider>,
    artists: &LibraryArtistIndex,
    settings: &AutoDjSettings,
    request: &AutoDjRequest,
) -> AutoDjOutcome {
    match settings.mode {
        AutoDjMode::Songs => {
            let mut outcome = collect_songs(
                library,
                similarity,
                artists,
                settings,
                request,
                settings.item_count,
            )
            .await;
            spread_artists(&mut outcome.songs, request.previous_artist.as_deref());
            outcome
        }
        AutoDjMode::Albums => collect_albums(library, similarity, artists, settings, request).await,
    }
}

async fn collect_songs(
    library: &dyn LibraryProvider,
    similarity: Option<&dyn SimilarityProvider>,
    artists: &LibraryArtistIndex,
    settings: &AutoDjSettings,
    request: &AutoDjRequest,
    wanted: usize,
) -> AutoDjOutcome {
    let seed = &request.seed;
    let mut suggestions = Vec::new();
    let mut picker = Picker {
        wanted,
        selected: Vec::new(),
        chosen: HashSet::new(),
        exclude: &request.exclude,
        allow_duplicates: settings.allow_duplicates,
        tiers: Vec::new(),
    };
    let random = |genre: Option<String>, limit: u32| RandomSongsQuery {
        genre,
        limit,
        ..RandomSongsQuery::default()
    };

    if settings.strategy == AutoDjStrategy::LibraryRandom {
        if let Some(songs) = log_err(
            "random",
            library
                .random_songs(&random(None, (wanted as u32 * 3).max(50)))
                .await,
        ) {
            picker.offer("random", songs, wanted);
        }
        return finish(picker, suggestions);
    }

    let mut tried_similar = false;

    // 1. The library's own similar songs (Navidrome: needs an external agent such as Last.fm).
    if library.capabilities().similar_songs {
        tried_similar = true;
        if let Some(songs) = log_err(
            "similar songs",
            library.similar_songs(&seed.id, wanted as u32 * 2).await,
        ) {
            picker.offer("similar songs", songs, wanted);
        }
        if settings.only_similar && !picker.is_empty() {
            return finish(picker, suggestions);
        }
    }

    // 2. Similar artists from outside the library: the ones we own feed the queue, the
    //    ones we don't become suggestions.
    if picker.remaining() > 0
        && let Some(similarity) = similarity
        && let Some(seed_mbid) = seed_artist_mbid(seed, artists)
    {
        tried_similar = true;
        let similar = log_err(
            "similar artists",
            similarity.similar_artists(&seed_mbid, 50).await,
        )
        .unwrap_or_default();

        let mut owned = Vec::new();
        for artist in similar {
            match artists.find(&artist.mbid, &artist.name) {
                Some(id) => owned.push(id.clone()),
                None if suggestions.len() < SUGGESTION_LIMIT => suggestions.push(artist),
                None => {}
            }
        }
        owned.truncate(SIMILAR_ARTIST_POOL);
        owned.shuffle(&mut rand::rng());

        let mut pool = Vec::new();
        for id in owned.iter().take(SIMILAR_ARTISTS_SAMPLED) {
            if let Some(songs) = log_err("similar artists", library.artist_songs(id, 4).await) {
                pool.extend(songs);
            }
        }
        let max = picker.remaining();
        picker.offer("similar artists", pool, max);
        if settings.only_similar && !picker.is_empty() {
            return finish(picker, suggestions);
        }
    }

    // 3. Same genre, with a little random "spice" when no similarity data was available.
    if picker.remaining() > 0
        && let Some(genre) = seed.genres.first()
    {
        if !tried_similar {
            let spice = wanted.div_ceil(5);
            if let Some(songs) = log_err("random", library.random_songs(&random(None, 10)).await) {
                picker.offer("spice", songs, spice);
            }
        }
        if let Some(songs) = log_err(
            "genre",
            library.random_songs(&random(Some(genre.clone()), 50)).await,
        ) {
            let max = picker.remaining();
            picker.offer("genre", songs, max);
        }
        if settings.only_similar && !picker.is_empty() {
            return finish(picker, suggestions);
        }
    }

    // 4. More by the same album artist.
    if picker.remaining() > 0
        && let Some(artist_id) = seed.primary_album_artist().and_then(|a| a.id.clone())
    {
        if let Some(songs) = log_err("artist", library.artist_songs(&artist_id, 50).await) {
            let max = picker.remaining();
            picker.offer("artist", songs, max);
        }
        if settings.only_similar && !picker.is_empty() {
            return finish(picker, suggestions);
        }
    }

    // 5. Anything.
    if picker.remaining() > 0
        && let Some(songs) = log_err("random", library.random_songs(&random(None, 50)).await)
    {
        let max = picker.remaining();
        picker.offer("random", songs, max);
    }

    finish(picker, suggestions)
}

fn finish(picker: Picker<'_>, suggestions: Vec<SimilarArtist>) -> AutoDjOutcome {
    AutoDjOutcome {
        songs: picker.selected,
        suggestions,
        tiers: picker.tiers,
    }
}

/// Album mode: choose albums by the same tiers, then queue each album whole.
async fn collect_albums(
    library: &dyn LibraryProvider,
    similarity: Option<&dyn SimilarityProvider>,
    artists: &LibraryArtistIndex,
    settings: &AutoDjSettings,
    request: &AutoDjRequest,
) -> AutoDjOutcome {
    let candidates = collect_songs(
        library,
        similarity,
        artists,
        settings,
        request,
        settings.item_count * 4,
    )
    .await;

    let mut seen = request.exclude_albums.clone();
    if let Some(seed_album) = &request.seed.album_id {
        seen.insert(seed_album.clone());
    }
    let album_ids: Vec<AlbumId> = candidates
        .songs
        .iter()
        .filter_map(|song| song.album_id.clone())
        .filter(|id| seen.insert(id.clone()))
        .take(settings.item_count)
        .collect();

    let mut songs = Vec::new();
    for id in &album_ids {
        if let Some(detail) = log_err("album", library.album(id).await) {
            songs.extend(detail.songs);
        }
    }
    AutoDjOutcome {
        songs,
        suggestions: candidates.suggestions,
        tiers: vec![("albums", album_ids.len())],
    }
}

fn seed_artist_mbid(seed: &Song, artists: &LibraryArtistIndex) -> Option<Mbid> {
    let artist = seed.primary_album_artist()?;
    artist.mbid.clone().or_else(|| {
        artist
            .id
            .as_ref()
            .and_then(|id| artists.mbid_of(id).cloned())
    })
}

fn primary_artist_key(song: &Song) -> Option<String> {
    song.artists.first().map(|a| normalize_name(&a.name))
}

/// Reorder so the same artist doesn't play twice in a row where that can be avoided.
pub fn spread_artists(songs: &mut Vec<Song>, previous_artist: Option<&str>) {
    let mut pending = std::mem::take(songs);
    let mut previous = previous_artist.map(normalize_name);
    while !pending.is_empty() {
        let pick = pending
            .iter()
            .position(|song| previous.is_none() || primary_artist_key(song) != previous)
            .unwrap_or(0);
        let song = pending.remove(pick);
        previous = primary_artist_key(&song);
        songs.push(song);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use music_core::memory::MemoryLibrary;

    struct FixedSimilarity(Vec<SimilarArtist>);

    #[async_trait::async_trait]
    impl SimilarityProvider for FixedSimilarity {
        fn name(&self) -> &str {
            "fixed"
        }
        async fn similar_artists(
            &self,
            _mbid: &Mbid,
            _limit: u32,
        ) -> music_core::Result<Vec<SimilarArtist>> {
            Ok(self.0.clone())
        }
    }

    fn similar(mbid: &str, name: &str) -> SimilarArtist {
        SimilarArtist {
            mbid: Mbid::new(mbid),
            name: name.into(),
            score: None,
        }
    }

    fn request(library: &MemoryLibrary, seed: &str) -> AutoDjRequest {
        AutoDjRequest {
            seed: library.song_by_id(seed),
            exclude: [SongId::from(seed)].into(),
            exclude_albums: HashSet::new(),
            previous_artist: None,
        }
    }

    fn settings(item_count: usize) -> AutoDjSettings {
        AutoDjSettings {
            enabled: true,
            item_count,
            ..AutoDjSettings::default()
        }
    }

    fn artist_of(song: &Song) -> &str {
        &song.artists[0].name
    }

    #[tokio::test]
    async fn library_similar_songs_come_first() {
        let mut library = MemoryLibrary::generate(4, 2, 5, &["Rock", "Jazz"]);
        library
            .similar
            .insert("so1.1.1".into(), vec!["so3.1.1".into(), "so3.1.2".into()]);
        let index = LibraryArtistIndex::new(&library.artists);
        let mut settings = settings(2);
        settings.only_similar = true;

        let outcome = collect(
            &library,
            None,
            &index,
            &settings,
            &request(&library, "so1.1.1"),
        )
        .await;
        let mut ids: Vec<_> = outcome.songs.iter().map(|s| s.id.to_string()).collect();
        ids.sort();
        assert_eq!(ids, ["so3.1.1", "so3.1.2"]);
        assert_eq!(outcome.tiers, [("similar songs", 2)]);
    }

    #[tokio::test]
    async fn similar_artists_in_library_feed_queue_and_others_become_suggestions() {
        let library = MemoryLibrary::generate(4, 2, 5, &["Rock"]);
        let index = LibraryArtistIndex::new(&library.artists);
        let similarity = FixedSimilarity(vec![
            similar("mbid-ar2", "Artist 2"),
            similar("unknown-mbid", "Artist 3"), // matched by name
            similar("mbid-x", "Not In Library"),
        ]);
        let mut settings = settings(6);
        settings.only_similar = true;

        let outcome = collect(
            &library,
            Some(&similarity),
            &index,
            &settings,
            &request(&library, "so1.1.1"),
        )
        .await;

        assert_eq!(outcome.songs.len(), 6);
        assert!(
            outcome
                .songs
                .iter()
                .all(|s| matches!(artist_of(s), "Artist 2" | "Artist 3")),
            "only similar artists: {:?}",
            outcome.songs.iter().map(artist_of).collect::<Vec<_>>()
        );
        let suggested: Vec<_> = outcome
            .suggestions
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        assert_eq!(suggested, ["Not In Library"]);
    }

    #[tokio::test]
    async fn falls_through_tiers_to_fill_the_count() {
        // One artist, so genre and same-artist tiers can only offer the seed's own songs.
        let library = MemoryLibrary::generate(1, 1, 4, &["Rock"]);
        let index = LibraryArtistIndex::new(&library.artists);
        let outcome = collect(
            &library,
            None,
            &index,
            &settings(10),
            &request(&library, "so1.1.1"),
        )
        .await;

        let ids: HashSet<_> = outcome.songs.iter().map(|s| s.id.to_string()).collect();
        assert_eq!(ids.len(), outcome.songs.len(), "no duplicates");
        assert_eq!(ids.len(), 3, "everything except the seed");
        assert!(!ids.contains("so1.1.1"));
    }

    #[tokio::test]
    async fn excluded_songs_are_skipped_unless_duplicates_are_allowed() {
        let library = MemoryLibrary::generate(1, 1, 3, &["Rock"]);
        let index = LibraryArtistIndex::new(&library.artists);
        let mut request = request(&library, "so1.1.1");
        request.exclude.extend(["so1.1.2".into(), "so1.1.3".into()]);

        let outcome = collect(&library, None, &index, &settings(5), &request).await;
        assert!(outcome.songs.is_empty());

        let mut settings = settings(5);
        settings.allow_duplicates = true;
        let outcome = collect(&library, None, &index, &settings, &request).await;
        assert!(!outcome.songs.is_empty());
    }

    #[tokio::test]
    async fn album_mode_queues_whole_new_albums() {
        let library = MemoryLibrary::generate(3, 2, 4, &["Rock"]);
        let index = LibraryArtistIndex::new(&library.artists);
        let mut settings = settings(2);
        settings.mode = AutoDjMode::Albums;

        let outcome = collect(
            &library,
            None,
            &index,
            &settings,
            &request(&library, "so1.1.1"),
        )
        .await;
        let albums: HashSet<_> = outcome
            .songs
            .iter()
            .map(|s| s.album_id.clone().unwrap().to_string())
            .collect();
        assert_eq!(albums.len(), 2);
        assert!(!albums.contains("al1.1"), "not the album already playing");
        assert_eq!(outcome.songs.len(), 8, "whole albums");
    }

    #[test]
    fn spreads_same_artist_apart() {
        let library = MemoryLibrary::generate(2, 1, 3, &["Rock"]);
        let mut songs = library.songs.clone(); // A A A B B B
        spread_artists(&mut songs, Some("Artist 1"));
        let artists: Vec<_> = songs.iter().map(artist_of).collect();
        assert_eq!(
            artists,
            [
                "Artist 2", "Artist 1", "Artist 2", "Artist 1", "Artist 2", "Artist 1"
            ]
        );
    }
}
