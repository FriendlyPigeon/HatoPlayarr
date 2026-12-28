//! User settings (TOML in the XDG config dir). Secrets live in a separate file with 0600
//! permissions, so `settings.toml` can be shared or committed to dotfiles safely.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};

use directories::ProjectDirs;
use player::{AutoDjSettings, Crossfade};
use serde::{Deserialize, Serialize};

use crate::panels::SidePanel;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub navidrome: NavidromeSettings,
    pub lidarr: LidarrSettings,
    pub playback: PlaybackSettings,
    pub auto_dj: AutoDjSettings,
    pub discovery: DiscoverySettings,
    pub lyrics: LyricsSettings,
    pub discord: DiscordSettings,
    pub side_panel: SidePanel,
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
            search_now: self.search_on_request,
            ..music_core::RequestOptions::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaybackSettings {
    pub volume: f32,
    /// Play every song equally loud.
    pub even_volume: bool,
    /// Fade songs into each other.
    pub crossfade: bool,
    pub crossfade_seconds: u32,
    /// Also where an album goes on to its next song.
    pub crossfade_albums: bool,
    /// Ask the server to transcode down to this bitrate; `None` streams originals.
    pub max_bitrate_kbps: Option<u32>,
    pub scrobble: bool,
    /// The name of the sound device to play through; `None` uses the system's default.
    pub audio_device: Option<String>,
    /// What people call it, to show while it's not connected.
    pub audio_device_label: String,
}

impl PlaybackSettings {
    pub const CROSSFADE_SECONDS: std::ops::RangeInclusive<u32> = 1..=12;

    /// How songs fade into each other, if they do.
    pub fn crossfade(&self) -> Option<Crossfade> {
        let (shortest, longest) = Self::CROSSFADE_SECONDS.into_inner();
        let seconds = self.crossfade_seconds.clamp(shortest, longest);
        self.crossfade.then_some(Crossfade {
            length: Duration::from_secs(seconds.into()),
            within_albums: self.crossfade_albums,
        })
    }
}

impl Default for PlaybackSettings {
    fn default() -> Self {
        Self {
            volume: 0.8,
            even_volume: false,
            crossfade: false,
            crossfade_seconds: 5,
            crossfade_albums: true,
            max_bitrate_kbps: None,
            scrobble: true,
            audio_device: None,
            audio_device_label: String::new(),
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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordSettings {
    /// Show what's playing on the user's Discord profile. Others see it, so only when asked to.
    pub show_playing: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Secrets {
    navidrome_password: String,
    lidarr_api_key: String,
}

const FOLDER: &str = "hatoplayarr";
/// The app's folders before it was called HatoPlayarr.
const OLD_FOLDER: &str = "desktop-player";

/// Where the app keeps its files.
#[derive(Debug, Clone)]
pub struct Paths {
    pub settings: PathBuf,
    pub secrets: PathBuf,
    pub queue: PathBuf,
    /// How loud songs are, for even volume.
    pub loudness: PathBuf,
    pub cover_cache: PathBuf,
}

impl Paths {
    pub fn new() -> Result<Self> {
        let dirs =
            ProjectDirs::from("", "", FOLDER).context("no home directory to store settings in")?;
        Ok(Self {
            settings: dirs.config_dir().join("settings.toml"),
            secrets: dirs.config_dir().join("secrets.toml"),
            queue: dirs.data_dir().join("queue.json"),
            loudness: dirs.data_dir().join("loudness.json"),
            cover_cache: dirs.cache_dir().join("covers"),
        })
    }
}

/// Brings settings, passwords, queue and covers saved under the app's old name along to the new
/// one. Does nothing once that's done.
pub fn move_old_folders() -> Result<()> {
    let (Some(old), Some(new)) = (
        ProjectDirs::from("", "", OLD_FOLDER),
        ProjectDirs::from("", "", FOLDER),
    ) else {
        return Ok(());
    };
    move_folder(old.config_dir(), new.config_dir())?;
    move_folder(old.data_dir(), new.data_dir())?;
    move_folder(old.cache_dir(), new.cache_dir())
}

/// Never touches a `new` folder that already exists.
fn move_folder(old: &Path, new: &Path) -> Result<()> {
    if !old.is_dir() || new.exists() {
        return Ok(());
    }
    if let Some(parent) = new.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(old, new)
        .with_context(|| format!("can't move {} to {}", old.display(), new.display()))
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
    fn old_folder_moves_once_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("hatoplayarr-move-{}", std::process::id()));
        let (old, new) = (dir.join("old"), dir.join("not/there/yet/new"));
        let read = |folder: &Path| std::fs::read_to_string(folder.join("settings.toml")).unwrap();

        // Nothing to move on a fresh install.
        move_folder(&old, &new).unwrap();
        assert!(!new.exists());

        write_file(&old.join("settings.toml"), "mine", true).unwrap();
        move_folder(&old, &new).unwrap();
        assert_eq!(read(&new), "mine");
        assert!(!old.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = std::fs::metadata(new.join("settings.toml")).unwrap();
            assert_eq!(file.permissions().mode() & 0o777, 0o600);
        }

        // An old build that ran again left a folder behind: both stay as they are.
        write_file(&old.join("settings.toml"), "stale", false).unwrap();
        move_folder(&old, &new).unwrap();
        assert_eq!(read(&new), "mine");
        assert_eq!(read(&old), "stale");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_features_are_off_until_turned_on() {
        // A file from before they existed.
        let old: Settings =
            toml::from_str("[playback]\nvolume = 0.35\nreplay_gain = \"off\"\n").unwrap();
        assert_eq!(old.playback.volume, 0.35);
        assert!(!old.playback.even_volume);
        assert_eq!(old.playback.crossfade(), None);
        assert!(!old.discord.show_playing);

        let edited = |seconds| PlaybackSettings {
            crossfade: true,
            crossfade_seconds: seconds,
            ..PlaybackSettings::default()
        };
        let fade = |seconds| {
            edited(seconds)
                .crossfade()
                .map(|fade| fade.length.as_secs())
        };
        assert_eq!([fade(0), fade(5), fade(99)], [Some(1), Some(5), Some(12)]);
    }

    #[test]
    fn secrets_stay_out_of_settings_file() {
        let dir = std::env::temp_dir().join(format!("hatoplayarr-settings-{}", std::process::id()));
        let paths = Paths {
            settings: dir.join("settings.toml"),
            secrets: dir.join("secrets.toml"),
            queue: dir.join("queue.json"),
            loudness: dir.join("loudness.json"),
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
