//! [`AcquisitionProvider`] for Lidarr (API v1), ported from the Feishin fork's Lidarr client.
//!
//! Safety rules, same as the fork: adding an artist never wants anything by default, and
//! requesting an album wants only that album.

pub mod types;

use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use music_core::{
    AcquisitionCapabilities, AcquisitionOptions, AcquisitionProvider, AcquisitionStatus,
    AlbumAcquisitionState, ArtistChanges, DownloadAlbum, DownloadItem, DownloadState, FailedItem,
    ImportedItem, Mbid, MonitorMode, NamedOption, NewAlbums, Page, ProviderError, Release,
    ReleaseSource, RemoteAlbum, RemoteArtist, RemoteTrack, RequestOptions, RequestTarget, Result,
    RootFolder, TrackedArtist,
};
use reqwest::{Method, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use url::Url;

use crate::types as wire;

const TIMEOUT: Duration = Duration::from_secs(60);
/// For searches that wait for every indexer.
const SEARCH_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone)]
pub struct LidarrConfig {
    /// Lidarr's web address, e.g. `http://localhost:8686` (a URL base path is fine).
    pub url: Url,
    pub api_key: String,
}

pub struct LidarrProvider {
    http: reqwest::Client,
    /// Root of the web UI, always ending in `/`.
    root: Url,
    api_key: String,
}

impl LidarrProvider {
    pub fn new(config: LidarrConfig) -> Result<Self> {
        let mut root = config.url;
        if !root.path().ends_with('/') {
            root.set_path(&format!("{}/", root.path()));
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| ProviderError::Other(e.to_string()))?;
        Ok(Self {
            http,
            root,
            api_key: config.api_key,
        })
    }

