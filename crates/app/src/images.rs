//! Cover art and artist images: fetched on demand (when a card scrolls into view), cached on
//! disk, decoded off the UI thread and kept in a bounded in-memory LRU.

use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use iced::Color;
use iced::widget::image::Handle;
use lru::LruCache;
use music_core::CoverArtId;
use tokio::sync::Semaphore;
use url::Url;

/// Decoded images kept in memory. Thumbnails are ≤ 300 px, so this is roughly 100 MB at most.
const MEMORY_CAPACITY: usize = 300;
const DISK_MAX_AGE: Duration = Duration::from_secs(14 * 24 * 60 * 60);
const CONCURRENT_FETCHES: usize = 6;

/// Thumbnail size requested for cards and lists; detail headers use [`LARGE`].
pub const THUMB: u32 = 300;
pub const LARGE: u32 = 600;
/// A picture enlarged over the window. Not kept in memory once it's closed.
pub const FULL: u32 = 1600;
pub const TINY: u32 = 96;

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum ImageSource {
    /// Library cover art, fetched through the library provider.
    Cover(CoverArtId),
    /// A plain URL (artist images from external agents, Lidarr posters).
    Url(String),
}

/// Without a URL's query, as this gets logged and Lidarr's URLs have its API key in there.
impl fmt::Debug for ImageSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImageSource::Cover(id) => f.debug_tuple("Cover").field(id).finish(),
            ImageSource::Url(url) => {
                let address = url.split('?').next().unwrap_or_default();
                f.debug_tuple("Url").field(&address).finish()
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImageKey {
    pub source: ImageSource,
    pub size: u32,
}

impl ImageKey {
    pub fn cover(id: &CoverArtId, size: u32) -> Self {
        Self {
            source: ImageSource::Cover(id.clone()),
            size,
        }
    }

    pub fn url(url: &str, size: u32) -> Self {
        Self {
            source: ImageSource::Url(url.to_owned()),
            size,
        }
    }

    fn cache_file_name(&self) -> String {
        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    }
}

enum Slot {
    Loading,
    Ready(Handle),
    Failed,
}

pub struct Images {
    slots: LruCache<ImageKey, Slot>,
    loader: ImageLoader,
}

impl Images {
    pub fn new(cache_dir: PathBuf) -> Self {
        Self {
            slots: LruCache::new(NonZeroUsize::new(MEMORY_CAPACITY).expect("non-zero")),
            loader: ImageLoader {
                http: reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(10))
                    .timeout(Duration::from_secs(30))
                    .build()
                    .unwrap_or_default(),
                cache_dir: Arc::new(cache_dir),
                permits: Arc::new(Semaphore::new(CONCURRENT_FETCHES)),
            },
        }
    }

    /// The decoded image, if it's ready. Doesn't affect LRU order (views are `&self`).
    pub fn get(&self, key: &ImageKey) -> Option<&Handle> {
        match self.slots.peek(key) {
            Some(Slot::Ready(handle)) => Some(handle),
            _ => None,
        }
    }

    /// Mark an image as wanted. Returns a loader to run if it isn't loaded or loading yet.
    pub fn request(&mut self, key: &ImageKey) -> Option<ImageLoader> {
        if self.slots.get(key).is_some() {
            return None;
        }
        self.slots.put(key.clone(), Slot::Loading);
        Some(self.loader.clone())
    }

    pub fn loaded(&mut self, key: ImageKey, result: Result<Handle, String>) {
        match result {
            Ok(handle) => {
                self.slots.put(key, Slot::Ready(handle));
            }
            Err(error) => {
                tracing::debug!(?key, %error, "image failed");
                self.slots.put(key, Slot::Failed);
            }
        }
    }

    /// Drop a decoded image from memory; it stays on disk.
    pub fn forget(&mut self, key: &ImageKey) {
        self.slots.pop(key);
    }

    /// The cached file for an image, if it has been downloaded (MPRIS wants a local file).
    pub fn disk_path(&self, key: &ImageKey) -> Option<PathBuf> {
        let path = self.loader.cache_dir.join(key.cache_file_name());
        path.exists().then_some(path)
    }

    /// Forget everything (e.g. after switching servers).
    pub fn clear(&mut self) {
        self.slots.clear();
    }
}

#[derive(Clone)]
pub struct ImageLoader {
    http: reqwest::Client,
    cache_dir: Arc<PathBuf>,
    permits: Arc<Semaphore>,
}

impl ImageLoader {
    pub async fn load(self, key: ImageKey, url: Url) -> Result<Handle, String> {
        let path = self.cache_dir.join(key.cache_file_name());
        let bytes = match read_fresh(&path).await {
            Some(bytes) => bytes,
            None => {
                let _permit = self.permits.acquire().await.map_err(|e| e.to_string())?;
                let bytes = self
                    .http
                    .get(url)
                    .send()
                    .await
                    .and_then(reqwest::Response::error_for_status)
                    .map_err(fetch_error)?
                    .bytes()
                    .await
                    .map_err(fetch_error)?
                    .to_vec();
                if let Err(error) = write_cache(&path, &bytes).await {
                    tracing::debug!(%error, "couldn't cache image");
                }
                bytes
            }
        };
        let size = key.size;
        tokio::task::spawn_blocking(move || decode(&bytes, size))
            .await
            .map_err(|e| e.to_string())?
    }
}

