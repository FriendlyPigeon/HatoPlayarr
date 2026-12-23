use std::time::Duration;

use serde::{Deserialize, Serialize};
use url::Url;

/// Something the audio engine can play. Library providers build these from songs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaSource {
    pub url: Url,
    /// Extra HTTP headers, for providers that authenticate with headers instead of the URL.
    pub headers: Vec<(String, String)>,
    pub duration_hint: Option<Duration>,
    /// Play it this many dB louder or quieter. `None` leaves it as it is.
    pub gain_db: Option<f32>,
}

impl MediaSource {
    pub fn from_url(url: Url) -> Self {
        Self {
            url,
            headers: Vec::new(),
            duration_hint: None,
            gain_db: None,
        }
    }
}

/// How the library provider should deliver the stream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamOptions {
    /// Ask the server to transcode down to this bitrate. `None` streams the original.
    pub max_bitrate_kbps: Option<u32>,
    /// Target format when transcoding, e.g. `"opus"`. `None` lets the server decide.
    pub format: Option<String>,
}