    fn endpoint(&self, path: &str) -> Url {
        self.root
            .join("api/v1/")
            .and_then(|base| base.join(path))
            .expect("valid Lidarr endpoint")
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<T> {
        self.call_within(TIMEOUT, method, path, query, body).await
    }

    async fn call_within<T: DeserializeOwned>(
        &self,
        timeout: Duration,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<T> {
        let mut request = self
            .http
            .request(method, self.endpoint(path))
            .timeout(timeout)
            .header("X-Api-Key", &self.api_key)
            .query(query);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.map_err(network_error)?;
        let status = response.status();
        let text = response.text().await.map_err(network_error)?;
        if !status.is_success() {
            return Err(http_error(status, &text));
        }
        // Some commands answer 2xx with an empty body.
        let text = if text.trim().is_empty() {
            "null"
        } else {
            &text
        };
        serde_json::from_str(text).map_err(|e| ProviderError::Decode(format!("{path}: {e}")))
    }

    async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Result<T> {
        self.call(Method::GET, path, query, None).await
    }

    async fn send<B: Serialize>(&self, method: Method, path: &str, body: &B) -> Result<Value> {
        let body = serde_json::to_value(body).map_err(|e| ProviderError::Other(e.to_string()))?;
        self.call(method, path, &[], Some(&body)).await
    }

    async fn tracked_artist(&self, mbid: &Mbid) -> Result<Option<wire::Artist>> {
        let artists: Vec<wire::Artist> = self.get("artist", &[("mbId", mbid.to_string())]).await?;
        Ok(artists.into_iter().find(|a| a.tracked_id().is_some()))
    }

    async fn tracked_album(&self, mbid: &Mbid) -> Result<Option<wire::Album>> {
        let albums: Vec<wire::Album> = self
            .get("album", &[("foreignAlbumId", mbid.to_string())])
            .await?;
        Ok(albums
            .into_iter()
            .find(|a| a.foreign_album_id == mbid.as_str() && a.tracked_id().is_some()))
    }

    /// The artist as Lidarr's metadata server knows it, raw (to post back when adding).
    async fn lookup_artist(&self, mbid: &Mbid) -> Result<Option<Value>> {
        let found: Vec<Value> = self
            .get("artist/lookup", &[("term", format!("lidarr:{mbid}"))])
            .await?;
        Ok(found
            .into_iter()
            .find(|a| a.get("foreignArtistId").and_then(Value::as_str) == Some(mbid.as_str())))
    }

    async fn lookup_album(&self, mbid: &Mbid) -> Result<Option<Value>> {
        let found: Vec<Value> = self
            .get("album/lookup", &[("term", format!("lidarr:{mbid}"))])
            .await?;
        Ok(found
            .into_iter()
            .find(|a| a.get("foreignAlbumId").and_then(Value::as_str) == Some(mbid.as_str())))
    }

    async fn queue(&self) -> Result<Vec<wire::QueueItem>> {
        let page: wire::QueuePage = self
            .get(
                "queue",
                &[
                    ("page", "1".into()),
                    ("pageSize", "200".into()),
                    ("includeArtist", "true".into()),
                    ("includeAlbum", "true".into()),
                ],
            )
            .await?;
        Ok(page.records)
    }

    /// Take a download out of the queue and delete its files. With `blocklist`, Lidarr won't
    /// grab that release again. Its own search for another depends on a setting, so that's
    /// turned off here and left to the caller.
    async fn delete_download(&self, id: &str, blocklist: bool) -> Result<()> {
        self.call::<Value>(
            Method::DELETE,
            &format!("queue/{id}"),
            &[
                ("removeFromClient", "true".into()),
                ("blocklist", blocklist.to_string()),
                ("skipRedownload", blocklist.to_string()),
            ],
            None,
        )
        .await
        .map(drop)
    }

    /// History entries of one kind: everything since `since`, or else the latest.
    async fn history(&self, event: Event, since: Option<&str>) -> Result<Vec<wire::HistoryItem>> {
        let include = [
            ("includeArtist", "true".to_owned()),
            ("includeAlbum", "true".to_owned()),
        ];
        let mut items: Vec<wire::HistoryItem> = match since {
            Some(date) => {
                let mut query = vec![("date", date.into()), ("eventType", event.name().into())];
                query.extend(include);
                self.get("history/since", &query).await?
            }
            None => {
                let mut query = vec![
                    ("page", "1".into()),
                    ("pageSize", "50".into()),
                    ("sortKey", "date".into()),
                    ("sortDirection", "descending".into()),
                    // By number here, unlike `history/since`.
                    ("eventType", event.number().to_string()),
                ];
                query.extend(include);
                self.get::<wire::HistoryPage>("history", &query)
                    .await?
                    .records
            }
        };
        items.retain(|item| item.event_type.as_deref() == Some(event.name()));
        // RFC 3339 timestamps from one server sort correctly as text.
        items.sort_by(|a, b| b.date.cmp(&a.date));
        Ok(items)
    }

    /// Root folder and profiles: the caller's choice, else the root folder's defaults, else
    /// the first of each.
    async fn defaults(&self, options: &RequestOptions) -> Result<(String, i64, i64)> {
        if let (Some(root), Some(quality), Some(metadata)) = (
            &options.root_folder,
            options.quality_profile_id,
            options.metadata_profile_id,
        ) {
            return Ok((root.clone(), quality, metadata));
        }
        let effective = self.options().await?.effective(
            options.root_folder.as_deref(),
            options.quality_profile_id,
            options.metadata_profile_id,
        );
        let missing = |what: &str| ProviderError::Other(format!("Lidarr has no {what} set up"));
        Ok((
            effective
                .root_folder
                .ok_or_else(|| missing("root folder"))?,
            effective
                .quality_profile_id
                .ok_or_else(|| missing("quality profile"))?,
            effective
                .metadata_profile_id
                .ok_or_else(|| missing("metadata profile"))?,
        ))
    }

    async fn monitor_and_search(&self, album_id: i64, monitored: bool, search: bool) -> Result<()> {
        self.send(
            Method::PUT,
            "album/monitor",
            &wire::MonitorAlbums {
                album_ids: vec![album_id],
                monitored,
            },
        )
        .await?;
        if search {
            self.search(vec![album_id]).await?;
        }
        Ok(())
    }

    async fn search(&self, album_ids: Vec<i64>) -> Result<()> {
        self.send(
            Method::POST,
            "command",
            &wire::Command {
                name: "AlbumSearch",
                album_ids: Some(album_ids),
                artist_id: None,
            },
        )
        .await
        .map(drop)
    }

    async fn request_album(&self, album: &Mbid, options: &RequestOptions) -> Result<()> {
        if let Some(tracked) = self.tracked_album(album).await? {
            let id = tracked.tracked_id().expect("tracked");
            return self.monitor_and_search(id, true, options.search_now).await;
        }
        // Not in Lidarr yet: add just this album. Lidarr adds the artist too if needed, with
        // nothing else wanted.
        let lookup = self
            .lookup_album(album)
            .await?
            .ok_or(ProviderError::NotFound)?;
        let (root, quality, metadata) = self.defaults(options).await?;
        let body = add_album_body(lookup, &root, quality, metadata, options.search_now);
        self.call::<Value>(Method::POST, "album", &[], Some(&body))
            .await
            .map(drop)
    }

    async fn request_artist(&self, artist: &Mbid, options: &RequestOptions) -> Result<()> {
        if self.tracked_artist(artist).await?.is_some() {
            return Ok(());
        }
        let lookup = self
            .lookup_artist(artist)
            .await?
            .ok_or(ProviderError::NotFound)?;
        let (root, quality, metadata) = self.defaults(options).await?;
        let body = add_artist_body(lookup, &root, quality, metadata, options);
        self.call::<Value>(Method::POST, "artist", &[], Some(&body))
            .await
            .map(drop)
    }

    fn image_url(&self, images: &[wire::Image], kind: &str) -> Option<String> {
        let image = images
            .iter()
            .find(|image| image.cover_type.eq_ignore_ascii_case(kind))?;
        // Remote (cover art archive, fanart.tv) URLs need no key; prefer them.
        if let Some(remote) = image.remote_url.as_deref().filter(|u| !u.is_empty()) {
            return Some(remote.to_owned());
        }
        let local = image.url.as_deref().filter(|u| !u.is_empty())?;
        // Behind a URL base, Lidarr may already include it (`/lidarr/MediaCover/...`).
        let base = self.root.path().trim_end_matches('/');
        let mut url = if !base.is_empty() && local.starts_with(&format!("{base}/")) {
            self.root.join(local).ok()?
        } else {
            self.root.join(local.trim_start_matches('/')).ok()?
        };
        url.query_pairs_mut().append_pair("apikey", &self.api_key);
        Some(url.into())
    }

    fn remote_artist(&self, artist: wire::Artist) -> RemoteArtist {
        let image_url = self
            .image_url(&artist.images, "poster")
            .or_else(|| self.image_url(&artist.images, "fanart"));
        let tracked = artist.tracked_id().map(|id| TrackedArtist {
            provider_id: id.to_string(),
            monitored: artist.monitored,
            new_albums: new_albums(artist.monitor_new_items.as_deref()),
            quality_profile_id: artist.quality_profile_id,
            metadata_profile_id: artist.metadata_profile_id,
            album_count: artist.statistics.as_ref().and_then(|s| s.album_count),
            track_file_count: artist.statistics.as_ref().and_then(|s| s.track_file_count),
        });
        RemoteArtist {
            mbid: Mbid::new(artist.foreign_artist_id),
            name: artist.artist_name,
            disambiguation: artist.disambiguation.filter(|d| !d.is_empty()),
            overview: artist.overview.filter(|o| !o.is_empty()),
            image_url,
            tracked,
        }
    }

    fn remote_album(
        &self,
        album: wire::Album,
        artist: Option<&wire::Artist>,
        downloading: &HashMap<i64, f32>,
    ) -> RemoteAlbum {
        let artist = album.artist.as_ref().or(artist);
        let state = album_state(&album, downloading);
        RemoteAlbum {
            provider_id: album.tracked_id().map(|id| id.to_string()),
            mbid: Mbid::new(album.foreign_album_id.clone()),
            cover_url: self.image_url(&album.images, "cover"),
            artist_name: artist.map(|a| a.artist_name.clone()).unwrap_or_default(),
            artist_mbid: artist.map(|a| Mbid::new(a.foreign_artist_id.clone())),
            year: album
                .release_date
                .as_deref()
                .and_then(|date| date.get(..4))
                .and_then(|year| year.parse().ok()),
            release_date: album
                .release_date
                .as_deref()
                .and_then(|date| date.get(..10))
                .map(str::to_owned),
            release_type: album
                .album_type
                .as_deref()
                .unwrap_or("album")
                .to_lowercase(),
            secondary_types: album
                .secondary_types
                .iter()
                .map(|t| t.name().to_lowercase())
                .collect(),
            track_count: album
                .statistics
                .as_ref()
                .map(|s| s.track_count)
                .filter(|n| *n > 0),
            title: album.title,
            state,
            monitored: album.monitored,
            last_search: album.last_search_time,
        }
    }
}

fn album_state(album: &wire::Album, downloading: &HashMap<i64, f32>) -> AlbumAcquisitionState {
    let Some(id) = album.tracked_id() else {
        return AlbumAcquisitionState::NotTracked;
    };
    if let Some(&progress) = downloading.get(&id) {
        return AlbumAcquisitionState::Downloading { progress };
    }
    let stats = album.statistics.clone().unwrap_or_default();
    let total = if stats.track_count > 0 {
        stats.track_count
    } else {
        stats.total_track_count
    };
    match stats.track_file_count {
        0 => AlbumAcquisitionState::Missing {
            monitored: album.monitored,
        },
        have if total > 0 && have >= total => AlbumAcquisitionState::Available,
        have => AlbumAcquisitionState::Partial { have, total },
    }
}

fn monitor_name(mode: MonitorMode) -> &'static str {
    match mode {
        MonitorMode::None => "none",
        MonitorMode::All => "all",
        MonitorMode::Future => "future",
        MonitorMode::Missing => "missing",
        MonitorMode::Existing => "existing",
        MonitorMode::Latest => "latest",
        MonitorMode::First => "first",
    }
}

/// Lidarr's name for which new albums an artist wants.
fn new_albums_name(new_albums: NewAlbums) -> &'static str {
    match new_albums {
        NewAlbums::All => "all",
        NewAlbums::New => "new",
        NewAlbums::None => "none",
    }
}

