//! [`LibraryProvider`] for Navidrome, with Subsonic-only fallbacks for other servers.

use std::sync::RwLock;
use std::time::Duration;

use async_trait::async_trait;
use music_core::{
    Album, AlbumDetail, AlbumId, AlbumQuery, AlbumSort, Artist, ArtistId, ArtistInfo, CoverArtId,
    Genre, LibraryCapabilities, LibraryItemId, LibraryProvider, LyricLine, Lyrics, Mbid,
    MediaSource, Page, Playlist, PlaylistDetail, PlaylistId, ProviderError, RandomSongsQuery,
    Result, SavedQueue, SearchLimits, SearchResults, Song, SongId, SongQuery, SongSort,
    StreamOptions,
};
use rand::seq::SliceRandom;
use url::Url;

use crate::client::{Params, ServerHello, SubsonicClient};
use crate::convert;
use crate::native::{NativeClient, NdAlbum, NdGenre, NdSong};
use crate::types::{
    AlbumId3, ArtistId3, ArtistInfo2, ArtistsId3, Child, Genres, LyricsList, PlayQueue, Playlists,
    ScanStatus, SearchResult3, SongList, Starred2, WirePlaylist,
};

/// Songs per `updatePlaylist` call. Each one to add takes ~35 bytes to the URL; 100 stays well under the 8 KiB
/// many proxies allow.
const PLAYLIST_BATCH: usize = 100;

#[derive(Debug, Clone)]
pub struct NavidromeConfig {
    /// Server root, e.g. `https://music.example.com` (a path prefix is fine).
    pub url: Url,
    pub username: String,
    pub password: String,
    /// Sent to the server as the Subsonic `c` parameter.
    pub client_name: String,
}

/// A Navidrome (or other OpenSubsonic) library.
#[derive(Debug)]
pub struct NavidromeProvider {
    subsonic: SubsonicClient,
    native: NativeClient,
    /// Who is logged in, to tell which playlists are theirs.
    username: String,
    /// Server version from the last ping, e.g. (0, 58, 0).
    version: RwLock<Option<(u32, u32, u32)>>,
}

