//! Saves the play queue and position so the next start picks up where you left off, and how loud
//! songs are so they only need measuring once.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use player::{Levels, Queue};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    /// Which server/user the queue belongs to; IDs mean nothing elsewhere.
    pub server: String,
    pub queue: Queue,
    pub position_ms: u64,
}

impl Session {
    pub fn position(&self) -> Duration {
        Duration::from_millis(self.position_ms)
    }
}

pub fn server_key(url: &str, username: &str) -> String {
    format!("{}|{}", url.trim().trim_end_matches('/'), username.trim())
}

pub fn load(path: &Path) -> Option<Session> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes)
        .inspect_err(|error| tracing::warn!(%error, "ignoring unreadable saved queue"))
        .ok()
}

pub async fn save(path: PathBuf, session: Session) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let json = serde_json::to_string(&session).map_err(|e| e.to_string())?;
        crate::settings::write_file(&path, &json, false).map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// By [`server_key`]: song IDs mean nothing elsewhere.
#[derive(Default, Serialize, Deserialize)]
struct LoudnessFile {
    servers: BTreeMap<String, Levels>,
}

fn load_loudness(path: &Path) -> LoudnessFile {
    let Ok(bytes) = std::fs::read(path) else {
        return LoudnessFile::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|error| {
        tracing::warn!(%error, "ignoring unreadable saved loudness");
        LoudnessFile::default()
    })
}

pub fn load_levels(path: &Path, server: &str) -> Levels {
    load_loudness(path)
        .servers
        .remove(server)
        .unwrap_or_default()
}

/// Leaves what's saved of other servers alone.
pub fn save_levels(path: &Path, server: String, levels: Levels) -> Result<(), String> {
    let mut file = load_loudness(path);
    file.servers.insert(server, levels);
    let json = serde_json::to_string(&file).map_err(|e| e.to_string())?;
    crate::settings::write_file(path, &json, false).map_err(|e| format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_kept_for_each_server() {
        let dir = std::env::temp_dir().join(format!("hatoplayarr-levels-{}", std::process::id()));
        let path = dir.join("loudness.json");
        let levels = |lufs: f32| -> Levels {
            let json = format!(r#"{{"songs": {{"a": {{"lufs": {lufs}, "peak": 1.0}}}}}}"#);
            serde_json::from_str(&json).unwrap()
        };
        assert_eq!(load_levels(&path, "one"), Levels::default());

        save_levels(&path, "one".into(), levels(-8.5)).unwrap();
        save_levels(&path, "two".into(), levels(-12.0)).unwrap();
        save_levels(&path, "one".into(), levels(-9.0)).unwrap();
        assert_eq!(load_levels(&path, "one"), levels(-9.0));
        assert_eq!(load_levels(&path, "two"), levels(-12.0));

        std::fs::write(&path, "{broken").unwrap();
        assert_eq!(load_levels(&path, "one"), Levels::default());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn round_trip() {
        let library = music_core::memory::MemoryLibrary::generate(1, 1, 3, &["Rock"]);
        let mut queue = Queue::new();
        queue.replace(library.songs.clone(), 1);
        let dir = std::env::temp_dir().join(format!("hatoplayarr-persist-{}", std::process::id()));
        let path = dir.join("queue.json");
        let session = Session {
            server: server_key("https://music.example.com/", "alice"),
            queue,
            position_ms: 61_500,
        };
        save(path.clone(), session).await.unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.server, "https://music.example.com|alice");
        assert_eq!(loaded.queue.len(), 3);
        assert_eq!(loaded.queue.current_index(), Some(1));
        assert_eq!(loaded.position(), Duration::from_millis(61_500));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