fn new_albums(name: Option<&str>) -> NewAlbums {
    match name {
        Some("new") => NewAlbums::New,
        Some("none") => NewAlbums::None,
        // Lidarr's own default, also from before it had the setting.
        _ => NewAlbums::All,
    }
}

/// Stands for no album at all in [`want_only`].
const NO_ALBUM: &str = "00000000-0000-0000-0000-000000000000";

/// `addOptions` for a new artist with just one album wanted, or none.
///
/// Lidarr stops monitoring an artist added with `monitor: none`, and then never looks for
/// anything of theirs by itself, not even for albums requested later. Naming the wanted albums
/// goes before `monitor`, so that says "existing": anything but "none" will do, and this one
/// wouldn't want missing albums either.
fn want_only(album: Option<Value>) -> Value {
    json!({
        "monitor": "existing",
        "albumsToMonitor": [album.unwrap_or_else(|| NO_ALBUM.into())],
        "searchForMissingAlbums": false,
    })
}

/// `POST /artist` body: the lookup result plus where and how to add it.
fn add_artist_body(
    mut lookup: Value,
    root: &str,
    quality: i64,
    metadata: i64,
    options: &RequestOptions,
) -> Value {
    let add_options = match options.monitor {
        MonitorMode::None if options.monitored => want_only(None),
        mode => json!({
            "monitor": monitor_name(mode),
            "searchForMissingAlbums": options.search_now && mode != MonitorMode::None,
        }),
    };
    let fields = json!({
        "rootFolderPath": root,
        "qualityProfileId": quality,
        "metadataProfileId": metadata,
        "monitored": options.monitored,
        "monitorNewItems": new_albums_name(options.new_albums),
        "addOptions": add_options,
    });
    merge(&mut lookup, fields);
    lookup
}

/// `POST /album` body: the album lookup result, wanted, with its artist added if needed
/// (wanting nothing else).
fn add_album_body(
    mut lookup: Value,
    root: &str,
    quality: i64,
    metadata: i64,
    search: bool,
) -> Value {
    let album = lookup.get("foreignAlbumId").cloned();
    let artist_fields = json!({
        "rootFolderPath": root,
        "qualityProfileId": quality,
        "metadataProfileId": metadata,
        "monitored": true,
        "monitorNewItems": "none",
        "addOptions": want_only(album),
    });
    if let Some(artist) = lookup.get_mut("artist") {
        merge(artist, artist_fields);
    }
    merge(
        &mut lookup,
        json!({ "monitored": true, "addOptions": { "searchForNewAlbum": search } }),
    );
    lookup
}

fn merge(target: &mut Value, fields: Value) {
    if let (Some(target), Value::Object(fields)) = (target.as_object_mut(), fields) {
        target.extend(fields);
    }
}

fn network_error(error: reqwest::Error) -> ProviderError {
    if error.is_decode() {
        ProviderError::Decode(error.to_string())
    } else {
        ProviderError::Network(error.to_string())
    }
}