impl NavidromeProvider {
    pub fn new(config: NavidromeConfig) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(format!(
                "{}/{}",
                config.client_name,
                env!("CARGO_PKG_VERSION")
            ))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| ProviderError::Other(e.to_string()))?;

        Ok(Self {
            subsonic: SubsonicClient::new(
                http.clone(),
                config.url.clone(),
                config.username.clone(),
                config.password.clone(),
                config.client_name,
            ),
            native: NativeClient::new(http, config.url, config.username.clone(), config.password),
            username: config.username,
            version: RwLock::new(None),
        })
    }

    /// Ping and report what kind of server this is.
    pub async fn hello(&self) -> Result<ServerHello> {
        let hello = self.subsonic.hello().await?;
        if let Some(version) = hello.server_version.as_deref().and_then(parse_version) {
            *self.version.write().expect("version lock poisoned") = Some(version);
        }
        Ok(hello)
    }

    /// Whether the logged-in user is a Navidrome admin (needed for rescans).
    pub async fn is_admin(&self) -> Result<bool> {
        self.native.is_admin().await
    }

    /// One `updatePlaylist` call: at most [`PLAYLIST_BATCH`] songs, to keep the URL short.
    async fn add_batch(&self, id: &PlaylistId, songs: &[SongId]) -> Result<()> {
        let mut params: Params = vec![("playlistId", id.to_string())];
        params.extend(songs.iter().map(|s| ("songIdToAdd", s.to_string())));
        self.subsonic.call("updatePlaylist", &params).await
    }

    /// The native song filter for "songs by this artist" was renamed in Navidrome 0.56.
    fn artist_song_filter(&self) -> &'static str {
        match *self.version.read().expect("version lock poisoned") {
            Some(version) if version < (0, 56, 0) => "album_artist_id",
            _ => "artists_id",
        }
    }

    async fn native_albums(&self, query: &AlbumQuery) -> Result<Page<Album>> {
        let (sort, default_desc, filter) = match query.sort {
            AlbumSort::RecentlyAdded => ("recently_added", true, None),
            AlbumSort::RecentlyPlayed => ("play_date", true, Some(("recently_played", "true"))),
            AlbumSort::MostPlayed => ("play_count", true, None),
            AlbumSort::Random => ("random", false, None),
            AlbumSort::Name => ("name", false, None),
            AlbumSort::Artist => ("album_artist", false, None),
            AlbumSort::Year => ("max_year", true, None),
            AlbumSort::Starred => ("starred_at", true, Some(("starred", "true"))),
        };
        let mut params = vec![
            ("_start", query.offset.to_string()),
            ("_end", (query.offset + query.limit).to_string()),
            ("_sort", sort.to_owned()),
            ("_order", order(default_desc ^ query.descending)),
        ];
        if let Some((key, value)) = filter {
            params.push((key, value.to_owned()));
        }
        if let Some(genre) = &query.genre {
            params.push(("genre_id", self.genre_id(genre).await?));
        }
        let (albums, total) = self.native.list::<NdAlbum>("album", &params).await?;
        Ok(Page::new(
            albums.into_iter().map(convert::nd_album).collect(),
            total,
        ))
    }

    /// The native API filters by genre ID, while everything else goes by name.
    async fn genre_id(&self, name: &str) -> Result<String> {
        let params = [
            ("_start", "0".to_owned()),
            ("_end", "1000".to_owned()),
            // Also finds genres that only contain the name.
            ("name", name.to_owned()),
        ];
        let (genres, _) = self.native.list::<NdGenre>("genre", &params).await?;
        let lower = name.to_lowercase();
        genres
            .into_iter()
            .find(|genre| genre.name.to_lowercase() == lower)
            .map(|genre| genre.id)
            .ok_or(ProviderError::NotFound)
    }

    async fn subsonic_albums(&self, query: &AlbumQuery) -> Result<Page<Album>> {
        let mut params: Params = vec![
            ("size", query.limit.min(500).to_string()),
            ("offset", query.offset.to_string()),
        ];
        let kind = if let Some(genre) = &query.genre {
            params.push(("genre", genre.clone()));
            "byGenre"
        } else {
            match query.sort {
                AlbumSort::RecentlyAdded => "newest",
                AlbumSort::RecentlyPlayed => "recent",
                AlbumSort::MostPlayed => "frequent",
                AlbumSort::Random => "random",
                AlbumSort::Name => "alphabeticalByName",
                AlbumSort::Artist => "alphabeticalByArtist",
                AlbumSort::Starred => "starred",
                AlbumSort::Year => {
                    // fromYear > toYear lists newest first.
                    let (from, to) = if query.descending {
                        (0, 9999)
                    } else {
                        (9999, 0)
                    };
                    params.push(("fromYear", from.to_string()));
                    params.push(("toYear", to.to_string()));
                    "byYear"
                }
            }
        };
        params.push(("type", kind.to_owned()));
        let list: crate::types::AlbumList2 = self
            .subsonic
            .get("getAlbumList2", &params, "albumList2")
            .await?;
        Ok(Page::new(
            list.album.into_iter().map(convert::album).collect(),
            None,
        ))
    }

    async fn subsonic_artist(&self, id: &ArtistId) -> Result<ArtistId3> {
        self.subsonic
            .get("getArtist", &[("id", id.to_string())], "artist")
            .await
    }
}

fn order(descending: bool) -> String {
    if descending { "DESC" } else { "ASC" }.to_owned()
}

/// "0.58.0 (fe9b2f6c)" → (0, 58, 0).
fn parse_version(raw: &str) -> Option<(u32, u32, u32)> {
    let mut parts = raw.split_whitespace().next()?.split(['.', '-']);
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    Some((major, minor, patch))
}

fn songs(list: Vec<Child>) -> Vec<Song> {
    list.into_iter().map(convert::song).collect()
}

/// Navidrome biographies are HTML with a "Read more on Last.fm" link; keep plain text.
fn strip_html(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    text.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#34;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .trim()
        .to_owned()
}

#[async_trait]
impl LibraryProvider for NavidromeProvider {
    fn name(&self) -> &str {
        "Navidrome"
    }

    fn capabilities(&self) -> LibraryCapabilities {
        LibraryCapabilities {
            similar_songs: true,
            top_songs: true,
            lyrics: true,
            ratings: true,
            play_queue_sync: true,
            rescan: true,
            album_totals: true,
            reorder_playlists: true,
        }
    }

    async fn ping(&self) -> Result<()> {
        self.hello().await.map(|_| ())
    }

    async fn artists(&self) -> Result<Vec<Artist>> {
        let artists: ArtistsId3 = self.subsonic.get("getArtists", &[], "artists").await?;
        Ok(artists
            .index
            .into_iter()
            .flat_map(|index| index.artist)
            .map(convert::artist)
            .collect())
    }

