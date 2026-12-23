//! Measures songs in the background: what's about to play, and the whole library if asked to.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use audio_engine::LoudnessMeter;
use music_core::{AlbumId, LibraryProvider, Song, SongId, SongQuery, SongSort, StreamOptions};
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;

use crate::levels::{LevelStore, MeasuringProgress};

/// How long to leave songs alone that couldn't be measured.
const RETRY_AFTER: Duration = Duration::from_secs(60);
/// Songs listed at a time.
const PAGE: u32 = 500;
/// After this many failures in a row the server is probably gone.
const GIVE_UP_AFTER: usize = 10;

/// What the controller wants to know, most urgent first.
#[derive(Debug, Default)]
pub(crate) struct Wanted {
    pub songs: Vec<Song>,
    /// To be measured completely.
    pub albums: Vec<AlbumId>,
}

#[derive(Debug)]
pub(crate) enum Measured {
    /// There's something new in the store.
    Progress,
    /// Measuring the library ended, by itself or because of a problem.
    LibraryDone(Result<(), String>),
}

#[derive(Clone)]
pub(crate) struct Context {
    pub library: Arc<dyn LibraryProvider>,
    pub stream: StreamOptions,
    pub meter: Arc<dyn LoudnessMeter>,
    pub store: LevelStore,
    pub results: mpsc::UnboundedSender<Measured>,
}

/// Stops everything when dropped.
pub(crate) struct Measurer {
    context: Context,
    wanted: watch::Sender<Wanted>,
    library_run: Option<AbortHandle>,
}

impl Measurer {
    pub(crate) fn start(context: Context) -> Self {
        let (wanted, receiver) = watch::channel(Wanted::default());
        tokio::spawn(Ahead::new(context.clone()).run(receiver));
        Self {
            context,
            wanted,
            library_run: None,
        }
    }

    pub(crate) fn want(&self, wanted: Wanted) {
        self.wanted.send_replace(wanted);
    }

    /// Goes on where it stopped last time.
    pub(crate) fn measure_library(&mut self) {
        if self
            .library_run
            .as_ref()
            .is_some_and(|run| !run.is_finished())
        {
            return;
        }
        self.context
            .store
            .set_progress(Some(MeasuringProgress::default()));
        let context = self.context.clone();
        let run = tokio::spawn(async move {
            let running = Running(context);
            let result = running.0.measure_library().await;
            let context = running.0.clone();
            drop(running);
            context.send(Measured::LibraryDone(result));
        });
        self.library_run = Some(run.abort_handle());
    }

    pub(crate) fn stop_library(&mut self) {
        if let Some(run) = self.library_run.take() {
            run.abort();
        }
    }
}

/// Measuring the library is in progress for as long as this exists, however it ends.
struct Running(Context);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store.set_progress(None);
        self.0.send(Measured::Progress);
    }
}

impl Drop for Measurer {
    fn drop(&mut self) {
        self.stop_library();
    }
}

struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Context {
    fn send(&self, message: Measured) {
        // Fails once the controller has stopped.
        let _ = self.results.send(message);
    }

    /// Whether it worked. Dropping the future stops measuring.
    async fn measure(&self, song: &Song) -> bool {
        // The same quality as when it's played, for people who limit that to save data.
        let source = match self.library.stream_source(song, &self.stream) {
            Ok(source) => source,
            Err(error) => {
                tracing::warn!(%error, "can't measure a song");
                return false;
            }
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let _guard = CancelOnDrop(cancelled.clone());
        let meter = self.meter.clone();
        let result = tokio::task::spawn_blocking(move || meter.measure(&source, &cancelled)).await;
        match result {
            Ok(Ok(loudness)) => {
                tracing::debug!(song = %song.id, ?loudness, "measured");
                self.store.add_song(song.id.clone(), loudness);
                true
            }
            Ok(Err(error)) => {
                tracing::warn!(song = %song.id, %error, "can't measure a song");
                false
            }
            Err(error) => {
                tracing::warn!(%error, "measuring crashed");
                false
            }
        }
    }

    async fn work(&self, step: &Step) -> Outcome {
        match step {
            Step::Measure(song) if self.measure(song).await => Outcome::Measured,
            Step::Measure(_) => Outcome::Failed,
            Step::LookUp(album) => match self.library.album(album).await {
                Ok(detail) => Outcome::Tracks(detail.songs),
                Err(error) => {
                    tracing::warn!(%error, "can't look up an album to measure");
                    Outcome::Failed
                }
            },
        }
    }

    async fn measure_library(&self) -> Result<(), String> {
        let songs = self.all_songs().await?;
        let mut albums: HashMap<AlbumId, Vec<(SongId, Option<Duration>)>> = HashMap::new();
        for song in &songs {
            if let Some(album) = &song.album_id {
                let tracks = albums.entry(album.clone()).or_default();
                tracks.push((song.id.clone(), song.duration));
            }
        }
        let complete = |album: &AlbumId| {
            if !self.store.has_album(album) {
                self.store.complete_album(album, &albums[album]);
            }
        };
        // Songs measured earlier, one by one.
        albums.keys().for_each(complete);

        let measured = songs.iter().filter(|s| self.store.has_song(&s.id)).count();
        let mut progress = MeasuringProgress {
            done: measured,
            total: songs.len(),
        };
        self.store.set_progress(Some(progress));
        self.send(Measured::Progress);
        let todo: Vec<&Song> = songs
            .iter()
            .filter(|s| !self.store.has_song(&s.id))
            .collect();
        let (mut failed, mut failed_in_a_row) = (0, 0);
        for song in todo {
            // It may have been played in the meantime.
            if self.store.has_song(&song.id) || self.measure(song).await {
                failed_in_a_row = 0;
                song.album_id.iter().for_each(complete);
            } else {
                failed += 1;
                failed_in_a_row += 1;
                if failed_in_a_row == GIVE_UP_AFTER {
                    return Err("Stopped measuring: the server's songs can't be read".into());
                }
            }
            progress.done += 1;
            self.store.set_progress(Some(progress));
            self.send(Measured::Progress);
        }
        match failed {
            0 => Ok(()),
            1 => Err("1 song couldn't be measured".into()),
            _ => Err(format!("{failed} songs couldn't be measured")),
        }
    }

    async fn all_songs(&self) -> Result<Vec<Song>, String> {
        let mut songs = Vec::new();
        loop {
            let query = SongQuery {
                sort: SongSort::Album,
                descending: false,
                offset: songs.len() as u32,
                limit: PAGE,
            };
            let page = self
                .library
                .songs(&query)
                .await
                .map_err(|error| format!("Couldn't list your songs: {error}"))?;
            let last = page.items.len() < PAGE as usize;
            songs.extend(page.items);
            if last {
                return Ok(songs);
            }
        }
    }
}

/// Measures what's [`Wanted`].
struct Ahead {
    context: Context,
    /// The songs of the wanted albums, once they're looked up.
    tracks: HashMap<AlbumId, Vec<Song>>,
    failed_songs: HashMap<SongId, Instant>,
    failed_albums: HashMap<AlbumId, Instant>,
}

#[derive(Debug, Clone)]
enum Step {
    Measure(Box<Song>),
    LookUp(AlbumId),
}

/// What came of a [`Step`].
enum Outcome {
    Measured,
    Tracks(Vec<Song>),
    Failed,
}

impl PartialEq for Step {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Measure(a), Self::Measure(b)) => a.id == b.id,
            (Self::LookUp(a), Self::LookUp(b)) => a == b,
            _ => false,
        }
    }
}

impl Ahead {
    fn new(context: Context) -> Self {
        Self {
            context,
            tracks: HashMap::new(),
            failed_songs: HashMap::new(),
            failed_albums: HashMap::new(),
        }
    }

    async fn run(mut self, mut wanted: watch::Receiver<Wanted>) {
        // Until the measurer is dropped.
        while wanted.has_changed().is_ok() {
            let step = self.next_step(&wanted.borrow_and_update());
            let Some(step) = step else {
                let _ = wanted.changed().await;
                continue;
            };
            let context = self.context.clone();
            let outcome = tokio::select! {
                outcome = context.work(&step) => outcome,
                () = self.superseded(&step, &mut wanted) => continue,
            };
            match (step, outcome) {
                (Step::LookUp(album), Outcome::Tracks(tracks)) => {
                    self.tracks.insert(album, tracks);
                }
                (Step::LookUp(album), Outcome::Failed) => {
                    self.failed_albums.insert(album, Instant::now());
                }
                (Step::Measure(song), Outcome::Failed) => {
                    self.failed_songs.insert(song.id, Instant::now());
                }
                (_, _) => {}
            }
            self.complete_albums();
            self.context.send(Measured::Progress);
        }
    }

    /// Resolves once something else is more urgent than `step`, or nothing is wanted anymore.
    async fn superseded(&self, step: &Step, wanted: &mut watch::Receiver<Wanted>) {
        while wanted.changed().await.is_ok() {
            if self.next_step(&wanted.borrow_and_update()).as_ref() != Some(step) {
                return;
            }
        }
    }

    fn next_step(&self, wanted: &Wanted) -> Option<Step> {
        let recently = |at: Option<&Instant>| at.is_some_and(|at| at.elapsed() < RETRY_AFTER);
        let unmeasured = |songs: &[Song]| {
            songs
                .iter()
                .find(|song| {
                    !self.context.store.has_song(&song.id)
                        && !recently(self.failed_songs.get(&song.id))
                })
                .map(|song| Step::Measure(Box::new(song.clone())))
        };
        unmeasured(&wanted.songs).or_else(|| {
            wanted
                .albums
                .iter()
                .filter(|album| !self.context.store.has_album(album))
                .find_map(|album| match self.tracks.get(album) {
                    Some(tracks) => unmeasured(tracks),
                    None if recently(self.failed_albums.get(album)) => None,
                    None => Some(Step::LookUp(album.clone())),
                })
        })
    }

    fn complete_albums(&self) {
        for (album, tracks) in &self.tracks {
            if !self.context.store.has_album(album) {
                let tracks: Vec<_> = tracks.iter().map(|s| (s.id.clone(), s.duration)).collect();
                self.context.store.complete_album(album, &tracks);
            }
        }
    }
}