fn http_error(status: StatusCode, body: &str) -> ProviderError {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ProviderError::Unauthorized,
        StatusCode::NOT_FOUND => ProviderError::NotFound,
        _ => {
            // Validation failures come as a list; other errors as `{ "message": ... }`.
            let message = serde_json::from_str::<Vec<wire::ValidationError>>(body)
                .ok()
                .filter(|errors| !errors.is_empty())
                .map(|errors| {
                    errors
                        .into_iter()
                        .map(|e| e.error_message)
                        .collect::<Vec<_>>()
                        .join("; ")
                })
                .or_else(|| {
                    serde_json::from_str::<Value>(body)
                        .ok()
                        .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_owned))
                })
                .unwrap_or_else(|| body.chars().take(200).collect());
            ProviderError::Server {
                code: i64::from(status.as_u16()),
                message,
            }
        }
    }
}

/// Lidarr's `timeleft`: `hh:mm:ss`, or `d.hh:mm:ss` past a day.
fn parse_time_left(text: &str) -> Option<Duration> {
    let (days, clock) = match text.split_once('.') {
        // A day count only when the part before the dot is all digits and a clock follows.
        Some((days, clock))
            if !days.is_empty()
                && days.chars().all(|c| c.is_ascii_digit())
                && clock.contains(':') =>
        {
            (days.parse::<u64>().ok()?, clock)
        }
        _ => (0, text),
    };
    let mut parts = clock.split(':');
    let hours: u64 = parts.next()?.parse().ok()?;
    let minutes: u64 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.parse().ok()?;
    Some(
        Duration::from_secs(days * 86_400 + hours * 3600 + minutes * 60)
            + Duration::from_secs_f64(seconds),
    )
}

fn progress(item: &wire::QueueItem) -> f32 {
    match (item.size, item.sizeleft) {
        (Some(size), Some(left)) if size > 0.0 => ((size - left) / size).clamp(0.0, 1.0) as f32,
        _ => 0.0,
    }
}

fn download_state(item: &wire::QueueItem) -> DownloadState {
    // Lidarr's own state stays "downloading" until all files are in, whatever the download
    // client is really doing; until then the client's status says more.
    let state = item
        .tracked_download_state
        .as_deref()
        .filter(|state| *state != "downloading")
        .or(item.status.as_deref())
        .or(item.tracked_download_state.as_deref())
        .unwrap_or("queued");
    match state {
        "queued" => DownloadState::Queued,
        "delay" | "fallback" => DownloadState::Delayed,
        "downloadClientUnavailable" => DownloadState::ClientUnavailable,
        "paused" => DownloadState::Paused,
        "downloading" => DownloadState::Downloading,
        "warning" => DownloadState::Stalled,
        "completed" | "importPending" => DownloadState::ImportPending,
        "importing" => DownloadState::Importing,
        "importBlocked" | "importFailed" => DownloadState::ImportBlocked,
        "failed" | "downloadFailed" | "downloadFailedPending" => DownloadState::Failed,
        other => DownloadState::Other(other.to_owned()),
    }
}

/// Whether two queue records belong to one download: a release holding several albums has a
/// record for each.
fn same_download(a: &wire::QueueItem, b: &wire::QueueItem) -> bool {
    a.id == b.id
        || a.download_id
            .as_deref()
            .is_some_and(|id| !id.is_empty() && b.download_id.as_deref() == Some(id))
}

/// The queue's records as downloads, in the queue's order.
fn downloads(records: Vec<wire::QueueItem>) -> Vec<DownloadItem> {
    let mut groups: Vec<Vec<wire::QueueItem>> = Vec::new();
    for record in records {
        match groups
            .iter_mut()
            .find(|group| same_download(&group[0], &record))
        {
            Some(group) => group.push(record),
            None => groups.push(vec![record]),
        }
    }
    groups.iter().map(|group| download_item(group)).collect()
}

/// One download from its records (at least one), which differ only in their album.
fn download_item(records: &[wire::QueueItem]) -> DownloadItem {
    let item = &records[0];
    let problem = matches!(
        item.tracked_download_status.as_deref(),
        Some("warning" | "error")
    );
    let from_client = item.error_message.clone().filter(|m| !m.is_empty());
    let message = if problem {
        // Lidarr's reason for flagging it.
        item.status_messages
            .iter()
            .flat_map(|m| m.messages.iter().cloned().chain(m.title.clone()))
            .find(|m| !m.is_empty())
            .or(from_client)
            .or_else(|| Some("Needs attention in Lidarr".into()))
    } else {
        from_client
    };
    DownloadItem {
        // Any of the records' IDs stands for the whole download; the smallest stays the same
        // however the records are ordered.
        id: records
            .iter()
            .map(|record| record.id)
            .min()
            .unwrap_or_default()
            .to_string(),
        title: item.title.clone().unwrap_or_default(),
        artist_name: item.artist.as_ref().map(|a| a.artist_name.clone()),
        artist_mbid: item.artist.as_ref().and_then(wire::Artist::mbid),
        albums: records
            .iter()
            .filter_map(|record| record.album.as_ref())
            .map(|album| DownloadAlbum {
                title: album.title.clone(),
                mbid: Mbid::new(album.foreign_album_id.clone()),
            })
            .collect(),
        progress: progress(item),
        state: download_state(item),
        time_left: item.timeleft.as_deref().and_then(parse_time_left),
        message,
        problem,
    }
}

fn imported_item(item: wire::HistoryItem) -> ImportedItem {
    ImportedItem {
        id: item.id.to_string(),
        artist_mbid: item.artist.as_ref().and_then(wire::Artist::mbid),
        artist_name: item.artist.map(|a| a.artist_name),
        album_title: item.album.as_ref().map(|a| a.title.clone()),
        album_mbid: item.album.map(|a| Mbid::new(a.foreign_album_id)),
        date: item.date,
    }
}