    async fn artist(&self, id: &ArtistId) -> Result<Artist> {
        self.subsonic_artist(id).await.map(convert::artist)
    }

    async fn artist_info(&self, id: &ArtistId) -> Result<ArtistInfo> {
        let info: ArtistInfo2 = self
            .subsonic
            .get("getArtistInfo2", &[("id", id.to_string())], "artistInfo2")
            .await?;
        let image_url = [
            info.large_image_url,
            info.medium_image_url,
            info.small_image_url,
        ]
        .into_iter()
        .flatten()
        .find(|url| !url.is_empty());
        Ok(ArtistInfo {
            biography: info
                .biography
                .map(|bio| strip_html(&bio))
                .filter(|bio| !bio.is_empty()),
            image_url,
            mbid: info.music_brainz_id.filter(|m| !m.is_empty()).map(Mbid),
            similar: info
                .similar_artist
                .into_iter()
                .map(convert::artist)
                .collect(),
            external_url: info.last_fm_url.filter(|u| !u.is_empty()),
        })
    }

    async fn artist_albums(&self, id: &ArtistId) -> Result<Vec<Album>> {
        let params = [
            ("_start", "0".to_owned()),
            ("_end", "500".to_owned()),
            ("_sort", "max_year".to_owned()),
            ("_order", "DESC".to_owned()),
            ("artist_id", id.to_string()),
        ];
        match self.native.list::<NdAlbum>("album", &params).await {
            Ok((albums, _)) => Ok(albums.into_iter().map(convert::nd_album).collect()),
            Err(error) => {
                tracing::debug!(%error, "native album list failed, using getArtist");
                let artist = self.subsonic_artist(id).await?;
                Ok(artist.album.into_iter().map(convert::album).collect())
            }
        }
    }

    async fn top_songs(&self, artist: &Artist, limit: u32) -> Result<Vec<Song>> {
        let list: SongList = self
            .subsonic
            .get(
                "getTopSongs",
                &[
                    ("artist", artist.name.clone()),
                    ("count", limit.to_string()),
                ],
                "topSongs",
            )
            .await?;
        Ok(songs(list.song))
    }

    async fn albums(&self, query: &AlbumQuery) -> Result<Page<Album>> {
        match self.native_albums(query).await {
            Ok(page) => return Ok(page),
            Err(error) => tracing::debug!(%error, "native albums failed, using Subsonic"),
        }
        self.subsonic_albums(query).await
    }

    async fn album(&self, id: &AlbumId) -> Result<AlbumDetail> {
        let params = [
            ("_start", "0".to_owned()),
            ("_end", "1".to_owned()),
            ("id", id.to_string()),
        ];
        let subsonic_params = [("id", id.to_string())];
        let (subsonic, native) = tokio::join!(
            self.subsonic
                .get::<AlbumId3>("getAlbum", &subsonic_params, "album"),
            self.native.list::<NdAlbum>("album", &params),
        );
        let mut wire = subsonic?;
        let songs = songs(std::mem::take(&mut wire.song));
        let mut album = convert::album(wire);

        // The native API knows the release group, which Subsonic doesn't expose.
        if let Ok((native, _)) = native
            && let Some(native) = native.into_iter().next().map(convert::nd_album)
        {
            album.mbid = native.mbid;
            if album.release_types.is_empty() {
                album.release_types = native.release_types;
            }
        }
        Ok(AlbumDetail { album, songs })
    }

    async fn songs(&self, query: &SongQuery) -> Result<Page<Song>> {
        let (sort, default_desc) = match query.sort {
            SongSort::Title => ("title", false),
            SongSort::Artist => ("artist", false),
            SongSort::Album => ("album", false),
            SongSort::RecentlyAdded => ("createdAt", true),
            SongSort::MostPlayed => ("playCount", true),
            SongSort::Year => ("year", true),
        };
        let params = [
            ("_start", query.offset.to_string()),
            ("_end", (query.offset + query.limit).to_string()),
            ("_sort", sort.to_owned()),
            ("_order", order(default_desc ^ query.descending)),
        ];
        match self.native.list::<NdSong>("song", &params).await {
            Ok((list, total)) => Ok(Page::new(
                list.into_iter().map(convert::nd_song).collect(),
                total,
            )),
            Err(error) => {
                tracing::debug!(%error, "native songs failed, using search3");
                let result: SearchResult3 = self
                    .subsonic
                    .get(
                        "search3",
                        &[
                            ("query", String::new()),
                            ("artistCount", "0".into()),
                            ("albumCount", "0".into()),
                            ("songCount", query.limit.to_string()),
                            ("songOffset", query.offset.to_string()),
                        ],
                        "searchResult3",
                    )
                    .await?;
                Ok(Page::new(songs(result.song), None))
            }
        }
    }

