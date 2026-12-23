//! [`Presence`] through the Discord app running on this computer: what's playing appears on the
//! user's Discord profile ("Rich Presence").
//!
//! Everything happens in a background task, so a closed or stuck Discord never holds up the
//! player. When Discord goes away, it's looked for again until it's back.

mod activity;
mod covers;
mod ipc;

use std::future::{Future, pending};
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use music_core::{NowPlaying, PlayingAlbum, Presence, PresenceStatus};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::{Instant, sleep, sleep_until};
use url::Url;

pub use covers::CoverSources;
use covers::Covers;
use ipc::{ConnectError, Connection, Incoming};

/// When things are sent. Discord allows five updates in 20 seconds.
#[derive(Debug, Clone)]
pub struct Timing {
    /// How long a song has to stay before it's shown, so skipping through songs shows only the
    /// last one.
    pub settle: Duration,
    /// The least time between two updates.
    pub spacing: Duration,
    /// How long a song waits for its cover before it's shown without.
    pub cover: Duration,
    /// How often to look for a Discord that isn't there.
    pub retry: Duration,
    /// Discord answers at once; one that takes this long is stuck.
    pub answer: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            settle: Duration::from_secs(1),
            spacing: Duration::from_secs(4),
            cover: Duration::from_secs(4),
            retry: Duration::from_secs(15),
            answer: Duration::from_secs(5),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    /// From discord.com/developers. Decides the name and icon people see; it isn't a secret.
    pub application_id: String,
    /// Sockets (named pipes on Windows) where Discord may listen.
    pub addresses: Vec<PathBuf>,
    pub covers: CoverSources,
    pub timing: Timing,
}

impl Options {
    pub fn new(application_id: impl Into<String>) -> Self {
        Self {
            application_id: application_id.into(),
            addresses: ipc::addresses(),
            covers: CoverSources::default(),
            timing: Timing::default(),
        }
    }
}

/// Takes what it shows off the profile again when dropped.
pub struct Discord {
    playing: watch::Sender<Option<NowPlaying>>,
    status: watch::Receiver<PresenceStatus>,
}

impl Discord {
    /// Has to be called inside a tokio runtime.
    pub fn new(options: Options) -> Self {
        let (playing, playing_rx) = watch::channel(None);
        let (status_tx, status) = watch::channel(PresenceStatus::default());
        let worker = Worker {
            covers: Arc::new(Covers::new(options.covers)),
            application_id: options.application_id,
            addresses: options.addresses,
            timing: options.timing,
            playing: playing_rx,
            status: status_tx,
        };
        tokio::spawn(worker.run());
        Self { playing, status }
    }
}

impl Presence for Discord {
    fn show(&self, playing: Option<NowPlaying>) {
        self.playing.send_if_modified(|current| {
            let same = match (&*current, &playing) {
                (Some(current), Some(playing)) => current.looks_like(playing),
                (None, None) => true,
                _ => false,
            };
            if !same {
                *current = playing;
            }
            !same
        });
    }

    fn status(&self) -> PresenceStatus {
        self.status.borrow().clone()
    }
}

/// Why a connection ended.
enum End {
    /// Discord is gone.
    Lost,
    /// The [`Discord`] was dropped.
    Dropped,
}

struct Worker {
    covers: Arc<Covers>,
    application_id: String,
    addresses: Vec<PathBuf>,
    timing: Timing,
    playing: watch::Receiver<Option<NowPlaying>>,
    status: watch::Sender<PresenceStatus>,
}

impl Worker {
    async fn run(mut self) {
        loop {
            let opened =
                Connection::open(&self.addresses, &self.application_id, self.timing.answer).await;
            let status = match opened {
                Ok(connection) => {
                    tracing::info!("connected to Discord");
                    self.status.send_replace(PresenceStatus::Connected);
                    match self.serve(connection).await {
                        End::Dropped => return,
                        End::Lost => tracing::info!("Discord is gone"),
                    }
                    PresenceStatus::NotFound
                }
                Err(ConnectError::NotFound) => PresenceStatus::NotFound,
                Err(ConnectError::Refused(reason)) => PresenceStatus::Refused(reason),
            };
            self.status.send_replace(status);
            tokio::select! {
                () = sleep(self.timing.retry) => {}
                () = dropped(&mut self.playing) => return,
            }
        }
    }