/// What Lidarr records when someone blocklists a download or marks it as failed.
const FAILED_BY_USER: &str = "Manually marked as failed";
/// What it records when the download client gave no reason, which says nothing new.
const FAILED_WITHOUT_REASON: &str = "Failed download detected";

fn failed_item(item: wire::HistoryItem) -> FailedItem {
    let message = item
        .data
        .and_then(|mut data| data.remove("message").flatten())
        .filter(|m| !m.is_empty() && m != FAILED_WITHOUT_REASON);
    FailedItem {
        id: item.id.to_string(),
        artist_mbid: item.artist.as_ref().and_then(wire::Artist::mbid),
        artist_name: item.artist.map(|a| a.artist_name),
        // Without the album, the release's name says what it was.
        album_title: item
            .album
            .as_ref()
            .map(|a| a.title.clone())
            .or(item.source_title),
        album_mbid: item.album.map(|a| Mbid::new(a.foreign_album_id)),
        date: item.date,
        by_user: message.as_deref() == Some(FAILED_BY_USER),
        message,
    }
}

fn release(found: wire::Release) -> Release {
    let mut rejections = found.rejections;
    if found.download_allowed == Some(false) {
        rejections.push("Lidarr may need your help to import it".into());
    }
    let protocol = found.protocol.unwrap_or_default().to_lowercase();
    let people = |count: Option<i64>| count.and_then(|count| u32::try_from(count).ok());
    let age = match found.age_minutes {
        // Clocks that don't agree can make a new release come from the future.
        Some(minutes) => Duration::try_from_secs_f64(minutes.max(0.0) * 60.0).ok(),
        None => people(found.age).map(|days| Duration::from_secs(u64::from(days) * 86400)),
    };
    Release {
        id: format!("{}_{}", found.indexer_id, found.guid),
        title: found.title,
        indexer: found.indexer.filter(|name| !name.is_empty()),
        source: if protocol.starts_with("torrent") {
            Some(ReleaseSource::Torrent)
        } else if protocol.starts_with("usenet") {
            Some(ReleaseSource::Usenet)
        } else {
            None
        },
        quality: found.quality.and_then(|quality| quality.quality.name),
        quality_rank: found.quality_weight,
        score: found.custom_format_score.unwrap_or(0),
        size: found.size.filter(|size| *size > 0),
        age,
        seeders: people(found.seeders),
        leechers: people(found.leechers),
        rejections,
    }
}

/// The kinds of history entry the app asks for.
#[derive(Debug, Clone, Copy)]
enum Event {
    Imported,
    Failed,
}

impl Event {
    fn name(self) -> &'static str {
        match self {
            Event::Imported => "downloadImported",
            Event::Failed => "downloadFailed",
        }
    }

    fn number(self) -> u8 {
        match self {
            Event::Imported => 8,
            Event::Failed => 4,
        }
    }
}

#[async_trait]
impl AcquisitionProvider for LidarrProvider {
    fn name(&self) -> &str {
        "Lidarr"
    }

    fn capabilities(&self) -> AcquisitionCapabilities {
        AcquisitionCapabilities {
            request_artist: true,
            request_album: true,
            request_track: false,
            monitoring: true,
            progress: true,
            manage_downloads: true,
        }
    }

    async fn status(&self) -> Result<AcquisitionStatus> {
        let status: wire::SystemStatus = self.get("system/status", &[]).await?;
        Ok(AcquisitionStatus {
            name: status.app_name.unwrap_or_else(|| "Lidarr".into()),
            version: status.version,
        })
    }

    async fn options(&self) -> Result<AcquisitionOptions> {
        let (roots, qualities, metadatas) = tokio::try_join!(
            self.get::<Vec<wire::RootFolder>>("rootfolder", &[]),
            self.get::<Vec<wire::Profile>>("qualityprofile", &[]),
            self.get::<Vec<wire::Profile>>("metadataprofile", &[]),
        )?;
        let named = |profiles: Vec<wire::Profile>| {
            profiles
                .into_iter()
                .map(|p| NamedOption {
                    id: p.id,
                    name: p.name,
                })
                .collect()
        };
        Ok(AcquisitionOptions {
            root_folders: roots
                .into_iter()
                .map(|r| RootFolder {
                    path: r.path,
                    default_quality_profile_id: r.default_quality_profile_id,
                    default_metadata_profile_id: r.default_metadata_profile_id,
                })
                .collect(),
            quality_profiles: named(qualities),
            metadata_profiles: named(metadatas),
        })
    }

    async fn search_artists(&self, term: &str) -> Result<Vec<RemoteArtist>> {
        let found: Vec<wire::Artist> = self.get("artist/lookup", &[("term", term.into())]).await?;
        Ok(found.into_iter().map(|a| self.remote_artist(a)).collect())
    }

    async fn search_albums(&self, term: &str) -> Result<Vec<RemoteAlbum>> {
        let found: Vec<wire::Album> = self.get("album/lookup", &[("term", term.into())]).await?;
        let none = HashMap::new();
        Ok(found
            .into_iter()
            .map(|a| self.remote_album(a, None, &none))
            .collect())
    }

    async fn artist(&self, mbid: &Mbid) -> Result<Option<RemoteArtist>> {
        if let Some(tracked) = self.tracked_artist(mbid).await? {
            return Ok(Some(self.remote_artist(tracked)));
        }
        match self.lookup_artist(mbid).await? {
            Some(raw) => {
                let artist: wire::Artist = serde_json::from_value(raw)
                    .map_err(|e| ProviderError::Decode(e.to_string()))?;
                let mut remote = self.remote_artist(artist);
                remote.tracked = None;
                Ok(Some(remote))
            }
            None => Ok(None),
        }
    }