    async fn song(&self, id: &SongId) -> Result<Song> {
        self.subsonic
            .get::<Child>("getSong", &[("id", id.to_string())], "song")
            .await
            .map(convert::song)
    }

    async fn random_songs(&self, query: &RandomSongsQuery) -> Result<Vec<Song>> {
        let mut params: Params = vec![("size", query.limit.min(500).to_string())];
        if let Some(genre) = &query.genre {
            params.push(("genre", genre.clone()));
        }
        if let Some(from) = query.from_year {
            params.push(("fromYear", from.to_string()));
        }
        if let Some(to) = query.to_year {
            params.push(("toYear", to.to_string()));
        }
        let list: SongList = self
            .subsonic
            .get("getRandomSongs", &params, "randomSongs")
            .await?;
        Ok(songs(list.song))
    }

    async fn similar_songs(&self, song: &SongId, limit: u32) -> Result<Vec<Song>> {
        let list: SongList = self
            .subsonic
            .get(
                "getSimilarSongs",
                &[("id", song.to_string()), ("count", limit.to_string())],
                "similarSongs",
            )
            .await?;
        Ok(songs(list.song))
    }

    async fn artist_songs(&self, artist: &ArtistId, limit: u32) -> Result<Vec<Song>> {
        let params = [
            ("_start", "0".to_owned()),
            ("_end", limit.to_string()),
            ("_sort", "random".to_owned()),
            (self.artist_song_filter(), artist.to_string()),
        ];
        match self.native.list::<NdSong>("song", &params).await {
            Ok((list, _)) => Ok(list.into_iter().map(convert::nd_song).collect()),
            Err(error) => {
                tracing::debug!(%error, "native artist songs failed, using albums");
                let mut albums = self.subsonic_artist(artist).await?.album;
                albums.shuffle(&mut rand::rng());
                let mut pool = Vec::new();
                // Enough albums of a usual length, and a few for variety.
                let enough = limit.div_ceil(12).max(4) as usize;
                for album in albums.into_iter().take(enough) {
                    pool.extend(self.album(&AlbumId(album.id)).await?.songs);
                }
                pool.shuffle(&mut rand::rng());
                pool.truncate(limit as usize);
                Ok(pool)
            }
        }
    }

    async fn search(&self, term: &str, limits: SearchLimits) -> Result<SearchResults> {
        let result: SearchResult3 = self
            .subsonic
            .get(
                "search3",
                &[
                    ("query", term.to_owned()),
                    ("artistCount", limits.artists.to_string()),
                    ("albumCount", limits.albums.to_string()),
                    ("songCount", limits.songs.to_string()),
                ],
                "searchResult3",
            )
            .await?;
        Ok(SearchResults {
            artists: result.artist.into_iter().map(convert::artist).collect(),
            albums: result.album.into_iter().map(convert::album).collect(),
            songs: songs(result.song),
        })
    }

    async fn find_albums(&self, title_or_mbid: &str) -> Result<Vec<Album>> {
        // Navidrome's own album list also knows release groups, and since 0.58 its name filter
        // takes their MBIDs.
        let params = [
            ("_start", "0".to_owned()),
            ("_end", "50".to_owned()),
            ("_sort", "recently_added".to_owned()),
            ("_order", "DESC".to_owned()),
            ("name", title_or_mbid.to_owned()),
        ];
        match self.native.list::<NdAlbum>("album", &params).await {
            Ok((albums, _)) => Ok(albums.into_iter().map(convert::nd_album).collect()),
            Err(error) => {
                tracing::debug!(%error, "native album lookup failed, using search3");
                let limits = SearchLimits {
                    artists: 0,
                    albums: 50,
                    songs: 0,
                };
                Ok(self.search(title_or_mbid, limits).await?.albums)
            }
        }
    }

