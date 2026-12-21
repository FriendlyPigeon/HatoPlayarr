//! Answers kept for a day, by MusicBrainz ID.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use music_core::Mbid;

const TTL: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) struct Cache<T> {
    /// How many answers to keep at most.
    max: usize,
    entries: Mutex<HashMap<Mbid, (Instant, T)>>,
}

impl<T: Clone> Cache<T> {
    pub fn new(max: usize) -> Self {
        Self {
            max,
            entries: Mutex::new(HashMap::new()),
        }
    }

    pub fn get(&self, mbid: &Mbid) -> Option<T> {
        let entries = self.entries.lock().ok()?;
        let (at, answer) = entries.get(mbid)?;
        (at.elapsed() < TTL).then(|| answer.clone())
    }

    pub fn store(&self, mbid: &Mbid, answer: T) {
        if let Ok(mut entries) = self.entries.lock() {
            if entries.len() >= self.max {
                entries.retain(|_, (at, _)| at.elapsed() < TTL);
                if entries.len() >= self.max {
                    entries.clear();
                }
            }
            entries.insert(mbid.clone(), (Instant::now(), answer));
        }
    }
}