    /// Keeps the profile up to date for as long as the connection lasts.
    async fn serve(&mut self, mut connection: Connection) -> End {
        let mut playing = self.playing.borrow_and_update().clone();
        let mut changed = Instant::now();
        let mut cover = self.cover(None, playing.as_ref());
        let mut shown = Value::Null;
        let mut sent: Option<Instant> = None;
        // Whether `shown` may be out of date.
        let mut stale = true;
        loop {
            let due = stale.then(|| {
                let wait = match cover {
                    Cover::Looking { .. } => self.timing.settle.max(self.timing.cover),
                    Cover::Done(_) => self.timing.settle,
                };
                let settled = changed + wait;
                sent.map_or(settled, |sent| settled.max(sent + self.timing.spacing))
            });
            tokio::select! {
                incoming = connection.next() => match incoming {
                    Ok(Incoming::Ping(ping)) => {
                        if connection.pong(&ping).await.is_err() {
                            return End::Lost;
                        }
                    }
                    Ok(Incoming::Message(message)) => {
                        if message["evt"] == "ERROR" {
                            tracing::warn!(error = %message["data"], "Discord refused an update");
                        }
                    }
                    Ok(Incoming::Close(_)) | Err(_) => return End::Lost,
                },
                changes = self.playing.changed() => {
                    if changes.is_err() {
                        if !shown.is_null() {
                            // It also disappears by itself once the connection closes.
                            let _ = set_activity(&mut connection, &Value::Null).await;
                        }
                        return End::Dropped;
                    }
                    playing = self.playing.borrow_and_update().clone();
                    changed = Instant::now();
                    cover = self.cover(Some(cover), playing.as_ref());
                    stale = true;
                }
                found = cover.look() => {
                    cover = Cover::Done(found);
                    stale = true;
                }
                () = at(due) => {
                    stale = false;
                    let activity = playing
                        .as_ref()
                        .map_or(Value::Null, |playing| activity::of(playing, cover.url()));
                    if activity != shown {
                        if set_activity(&mut connection, &activity).await.is_err() {
                            return End::Lost;
                        }
                        shown = activity;
                        sent = Some(Instant::now());
                    }
                }
            }
        }
    }

    /// The cover to go with a song, carrying on a search for the same album.
    fn cover(&self, before: Option<Cover>, playing: Option<&NowPlaying>) -> Cover {
        let Some(wanted) = playing.and_then(|playing| playing.album.clone()) else {
            return Cover::Done(None);
        };
        match before {
            Some(Cover::Looking { album, search }) if album == wanted => {
                Cover::Looking { album, search }
            }
            _ => match self.covers.known(&wanted) {
                Some(url) => Cover::Done(url),
                None => {
                    let (covers, album) = (self.covers.clone(), wanted.clone());
                    let settle = self.timing.settle;
                    Cover::Looking {
                        album: wanted,
                        search: Box::pin(async move {
                            // Albums that are skipped past aren't looked up.
                            sleep(settle).await;
                            covers.find(&album).await
                        }),
                    }
                }
            },
        }
    }
}

enum Cover {
    Looking {
        album: PlayingAlbum,
        search: Pin<Box<dyn Future<Output = Option<Url>> + Send>>,
    },
    Done(Option<Url>),
}

impl Cover {
    fn url(&self) -> Option<&Url> {
        match self {
            Self::Looking { .. } => None,
            Self::Done(url) => url.as_ref(),
        }
    }

    /// Finishes when the search does; never, if there's none.
    async fn look(&mut self) -> Option<Url> {
        match self {
            Self::Looking { search, .. } => search.await,
            Self::Done(_) => pending().await,
        }
    }
}

async fn set_activity(connection: &mut Connection, activity: &Value) -> io::Result<()> {
    connection
        .send(&json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": activity },
            // Only answers would need telling apart, and they don't matter.
            "nonce": "activity",
        }))
        .await
}

async fn at(due: Option<Instant>) {
    match due {
        Some(due) => sleep_until(due).await,
        None => pending().await,
    }
}

/// Finishes once the sender is gone.
async fn dropped(playing: &mut watch::Receiver<Option<NowPlaying>>) {
    while playing.changed().await.is_ok() {}
}