    async fn discography(&self, artist_mbid: &Mbid) -> Result<Vec<RemoteAlbum>> {
        let Some(artist) = self.tracked_artist(artist_mbid).await? else {
            return Ok(Vec::new());
        };
        let id = artist.tracked_id().expect("tracked");
        let query = [("artistId", id.to_string())];
        let (albums, queue) =
            tokio::join!(self.get::<Vec<wire::Album>>("album", &query), self.queue(),);
        // The queue only adds progress; a failure there shouldn't hide the discography.
        let downloading: HashMap<i64, f32> = queue
            .unwrap_or_default()
            .into_iter()
            .filter_map(|item| {
                let album = item.album_id?;
                Some((album, progress(&item)))
            })
            .collect();
        Ok(albums?
            .into_iter()
            .map(|album| self.remote_album(album, Some(&artist), &downloading))
            .collect())
    }

    async fn album(&self, album_mbid: &Mbid) -> Result<Option<RemoteAlbum>> {
        let none = HashMap::new();
        if let Some(album) = self.tracked_album(album_mbid).await? {
            return Ok(Some(self.remote_album(album, None, &none)));
        }
        match self.lookup_album(album_mbid).await? {
            Some(raw) => {
                let mut album: wire::Album = serde_json::from_value(raw)
                    .map_err(|e| ProviderError::Decode(e.to_string()))?;
                album.id = None;
                Ok(Some(self.remote_album(album, None, &none)))
            }
            None => Ok(None),
        }
    }

    async fn album_tracks(&self, album_mbid: &Mbid) -> Result<Vec<RemoteTrack>> {
        let Some(album) = self.tracked_album(album_mbid).await? else {
            return Ok(Vec::new());
        };
        let id = album.tracked_id().expect("tracked");
        let mut tracks: Vec<wire::Track> =
            self.get("track", &[("albumId", id.to_string())]).await?;
        tracks.sort_by_key(|t| (t.medium_number, t.absolute_track_number));
        Ok(tracks
            .into_iter()
            .map(|t| RemoteTrack {
                title: t.title,
                disc: (t.medium_number > 0).then_some(t.medium_number),
                track_number: t.track_number.filter(|n| !n.is_empty()),
                duration: t.duration.filter(|ms| *ms > 0).map(Duration::from_millis),
                has_file: t.has_file,
            })
            .collect())
    }

    async fn request(&self, target: &RequestTarget, options: &RequestOptions) -> Result<()> {
        match target {
            RequestTarget::Artist { mbid } => self.request_artist(mbid, options).await,
            // Lidarr works in whole albums: a track request wants its album.
            RequestTarget::Album { mbid, .. }
            | RequestTarget::Track {
                album_mbid: mbid, ..
            } => self.request_album(mbid, options).await,
        }
    }

    async fn set_album_monitored(&self, album_mbid: &Mbid, monitored: bool) -> Result<()> {
        let album = self
            .tracked_album(album_mbid)
            .await?
            .ok_or(ProviderError::NotFound)?;
        self.monitor_and_search(album.tracked_id().expect("tracked"), monitored, false)
            .await
    }

    async fn search_album_now(&self, album_mbid: &Mbid) -> Result<()> {
        let album = self
            .tracked_album(album_mbid)
            .await?
            .ok_or(ProviderError::NotFound)?;
        self.search(vec![album.tracked_id().expect("tracked")])
            .await
    }

    async fn releases(&self, album_mbid: &Mbid) -> Result<Vec<Release>> {
        let album = self
            .tracked_album(album_mbid)
            .await?
            .ok_or(ProviderError::NotFound)?;
        let id = album.tracked_id().expect("tracked");
        let found: Vec<wire::Release> = self
            .call_within(
                SEARCH_TIMEOUT,
                Method::GET,
                "release",
                &[("albumId", id.to_string())],
                None,
            )
            .await?;
        Ok(found.into_iter().map(release).collect())
    }

    async fn download_release(&self, album_mbid: &Mbid, release: &str) -> Result<()> {
        let (indexer, guid) = release
            .split_once('_')
            .and_then(|(indexer, guid)| Some((indexer.parse().ok()?, guid)))
            .ok_or(ProviderError::NotFound)?;
        let album = self
            .tracked_album(album_mbid)
            .await?
            .ok_or(ProviderError::NotFound)?;
        // Answers once the download client has it, which first fetches it from the indexer.
        self.call_within::<Value>(
            SEARCH_TIMEOUT,
            Method::POST,
            "release",
            &[],
            Some(&json!(wire::GrabRelease {
                guid: guid.to_owned(),
                indexer_id: indexer,
                album_id: album.tracked_id().expect("tracked"),
            })),
        )
        .await
        .map(drop)
    }

