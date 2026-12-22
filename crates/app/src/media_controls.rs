//! Media keys and the system's "now playing" controls via souvlaki: MPRIS on Linux (also
//! `playerctl` and desktop widgets), System Media Transport Controls on Windows.

use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iced::Subscription;
use iced::futures::Stream;
use iced::futures::stream;
use iced::window::Window;
use iced::window::raw_window_handle::RawWindowHandle;
use player::{PlaybackStatus, PlayerSnapshot};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};
use tokio::sync::mpsc;

/// Windows ties media keys to a window, so there they can only start once it's open.
pub const NEEDS_WINDOW: bool = cfg!(windows);

type Events = Arc<Mutex<Option<mpsc::UnboundedReceiver<MediaControlEvent>>>>;

pub struct Mpris {
    controls: MediaControls,
    events: Events,
    /// What was last published, to avoid redundant D-Bus traffic.
    published: Option<(String, Option<String>)>,
}

/// The window's handle for [`Mpris::start`]; `None` anywhere but on Windows.
pub fn window_handle(window: &dyn Window) -> Option<isize> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

impl Mpris {
    pub fn start(window: Option<isize>) -> Result<Self, String> {
        // souvlaki panics without one.
        if NEEDS_WINDOW && window.is_none() {
            return Err("the window has no handle".into());
        }
        let mut controls = MediaControls::new(PlatformConfig {
            display_name: "HatoPlayarr",
            dbus_name: "hatoplayarr",
            hwnd: window.map(|handle| handle as *mut c_void),
        })
        .map_err(|error| format!("{error:?}"))?;
        let (sender, receiver) = mpsc::unbounded_channel();
        controls
            .attach(move |event| {
                let _ = sender.send(event);
            })
            .map_err(|error| format!("{error:?}"))?;
        Ok(Self {
            controls,
            events: Arc::new(Mutex::new(Some(receiver))),
            published: None,
        })
    }

    pub fn events(&self) -> Subscription<MediaControlEvent> {
        Subscription::run_with(Slot(self.events.clone()), stream)
    }

    /// Publish the current track and playback state. `cover` is a local file (never the
    /// server URL, which embeds credentials).
    pub fn update(&mut self, snapshot: &PlayerSnapshot, position: Duration, cover: Option<&Path>) {
        let cover_url = cover.map(|path| format!("file://{}", path.display()));
        match snapshot.current_song() {
            Some(song) => {
                let key = (song.id.to_string(), cover_url.clone());
                if self.published.as_ref() != Some(&key) {
                    let artist = song.artist_line();
                    let result = self.controls.set_metadata(MediaMetadata {
                        title: Some(&song.title),
                        album: song.album.as_deref(),
                        artist: Some(&artist),
                        cover_url: cover_url.as_deref(),
                        duration: song.duration.or(snapshot.duration),
                    });
                    if let Err(error) = result {
                        tracing::debug!(?error, "mpris metadata");
                    }
                    self.published = Some(key);
                }
            }
            None => {
                if self.published.take().is_some() {
                    let _ = self.controls.set_metadata(MediaMetadata::default());
                }
            }
        }
        let progress = Some(MediaPosition(position));
        let playback = match snapshot.status {
            PlaybackStatus::Playing => MediaPlayback::Playing { progress },
            PlaybackStatus::Paused => MediaPlayback::Paused { progress },
            PlaybackStatus::Stopped => MediaPlayback::Stopped,
        };
        if let Err(error) = self.controls.set_playback(playback) {
            tracing::debug!(?error, "mpris playback");
        }
    }
}

/// Hashes the same for the app's lifetime so the subscription isn't restarted.
#[derive(Clone)]
struct Slot(Events);

impl Hash for Slot {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "mpris-events".hash(state);
    }
}

fn stream(slot: &Slot) -> impl Stream<Item = MediaControlEvent> + use<> {
    let receiver = slot.0.lock().ok().and_then(|mut slot| slot.take());
    stream::unfold(receiver, |receiver| async move {
        let mut receiver = receiver?;
        let event = receiver.recv().await?;
        Some((event, Some(receiver)))
    })
}
