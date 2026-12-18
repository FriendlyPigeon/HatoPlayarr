//! Builds the concrete providers from settings. This is the only module that knows which
//! library server and audio backend are in use; everything else sees the traits.

use std::fmt;
use std::sync::Arc;

use acquire_lidarr::{LidarrConfig, LidarrProvider};
use audio_engine::{MpvEngine, MpvOptions, PlaybackEngine};
use library_subsonic::{NavidromeConfig, NavidromeProvider};
use lyrics_lrclib::LrcLib;
use music_core::{
    AcquisitionOptions, AcquisitionProvider, ArtistProfileProvider, LibraryProvider,
    LyricsProvider, ProviderError, SimilarityProvider,
};
use similar_listenbrainz::{ListenBrainz, ListenBrainzProfiles};
use url::Url;

use crate::settings::{NavidromeSettings, PlaybackSettings};

const CLIENT_NAME: &str = "desktop-player";

/// A verified connection to the library server.
#[derive(Clone)]
pub struct Connection {
    pub library: Arc<dyn LibraryProvider>,
    /// e.g. "Navidrome 0.58.0", shown in settings.
    pub server: String,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection")
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

/// Accepts `music.example.com` as shorthand for `https://music.example.com`.
pub fn parse_server_url(input: &str) -> Result<Url, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Enter the server address".into());
    }
    let with_scheme = if input.contains("://") {
        input.to_owned()
    } else {
        format!("https://{input}")
    };
    let url = Url::parse(&with_scheme).map_err(|error| format!("Invalid address: {error}"))?;
    match url.scheme() {
        "http" | "https" => Ok(url),
        other => Err(format!("Unsupported address scheme '{other}'")),
    }
}

pub async fn connect(settings: NavidromeSettings) -> Result<Connection, String> {
    let provider = NavidromeProvider::new(NavidromeConfig {
        url: parse_server_url(&settings.url)?,
        username: settings.username.trim().to_owned(),
        password: settings.password,
        client_name: CLIENT_NAME.into(),
    })
    .map_err(|error| describe(&error))?;
    let hello = provider.hello().await.map_err(|error| describe(&error))?;
    let server = match (hello.server_type, hello.server_version) {
        (Some(kind), Some(version)) => format!("{} {version}", capitalize(&kind)),
        (Some(kind), None) => capitalize(&kind),
        _ => "Subsonic server".into(),
    };
    Ok(Connection {
        library: Arc::new(provider),
        server,
    })
}

/// A verified connection to Lidarr, with the choices for its "add" defaults.
#[derive(Clone)]
pub struct LidarrConnection {
    pub provider: Arc<dyn AcquisitionProvider>,
    pub version: String,
    pub options: AcquisitionOptions,
}

impl fmt::Debug for LidarrConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LidarrConnection")
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

pub async fn connect_lidarr(url: String, api_key: String) -> Result<LidarrConnection, String> {
    if api_key.trim().is_empty() {
        return Err("Enter the API key (Lidarr: Settings → General → Security)".into());
    }
    let provider = LidarrProvider::new(LidarrConfig {
        url: parse_server_url(&url)?,
        api_key: api_key.trim().to_owned(),
    })
    .map_err(|error| describe(&error))?;
    let status = provider.status().await.map_err(|error| match error {
        ProviderError::Unauthorized => "Lidarr rejected the API key".to_owned(),
        other => describe(&other),
    })?;
    let options = provider.options().await.map_err(|error| describe(&error))?;
    Ok(LidarrConnection {
        provider: Arc::new(provider),
        version: status
            .version
            .map_or("Lidarr".into(), |v| format!("Lidarr {v}")),
        options,
    })
}

/// Open a web page in the default browser.
pub fn open_url(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "start", ""]);
        command
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut command = std::process::Command::new("xdg-open");
    let mut child = command
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    // Reap the launcher when it exits.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Similar-artist data for Auto DJ and artist pages; `None` when turned off.
/// `DESKTOP_PLAYER_LISTENBRAINZ_URL` points at another similar-artists endpoint (a mirror, or a
/// mock in tests).
pub fn similarity(enabled: bool) -> Option<Arc<dyn SimilarityProvider>> {
    if !enabled {
        return None;
    }
    let provider = match std::env::var("DESKTOP_PLAYER_LISTENBRAINZ_URL")
        .ok()
        .and_then(|url| url.parse().ok())
    {
        Some(url) => ListenBrainz::with_url(url),
        None => ListenBrainz::new(),
    };
    Some(Arc::new(provider))
}

/// Genres, links and releases for artist pages; `None` when ListenBrainz is turned off.
/// `DESKTOP_PLAYER_LISTENBRAINZ_API_URL` points at another ListenBrainz API root (a mirror, or a
/// mock in tests).
pub fn artist_profiles(enabled: bool) -> Option<Arc<dyn ArtistProfileProvider>> {
    if !enabled {
        return None;
    }
    let provider = match std::env::var("DESKTOP_PLAYER_LISTENBRAINZ_API_URL")
        .ok()
        .and_then(|url| url.parse().ok())
    {
        Some(url) => ListenBrainzProfiles::with_url(url),
        None => ListenBrainzProfiles::new(),
    };
    Some(Arc::new(provider))
}

/// Online lyrics for songs the library has none (or no synced ones) for; `None` when turned
/// off. `DESKTOP_PLAYER_LRCLIB_URL` points at another LRCLIB API root (self-hosted, or a mock in
/// tests).
pub fn online_lyrics(enabled: bool) -> Option<Arc<dyn LyricsProvider>> {
    if !enabled {
        return None;
    }
    let provider = match std::env::var("DESKTOP_PLAYER_LRCLIB_URL")
        .ok()
        .and_then(|url| url.parse().ok())
    {
        Some(url) => LrcLib::with_url(url),
        None => LrcLib::new(),
    };
    Some(Arc::new(provider))
}

pub fn create_engine(settings: &PlaybackSettings) -> Result<Arc<dyn PlaybackEngine>, String> {
    let engine = MpvEngine::new(MpvOptions {
        audio_device: settings.audio_device.clone(),
        // e.g. `DESKTOP_PLAYER_AO=null` for silent test runs.
        audio_output: std::env::var("DESKTOP_PLAYER_AO").ok(),
        replay_gain: settings.replay_gain.into(),
        volume: settings.volume,
        ..MpvOptions::default()
    })
    .map_err(|error| format!("Couldn't start audio (libmpv): {error}"))?;
    Ok(Arc::new(engine))
}

/// A message for people, not logs.
pub fn describe(error: &ProviderError) -> String {
    match error {
        ProviderError::Unauthorized => "Wrong username or password".into(),
        ProviderError::NotFound => "Not found on the server".into(),
        ProviderError::Network(detail) => format!("Can't reach the server: {detail}"),
        ProviderError::Unsupported(what) => format!("The server doesn't support {what}"),
        ProviderError::Server { message, .. } => format!("Server error: {message}"),
        ProviderError::Decode(detail) => format!("Unexpected response from the server: {detail}"),
        ProviderError::Other(detail) => detail.clone(),
    }
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_urls() {
        assert_eq!(
            parse_server_url("music.example.com").unwrap().as_str(),
            "https://music.example.com/"
        );
        assert_eq!(
            parse_server_url(" http://10.0.0.2:4533/nd ")
                .unwrap()
                .as_str(),
            "http://10.0.0.2:4533/nd"
        );
        assert!(parse_server_url("").is_err());
        assert!(parse_server_url("ftp://x").is_err());
    }
}