    async fn genres(&self) -> Result<Vec<Genre>> {
        let genres: Genres = self.subsonic.get("getGenres", &[], "genres").await?;
        let mut genres: Vec<Genre> = genres.genre.into_iter().map(convert::genre).collect();
        genres.sort_by_key(|g| g.name.to_lowercase());
        Ok(genres)
    }

    async fn playlists(&self) -> Result<Vec<Playlist>> {
        let list: Playlists = self.subsonic.get("getPlaylists", &[], "playlists").await?;
        let mut playlists: Vec<Playlist> = list
            .playlist
            .into_iter()
            .map(|p| convert::playlist(p, &self.username))
            .collect();
        playlists.sort_by_cached_key(|p| p.name.to_lowercase());
        Ok(playlists)
    }

    async fn playlist(&self, id: &PlaylistId) -> Result<PlaylistDetail> {
        let mut wire: WirePlaylist = self
            .subsonic
            .get("getPlaylist", &[("id", id.to_string())], "playlist")
            .await?;
        let songs = songs(std::mem::take(&mut wire.entry));
        Ok(PlaylistDetail {
            playlist: convert::playlist(wire, &self.username),
            songs,
        })
    }

    async fn create_playlist(&self, name: &str, songs: &[SongId]) -> Result<Playlist> {
        let mut batches = songs.chunks(PLAYLIST_BATCH);
        let mut params: Params = vec![("name", name.to_owned())];
        if let Some(first) = batches.next() {
            params.extend(first.iter().map(|s| ("songId", s.to_string())));
        }
        let wire: WirePlaylist = self
            .subsonic
            .get("createPlaylist", &params, "playlist")
            .await?;
        let mut playlist = convert::playlist(wire, &self.username);
        for batch in batches {
            self.add_batch(&playlist.id, batch).await?;
            playlist.song_count += batch.len() as u32;
        }
        Ok(playlist)
    }

    async fn add_to_playlist(&self, id: &PlaylistId, songs: &[SongId]) -> Result<()> {
        for batch in songs.chunks(PLAYLIST_BATCH) {
            self.add_batch(id, batch).await?;
        }
        Ok(())
    }

    async fn remove_from_playlist(&self, id: &PlaylistId, positions: &[usize]) -> Result<()> {
        // From the end, so the positions in the next batch still hold.
        let mut positions = positions.to_vec();
        positions.sort_unstable_by(|a, b| b.cmp(a));
        positions.dedup();
        for batch in positions.chunks(PLAYLIST_BATCH) {
            let mut params: Params = vec![("playlistId", id.to_string())];
            params.extend(batch.iter().map(|i| ("songIndexToRemove", i.to_string())));
            self.subsonic.call("updatePlaylist", &params).await?;
        }
        Ok(())
    }

    async fn move_in_playlist(&self, id: &PlaylistId, from: usize, to: usize) -> Result<()> {
        // Subsonic can only append and remove; Navidrome's own API moves in place. Positions
        // there are 1-based, and `insert_before` is the new position with the song taken out.
        let body = serde_json::json!({ "insert_before": (to + 1).to_string() });
        self.native
            .put_json(&format!("playlist/{id}/tracks/{}", from + 1), &body)
            .await
    }

    async fn rename_playlist(&self, id: &PlaylistId, name: &str) -> Result<()> {
        let params = [("playlistId", id.to_string()), ("name", name.to_owned())];
        self.subsonic.call("updatePlaylist", &params).await
    }

    async fn delete_playlist(&self, id: &PlaylistId) -> Result<()> {
        self.subsonic
            .call("deletePlaylist", &[("id", id.to_string())])
            .await
    }

    async fn starred(&self) -> Result<SearchResults> {
        let starred: Starred2 = self.subsonic.get("getStarred2", &[], "starred2").await?;
        Ok(SearchResults {
            artists: starred.artist.into_iter().map(convert::artist).collect(),
            albums: starred.album.into_iter().map(convert::album).collect(),
            songs: songs(starred.song),
        })
    }

    async fn set_starred(&self, item: &LibraryItemId, starred: bool) -> Result<()> {
        let param = match item {
            LibraryItemId::Song(id) => ("id", id.to_string()),
            LibraryItemId::Album(id) => ("albumId", id.to_string()),
            LibraryItemId::Artist(id) => ("artistId", id.to_string()),
        };
        let endpoint = if starred { "star" } else { "unstar" };
        self.subsonic.call(endpoint, &[param]).await
    }