/// A dark shade of an image's strongest color, for behind it. Dark enough for text on top.
pub fn mood(image: &Handle) -> Option<Color> {
    /// The brightest any of its red, green and blue may be.
    const BRIGHTEST: f32 = 0.34;
    let Handle::Rgba { pixels, .. } = image else {
        return None;
    };
    let pixels = pixels.as_chunks::<4>().0;
    // Similar colors are added up, so that different ones don't mix to brown. Each sum is of
    // red, green, blue and their weight; the last one is for gray, which only counts when
    // there's hardly anything else.
    let mut sums = [[0.0_f32; 4]; 13];
    // About a thousand pixels say enough.
    for [red, green, blue, _] in pixels.iter().step_by((pixels.len() / 1000).max(1)) {
        let color = [*red, *green, *blue].map(|part| f32::from(part) / 255.0);
        let brightest = color.into_iter().fold(0.0, f32::max);
        let range = brightest - color.into_iter().fold(1.0, f32::min);
        add(&mut sums[12], color, 0.02);
        if range > 0.1 {
            let [red, green, blue] = color;
            // Around the color wheel, 0 to 6.
            let hue = if brightest == red {
                ((green - blue) / range).rem_euclid(6.0)
            } else if brightest == green {
                (blue - red) / range + 2.0
            } else {
                (red - green) / range + 4.0
            };
            add(
                &mut sums[(2.0 * hue) as usize % 12],
                color,
                brightest * range,
            );
        }
    }
    let [red, green, blue, weight] = sums.into_iter().max_by(|a, b| a[3].total_cmp(&b[3]))?;
    if weight == 0.0 {
        return None;
    }
    let brightest = red.max(green).max(blue) / weight;
    let scale = BRIGHTEST / brightest.max(BRIGHTEST) / weight;
    Some(Color::from_rgb(red * scale, green * scale, blue * scale))
}

fn add(sum: &mut [f32; 4], [red, green, blue]: [f32; 3], weight: f32) {
    for (sum, part) in sum.iter_mut().zip([red, green, blue, 1.0]) {
        *sum += weight * part;
    }
}

/// What went wrong, without the address's query: a login for Navidrome, an API key for Lidarr.
fn fetch_error(mut error: reqwest::Error) -> String {
    if let Some(url) = error.url_mut() {
        url.set_query(None);
    }
    error.to_string()
}

async fn read_fresh(path: &std::path::Path) -> Option<Vec<u8>> {
    let modified = tokio::fs::metadata(path).await.ok()?.modified().ok()?;
    let age = SystemTime::now()
        .duration_since(modified)
        .unwrap_or_default();
    if age > DISK_MAX_AGE {
        return None;
    }
    tokio::fs::read(path).await.ok()
}

async fn write_cache(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(path, bytes).await
}

/// Decode and shrink to at most `size` px on the long side.
fn decode(bytes: &[u8], size: u32) -> Result<Handle, String> {
    let image = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let image = if image.width() > size || image.height() > size {
        image.resize(size, size, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    Ok(Handle::from_rgba(
        rgba.width(),
        rgba.height(),
        rgba.into_raw(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mood_is_a_dark_shade_of_the_strongest_color() {
        let image = |colors: &[[u8; 3]]| {
            let pixels = (0..64 * 64).flat_map(|i| {
                let [r, g, b] = colors[i % colors.len()];
                [r, g, b, 255]
            });
            mood(&Handle::from_rgba(64, 64, pixels.collect::<Vec<_>>())).unwrap()
        };
        let close = |color: Color, [r, g, b]: [f32; 3]| {
            let off = [color.r - r, color.g - g, color.b - b];
            assert!(off.iter().all(|off| off.abs() < 0.01), "{color:?}");
        };
        // Mostly white, black and gray, with some red.
        let red = [220, 30, 40];
        let scaled = [0.34, 0.34 * 30.0 / 220.0, 0.34 * 40.0 / 220.0];
        close(image(&[[255; 3], [0; 3], [128; 3], red, [90; 3]]), scaled);
        // Red and teal: one of them, not brown.
        close(image(&[red, red, [20, 120, 120]]), scaled);
        close(image(&[[255; 3], [255; 3], [0; 3]]), [0.34; 3]);
        // What's dark already stays as it is.
        close(
            image(&[[10, 20, 40]]),
            [10.0, 20.0, 40.0].map(|part| part / 255.0),
        );
        close(image(&[[0; 3]]), [0.0; 3]);
    }

    #[tokio::test]
    async fn a_failed_image_doesnt_log_its_key() {
        let url = "http://127.0.0.1:1/MediaCover/1/poster.jpg?apikey=secret";
        let key = ImageKey::url(url, THUMB);
        let cache = std::env::temp_dir().join("hatoplayarr-test-no-images");
        let loader = Images::new(cache).loader;
        let error = loader.load(key.clone(), url.parse().unwrap()).await;
        let logged = format!("{key:?} {}", error.unwrap_err());
        assert_eq!(logged.matches("/MediaCover/1/poster.jpg").count(), 2);
        assert!(!logged.contains("secret"), "{logged}");
    }
}
