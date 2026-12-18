//! User settings (TOML in the XDG config dir). Secrets live in a separate file with 0600
//! permissions, so `settings.toml` can be shared or committed to dotfiles safely.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use audio_engine::ReplayGainMode;
use directories::ProjectDirs;
use player::AutoDjSettings;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub navidrome: NavidromeSettings,
    pub lidarr: LidarrSettings,
    pub playback: PlaybackSettings,
    pub auto_dj: AutoDjSettings,
    pub discovery: DiscoverySettings,
    pub lyrics: LyricsSettings,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NavidromeSettings {
    pub url: String,
    pub username: String,
    /// Kept in `secrets.toml`, never in `settings.toml`.
    #[serde(skip)]
    pub password: String,
}

impl NavidromeSettings {
    pub fn is_configured(&self) -> bool {
        !self.url.trim().is_empty() && !self.username.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LidarrSettings {
    pub url: String,
    /// Kept in `secrets.toml`.
    #[serde(skip)]
    pub api_key: String,
    /// Defaults for adding; `None` uses Lidarr's own defaults.
    pub root_folder: Option<String>,
    pub quality_profile_id: Option<i64>,
    pub metadata_profile_id: Option<i64>,
    /// Search indexers as soon as an album is requested.
    pub search_on_request: bool,
}

impl Default for LidarrSettings {
    fn default() -> Self {
        Self {
            url: String::new(),
            api_key: String::new(),
            root_folder: None,
            quality_profile_id: None,
            metadata_profile_id: None,
            search_on_request: true,
        }
    }
}

impl LidarrSettings {
    pub fn is_configured(&self) -> bool {
        !self.url.trim().is_empty() && !self.api_key.trim().is_empty()
    }

    pub fn request_options(&self) -> music_core::RequestOptions {
        music_core::RequestOptions {
            root_folder: self.root_folder.clone(),
            quality_profile_id: self.quality_profile_id,
            metadata_profile_id: self.metadata_profile_id,
            monitor: music_core::MonitorMode::None,
            search_now: self.search_on_request,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReplayGain {
    #[default]
    Off,
    Track,
    Album,
}

impl From<ReplayGain> for ReplayGainMode {
    fn from(value: ReplayGain) -> Self {
        match value {
            ReplayGain::Off => ReplayGainMode::Off,
            ReplayGain::Track => ReplayGainMode::Track,
            ReplayGain::Album => ReplayGainMode::Album,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaybackSettings {
    pub volume: f32,
    pub replay_gain: ReplayGain,
    /// Ask the server to transcode down to this bitrate; `None` streams originals.
    pub max_bitrate_kbps: Option<u32>,
    pub scrobble: bool,
    /// mpv audio device name; `None` uses the system default.
    pub audio_device: Option<String>,
}

impl Default for PlaybackSettings {
    fn default() -> Self {
        Self {
            volume: 0.8,
            replay_gain: ReplayGain::Off,
            max_bitrate_kbps: None,
            scrobble: true,
            audio_device: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoverySettings {
    /// Use ListenBrainz for "similar artists" (artist pages, Auto DJ suggestions).
    pub listenbrainz: bool,
}

impl Default for DiscoverySettings {
    fn default() -> Self {
        Self { listenbrainz: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricsSettings {
    /// Look lyrics up on LRCLIB when the library has no synced ones (on by default, like
    /// Feishin's "fetch lyrics").
    pub lrclib: bool,
}

impl Default for LyricsSettings {
    fn default() -> Self {
        Self { lrclib: true }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Secrets {
    navidrome_password: String,
    lidarr_api_key: String,
}

/// Where the app keeps its files.
#[derive(Debug, Clone)]
pub struct Paths {
    pub settings: PathBuf,
    pub secrets: PathBuf,
    pub queue: PathBuf,
    pub cover_cache: PathBuf,
}

impl Paths {
    pub fn new() -> Result<Self> {
        let dirs = ProjectDirs::from("", "", "desktop-player")
            .context("no home directory to store settings in")?;
        Ok(Self {
            settings: dirs.config_dir().join("settings.toml"),
            secrets: dirs.config_dir().join("secrets.toml"),
            queue: dirs.data_dir().join("queue.json"),
            cover_cache: dirs.cache_dir().join("covers"),
        })
    }
}

impl Settings {
    pub fn load(paths: &Paths) -> Result<Self> {
        let mut settings: Settings = read_toml(&paths.settings)?.unwrap_or_default();
        let secrets: Secrets = read_toml(&paths.secrets)?.unwrap_or_default();
        settings.navidrome.password = secrets.navidrome_password;
        settings.lidarr.api_key = secrets.lidarr_api_key;
        Ok(settings)
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        write_file(&paths.settings, &toml::to_string_pretty(self)?, false)?;
        let secrets = Secrets {
            navidrome_password: self.navidrome.password.clone(),
            lidarr_api_key: self.lidarr.api_key.clone(),
        };
        write_file(&paths.secrets, &toml::to_string_pretty(&secrets)?, true)
    }
}

fn read_toml<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(
            toml::from_str(&text).with_context(|| format!("invalid {}", path.display()))?,
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("can't read {}", path.display())),
    }
}

pub fn write_file(path: &Path, contents: &str, private: bool) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Write then rename, so a crash never leaves a half-written file.
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, contents)?;
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = private;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_stay_out_of_settings_file() {
        let dir =
            std::env::temp_dir().join(format!("desktop-player-settings-{}", std::process::id()));
        let paths = Paths {
            settings: dir.join("settings.toml"),
            secrets: dir.join("secrets.toml"),
            queue: dir.join("queue.json"),
            cover_cache: dir.join("covers"),
        };
        let mut settings = Settings::default();
        settings.navidrome.url = "https://music.example.com".into();
        settings.navidrome.username = "alice".into();
        settings.navidrome.password = "hunter2".into();
        settings.lidarr.api_key = "abc123".into();
        settings.save(&paths).unwrap();

        let public = std::fs::read_to_string(&paths.settings).unwrap();
        assert!(!public.contains("hunter2") && !public.contains("abc123"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&paths.secrets)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(Settings::load(&paths).unwrap(), settings);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