    async fn set_rating(&self, item: &LibraryItemId, rating: u8) -> Result<()> {
        let id = match item {
            LibraryItemId::Song(id) => id.to_string(),
            LibraryItemId::Album(id) => id.to_string(),
            LibraryItemId::Artist(id) => id.to_string(),
        };
        self.subsonic
            .call(
                "setRating",
                &[("id", id), ("rating", rating.min(5).to_string())],
            )
            .await
    }

    async fn scrobble(&self, song: &SongId, submission: bool) -> Result<()> {
        self.subsonic
            .call(
                "scrobble",
                &[
                    ("id", song.to_string()),
                    ("submission", submission.to_string()),
                ],
            )
            .await
    }

    async fn lyrics(&self, song: &Song) -> Result<Option<Lyrics>> {
        let list: LyricsList = self
            .subsonic
            .get(
                "getLyricsBySongId",
                &[("id", song.id.to_string())],
                "lyricsList",
            )
            .await?;
        let mut candidates = list.structured_lyrics;
        // Prefer synced lyrics.
        candidates.sort_by_key(|l| !l.synced);
        let Some(chosen) = candidates.into_iter().find(|l| !l.line.is_empty()) else {
            return Ok(None);
        };
        let offset = chosen.offset.unwrap_or(0);
        let lines = chosen
            .line
            .into_iter()
            .map(|line| LyricLine {
                start: chosen.synced.then(|| {
                    let ms = line.start.unwrap_or(0) as i64 + offset;
                    Duration::from_millis(ms.max(0) as u64)
                }),
                text: line.value,
            })
            .collect();
        Ok(Some(Lyrics {
            synced: chosen.synced,
            lines,
        }))
    }

    fn stream_source(&self, song: &Song, options: &StreamOptions) -> Result<MediaSource> {
        let mut params: Params = vec![("id", song.id.to_string())];
        if let Some(bitrate) = options.max_bitrate_kbps {
            params.push(("maxBitRate", bitrate.to_string()));
        }
        if let Some(format) = &options.format {
            params.push(("format", format.clone()));
        }
        let url = self.subsonic.signed_url("stream", &params)?;
        Ok(MediaSource {
            url,
            headers: Vec::new(),
            duration_hint: song.duration,
            gain_db: None,
        })
    }

    fn cover_art_url(&self, id: &CoverArtId, size: Option<u32>) -> Result<Url> {
        let mut params: Params = vec![("id", id.to_string())];
        if let Some(size) = size {
            params.push(("size", size.to_string()));
        }
        self.subsonic.signed_url("getCoverArt", &params)
    }

    async fn save_play_queue(
        &self,
        songs: &[SongId],
        current: Option<&SongId>,
        position: Duration,
    ) -> Result<()> {
        let mut params: Params = songs.iter().map(|s| ("id", s.to_string())).collect();
        if let Some(current) = current {
            params.push(("current", current.to_string()));
            params.push(("position", position.as_millis().to_string()));
        }
        self.subsonic.call("savePlayQueue", &params).await
    }

    async fn load_play_queue(&self) -> Result<Option<SavedQueue>> {
        let queue: PlayQueue = self.subsonic.get("getPlayQueue", &[], "playQueue").await?;
        if queue.entry.is_empty() {
            return Ok(None);
        }
        Ok(Some(SavedQueue {
            songs: songs(queue.entry),
            current: queue.current.map(SongId),
            position: Duration::from_millis(queue.position.unwrap_or(0)),
        }))
    }

    async fn start_rescan(&self) -> Result<()> {
        self.subsonic.call("startScan", &[]).await
    }

    async fn scanning(&self) -> Result<bool> {
        let status: ScanStatus = self
            .subsonic
            .get("getScanStatus", &[], "scanStatus")
            .await?;
        Ok(status.scanning)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_server_versions() {
        assert_eq!(parse_version("0.58.0 (fe9b2f6c)"), Some((0, 58, 0)));
        assert_eq!(parse_version("0.55.2-SNAPSHOT"), Some((0, 55, 2)));
        assert_eq!(parse_version("1.2"), Some((1, 2, 0)));
        assert_eq!(parse_version("dev"), None);
    }

    #[test]
    fn strips_biography_html() {
        let bio = r#"Radiohead are an English rock band. <a target='_blank' href="https://www.last.fm/music/Radiohead">Read more on Last.fm</a>"#;
        assert_eq!(
            strip_html(bio),
            "Radiohead are an English rock band. Read more on Last.fm"
        );
    }
}