    async fn change_artist(&self, artist_mbid: &Mbid, changes: &ArtistChanges) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let artist = self
            .tracked_artist(artist_mbid)
            .await?
            .ok_or(ProviderError::NotFound)?;
        let id = artist.tracked_id().expect("tracked");
        // Unlike `PUT /artist/{id}`, this takes only what should change, and never moves files
        // unless told to.
        self.send(
            Method::PUT,
            "artist/editor",
            &wire::ArtistEditor {
                artist_ids: vec![id],
                monitored: changes.monitored,
                monitor_new_items: changes.new_albums.map(new_albums_name),
                quality_profile_id: changes.quality_profile_id,
                metadata_profile_id: changes.metadata_profile_id,
            },
        )
        .await?;
        let relist = changes
            .metadata_profile_id
            .is_some_and(|profile| artist.metadata_profile_id != Some(profile));
        if relist {
            // The profile decides which releases are listed, but editing this way doesn't
            // update the list. It would happen within a day anyway.
            let refresh = wire::Command {
                name: "RefreshArtist",
                album_ids: None,
                artist_id: Some(id),
            };
            if let Err(error) = self.send(Method::POST, "command", &refresh).await {
                tracing::warn!(%error, "Lidarr didn't refresh the artist's albums");
            }
        }
        Ok(())
    }

    async fn monitor_albums(&self, artist_mbid: &Mbid, mode: MonitorMode) -> Result<()> {
        let artist = self
            .tracked_artist(artist_mbid)
            .await?
            .ok_or(ProviderError::NotFound)?;
        let body = json!({
            "artist": [{ "id": artist.tracked_id() }],
            "monitoringOptions": { "monitor": monitor_name(mode) },
        });
        self.call::<Value>(Method::POST, "albumstudio", &[], Some(&body))
            .await
            .map(drop)
    }

    async fn search_artist_now(&self, artist_mbid: &Mbid) -> Result<usize> {
        let today = music_core::today();
        let albums: Vec<i64> = self
            .discography(artist_mbid)
            .await?
            .iter()
            .filter(|album| album.is_findable(&today))
            .filter_map(|album| album.provider_id.as_deref()?.parse().ok())
            .collect();
        let count = albums.len();
        if count > 0 {
            self.search(albums).await?;
        }
        Ok(count)
    }

    async fn wanted(&self, offset: u32, limit: u32) -> Result<Page<RemoteAlbum>> {
        let query = [
            ("page", (offset / limit.max(1) + 1).to_string()),
            ("pageSize", limit.to_string()),
            ("sortKey", "releaseDate".into()),
            ("sortDirection", "descending".into()),
            ("includeArtist", "true".into()),
            // Both the album and its artist.
            ("monitored", "true".into()),
        ];
        let page: wire::AlbumPage = self.get("wanted/missing", &query).await?;
        let none = HashMap::new();
        let albums = page.records.into_iter();
        Ok(Page::new(
            albums.map(|a| self.remote_album(a, None, &none)).collect(),
            page.total_records,
        ))
    }

    async fn upcoming(&self) -> Result<Vec<RemoteAlbum>> {
        let today = music_core::today();
        let query = [
            ("start", today.clone()),
            ("end", music_core::days_from_today(365)),
            ("includeArtist", "true".into()),
            ("unmonitored", "false".into()),
        ];
        let albums: Vec<wire::Album> = self.get("calendar", &query).await?;
        let none = HashMap::new();
        let mut upcoming: Vec<RemoteAlbum> = albums
            .into_iter()
            .map(|album| self.remote_album(album, None, &none))
            // Today's are out, and some arrive early.
            .filter(|album| album.is_wanted() && !album.is_released(&today))
            .collect();
        upcoming.sort_by(|a, b| a.release_date.cmp(&b.release_date));
        Ok(upcoming)
    }

    async fn search_wanted_now(&self) -> Result<()> {
        self.send(
            Method::POST,
            "command",
            &wire::Command {
                name: "MissingAlbumSearch",
                album_ids: None,
                artist_id: None,
            },
        )
        .await
        .map(drop)
    }

    async fn activity(&self) -> Result<Vec<DownloadItem>> {
        Ok(downloads(self.queue().await?))
    }

    async fn refresh_downloads(&self) -> Result<()> {
        // Lidarr does this once a minute by itself, and ignores it while one is already waiting.
        self.send(
            Method::POST,
            "command",
            &wire::Command {
                name: "RefreshMonitoredDownloads",
                album_ids: None,
                artist_id: None,
            },
        )
        .await
        .map(drop)
    }

    async fn remove_download(&self, id: &str) -> Result<()> {
        self.delete_download(id, false).await
    }

    async fn retry_download(&self, id: &str) -> Result<()> {
        // Which albums to search for, while the queue still knows.
        let queue = self.queue().await?;
        let download = queue
            .iter()
            .find(|item| item.id.to_string() == id)
            .ok_or(ProviderError::NotFound)?;
        let mut albums: Vec<i64> = queue
            .iter()
            .filter(|item| same_download(item, download))
            .filter_map(|item| item.album_id)
            .collect();
        albums.sort_unstable();
        albums.dedup();

        if albums.is_empty() {
            return Err(ProviderError::Other(
                "Lidarr doesn't know which album this is, so it can't search for another".into(),
            ));
        }

        self.delete_download(id, true).await?;
        self.search(albums).await.map_err(|error| {
            ProviderError::Other(format!(
                "The release was blocked, but the new search didn't start: {error}"
            ))
        })
    }

    async fn recent_imports(&self, since: Option<&str>) -> Result<Vec<ImportedItem>> {
        let items = self.history(Event::Imported, since).await?;
        Ok(items.into_iter().map(imported_item).collect())
    }

    async fn recent_failures(&self, since: Option<&str>) -> Result<Vec<FailedItem>> {
        let items = self.history(Event::Failed, since).await?;
        Ok(items.into_iter().map(failed_item).collect())
    }

    fn web_url_for_artist(&self, artist_mbid: &Mbid) -> Option<String> {
        self.root
            .join(&format!("artist/{artist_mbid}"))
            .ok()
            .map(String::from)
    }

    fn web_url_for_album(&self, album_mbid: &Mbid) -> Option<String> {
        self.root
            .join(&format!("album/{album_mbid}"))
            .ok()
            .map(String::from)
    }

    fn web_url_for_wanted(&self) -> Option<String> {
        self.root.join("wanted/missing").ok().map(String::from)
    }

    fn web_url_for_downloads(&self) -> Option<String> {
        self.root.join("activity/queue").ok().map(String::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album(id: Option<i64>, files: u32, tracks: u32, monitored: bool) -> wire::Album {
        wire::Album {
            id,
            monitored,
            statistics: Some(wire::AlbumStatistics {
                track_file_count: files,
                track_count: tracks,
                total_track_count: tracks,
            }),
            ..wire::Album::default()
        }
    }

    #[test]
    fn album_states() {
        let none = HashMap::new();
        assert_eq!(
            album_state(&album(None, 0, 10, false), &none),
            AlbumAcquisitionState::NotTracked
        );
        assert_eq!(
            album_state(&album(Some(0), 0, 10, false), &none),
            AlbumAcquisitionState::NotTracked
        );
        assert_eq!(
            album_state(&album(Some(3), 0, 10, true), &none),
            AlbumAcquisitionState::Missing { monitored: true }
        );
        assert_eq!(
            album_state(&album(Some(3), 4, 10, true), &none),
            AlbumAcquisitionState::Partial { have: 4, total: 10 }
        );
        assert_eq!(
            album_state(&album(Some(3), 10, 10, true), &none),
            AlbumAcquisitionState::Available
        );
        let downloading = HashMap::from([(3, 0.5)]);
        assert_eq!(
            album_state(&album(Some(3), 0, 10, true), &downloading),
            AlbumAcquisitionState::Downloading { progress: 0.5 }
        );
    }

    #[test]
    fn time_left() {
        assert_eq!(parse_time_left("00:10:05"), Some(Duration::from_secs(605)));
        assert_eq!(
            parse_time_left("1.02:00:00"),
            Some(Duration::from_secs(93_600))
        );
        assert_eq!(
            parse_time_left("00:00:01.5"),
            Some(Duration::from_millis(1500))
        );
        assert_eq!(parse_time_left("soon"), None);
    }

    #[test]
    fn artist_body_wants_nothing_by_default() {
        let lookup = json!({ "artistName": "X", "foreignArtistId": "mbid", "images": [] });
        let body = add_artist_body(lookup, "/music", 1, 2, &RequestOptions::default());
        assert_eq!(body["artistName"], "X");
        assert_eq!(body["monitored"], true);
        assert_eq!(body["monitorNewItems"], "none");
        // "none" here would stop Lidarr monitoring the artist.
        assert_eq!(body["addOptions"]["monitor"], "existing");
        assert_eq!(body["addOptions"]["albumsToMonitor"], json!([NO_ALBUM]));
        assert_eq!(body["addOptions"]["searchForMissingAlbums"], false);
        assert_eq!(body["rootFolderPath"], "/music");
    }

    #[test]
    fn artist_body_with_albums_wanted() {
        let lookup = json!({ "artistName": "X", "foreignArtistId": "mbid" });
        let options = RequestOptions {
            monitor: MonitorMode::Latest,
            new_albums: NewAlbums::New,
            search_now: true,
            ..RequestOptions::default()
        };
        let body = add_artist_body(lookup, "/music", 1, 2, &options);
        assert_eq!(body["monitored"], true);
        assert_eq!(body["monitorNewItems"], "new");
        assert_eq!(
            body["addOptions"],
            json!({ "monitor": "latest", "searchForMissingAlbums": true })
        );

        // Not monitoring the artist is what Lidarr's "none" is for.
        let options = RequestOptions {
            monitored: false,
            search_now: true,
            ..RequestOptions::default()
        };
        let lookup = json!({ "artistName": "X", "foreignArtistId": "mbid" });
        let body = add_artist_body(lookup, "/music", 1, 2, &options);
        assert_eq!(body["monitored"], false);
        assert_eq!(
            body["addOptions"],
            json!({ "monitor": "none", "searchForMissingAlbums": false })
        );
    }

    #[test]
    fn album_body_wants_only_that_album() {
        let lookup = json!({
            "title": "Album",
            "foreignAlbumId": "rg",
            "monitored": false,
            "artist": { "artistName": "X", "foreignArtistId": "a" }
        });
        let body = add_album_body(lookup, "/music", 1, 2, true);
        assert_eq!(body["monitored"], true);
        assert_eq!(body["addOptions"]["searchForNewAlbum"], true);
        assert_eq!(body["artist"]["monitored"], true);
        assert_eq!(body["artist"]["addOptions"]["monitor"], "existing");
        assert_eq!(
            body["artist"]["addOptions"]["albumsToMonitor"],
            json!(["rg"])
        );
        assert_eq!(body["artist"]["monitorNewItems"], "none");
        assert_eq!(body["artist"]["qualityProfileId"], 1);
        assert_eq!(body["artist"]["foreignArtistId"], "a");
    }

    #[test]
    fn validation_errors_become_messages() {
        let error = http_error(
            StatusCode::BAD_REQUEST,
            r#"[{"propertyName":"Path","errorMessage":"This artist has already been added"}]"#,
        );
        assert_eq!(
            error,
            ProviderError::Server {
                code: 400,
                message: "This artist has already been added".into()
            }
        );
        assert_eq!(
            http_error(StatusCode::UNAUTHORIZED, ""),
            ProviderError::Unauthorized
        );
    }
    #[test]
    fn local_images_respect_the_url_base() {
        let provider = LidarrProvider::new(LidarrConfig {
            url: "http://nas:8686/lidarr".parse().unwrap(),
            api_key: "k".into(),
        })
        .unwrap();
        let image = |url: &str| wire::Image {
            cover_type: "cover".into(),
            url: Some(url.into()),
            remote_url: None,
        };
        let plain = provider.image_url(&[image("/MediaCover/1/cover.jpg?lastWrite=2")], "cover");
        let based = provider.image_url(&[image("/lidarr/MediaCover/1/cover.jpg")], "cover");
        assert_eq!(
            plain.as_deref(),
            Some("http://nas:8686/lidarr/MediaCover/1/cover.jpg?lastWrite=2&apikey=k")
        );
        assert_eq!(
            based.as_deref(),
            Some("http://nas:8686/lidarr/MediaCover/1/cover.jpg?apikey=k")
        );
        // Remote URLs need no key and win.
        let remote = wire::Image {
            remote_url: Some("https://img/x.jpg".into()),
            ..image("/MediaCover/1/cover.jpg")
        };
        assert_eq!(
            provider.image_url(&[remote], "cover").as_deref(),
            Some("https://img/x.jpg")
        );
    }
}
