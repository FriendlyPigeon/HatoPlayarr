//! Lyrics, in the side bar's panel and larger beside the cover when what's playing fills the
//! window. After Feishin's sidebar lyrics: the current song's lyrics
//! (the library's own, else an online lyrics database), with the line being sung lit up and
//! kept in the middle. Clicking a line seeks to it; scrolling by hand pauses the
//! following for a couple of seconds.

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::advanced::widget::operation::{Outcome, Scrollable};
use iced::advanced::widget::{Id, Operation, operate};
use iced::widget::operation::scroll_to;
use iced::widget::scrollable::{AbsoluteOffset, Viewport};
use iced::widget::{Space, button, column, container, responsive, scrollable, text};
use iced::{Element, Fill, Rectangle, Size, Task, Vector};
use lru::LruCache;
use music_core::{LibraryProvider, Lyrics, LyricsProvider, Song, SongId};

use crate::app::Message;
use crate::services::describe;
use crate::theme;
use crate::widgets;

const SCROLL_ID: &str = "lyrics-scroll";
/// Start centering a line this long before it's sung, so it's in place when it lights up
/// (Feishin's `lineLeadTimeMs`).
const LEAD: Duration = Duration::from_millis(800);
/// After a manual scroll, leave the view alone this long (Feishin's `MANUAL_SCROLL_PAUSE_MS`).
const MANUAL_SCROLL_PAUSE: Duration = Duration::from_secs(2);
const SCROLL_DURATION: Duration = Duration::from_millis(350);
/// Scroll reports this soon after we moved the view are echoes of that, not the user.
const SETTLE: Duration = Duration::from_millis(150);
/// Scroll reports within this many pixels of where we put the view are ours.
const DRIFT: f32 = 3.0;
const CACHE_SIZE: usize = 32;
const LINE_SIZE: f32 = 20.0;

/// Lyrics for a song and where they came from.
#[derive(Debug)]
pub struct Found {
    pub lyrics: Lyrics,
    pub source: String,
}

#[derive(Debug, Clone)]
pub enum Event {
    Loaded(SongId, Result<Option<Arc<Found>>, String>),
    Scrolled(Viewport),
    /// Where the scrollable should be for the centered line.
    Measured(f32),
    Frame(Instant),
    /// A line was clicked.
    Seek(Duration),
    /// A line is about to start between two position reports.
    Tick,
}

#[derive(Debug, Default)]
pub enum Status {
    /// Nothing playing.
    #[default]
    Idle,
    Loading,
    Ready(Option<Arc<Found>>),
    Failed(String),
}

#[derive(Debug, Clone, Copy)]
struct Animation {
    from: f32,
    to: f32,
    start: Instant,
}

pub struct State {
    song: Option<SongId>,
    status: Status,
    /// The last song that was looked up has lyrics.
    had_any: bool,
    cache: LruCache<SongId, Option<Arc<Found>>>,
    /// The line lit up.
    active: Option<usize>,
    /// The line kept in the middle: the active one, or the next one just before it starts.
    focus: Option<usize>,
    /// The view should be re-centered even if `focus` didn't change.
    stale: bool,
    /// Jump straight there next time instead of animating (fresh view or lyrics).
    snap: bool,
    /// The scrollable's offset as last reported or set.
    offset: f32,
    /// Where we last put the view, to tell our scrolling from the user's.
    placed: Option<f32>,
    settle_until: Option<Instant>,
    paused_until: Option<Instant>,
    animation: Option<Animation>,
}

impl State {
    pub fn new() -> Self {
        Self {
            song: None,
            status: Status::Idle,
            had_any: false,
            cache: LruCache::new(NonZeroUsize::new(CACHE_SIZE).expect("non-zero")),
            active: None,
            focus: None,
            stale: false,
            snap: true,
            offset: 0.0,
            placed: None,
            settle_until: None,
            paused_until: None,
            animation: None,
        }
    }

    fn found(&self) -> Option<&Found> {
        match &self.status {
            Status::Ready(Some(found)) => Some(found),
            _ => None,
        }
    }

    fn synced(&self) -> Option<&Lyrics> {
        self.found()
            .map(|found| &found.lyrics)
            .filter(|lyrics| lyrics.synced)
    }

    /// Whether there are lyrics to show. While they're being looked up it's as with the song
    /// before, so that the view doesn't change back and forth.
    pub fn expected(&self) -> bool {
        match &self.status {
            Status::Loading => self.had_any,
            _ => self.found().is_some(),
        }
    }

    /// Why there are none.
    pub fn problem(&self) -> Option<&'static str> {
        match &self.status {
            Status::Ready(None) => Some("No lyrics found for this song."),
            Status::Failed(_) => Some("Couldn't look up lyrics."),
            Status::Idle | Status::Loading | Status::Ready(Some(_)) => None,
        }
    }

    pub fn animating(&self) -> bool {
        self.animation.is_some()
    }

    /// Forget everything looked up (another library, or the online lookup was switched).
    pub fn clear(&mut self) {
        self.cache.clear();
        self.song = None;
        self.status = Status::Idle;
    }

    /// The lyrics view was just built: a new scrollable starts at the top.
    pub fn view_created(&mut self, now: Instant) {
        if let Status::Ready(found) = &self.status {
            self.had_any = found.is_some();
        }
        self.offset = 0.0;
        self.placed = Some(0.0);
        self.settle_until = Some(now + SETTLE);
        self.animation = None;
        self.paused_until = None;
        self.focus = None;
        self.stale = true;
        self.snap = true;
    }

    /// Show `song`'s lyrics. Returns true when they have to be looked up.
    pub fn show(&mut self, song: Option<&SongId>, now: Instant) -> bool {
        if self.song.as_ref() == song {
            return false;
        }
        self.song = song.cloned();
        self.active = None;
        match song {
            None => self.status = Status::Idle,
            Some(id) => match self.cache.get(id) {
                Some(found) => {
                    self.status = Status::Ready(found.clone());
                    self.view_created(now);
                }
                None => {
                    self.status = Status::Loading;
                    return true;
                }
            },
        }
        false
    }

    pub fn loaded(
        &mut self,
        song: SongId,
        result: Result<Option<Arc<Found>>, String>,
        now: Instant,
    ) {
        if let Ok(found) = &result {
            self.cache.put(song.clone(), found.clone());
        }
        if self.song.as_ref() != Some(&song) {
            return;
        }
        self.status = match result {
            Ok(found) => Status::Ready(found),
            Err(error) => Status::Failed(error),
        };
        self.view_created(now);
    }

    /// Light up the line sung at `position` and keep the view on it.
    pub fn sync(&mut self, position: Duration, now: Instant) -> Task<Message> {
        let Some(found) = self.found() else {
            return Task::none();
        };
        if !found.lyrics.synced {
            if !std::mem::take(&mut self.stale) {
                return Task::none();
            }
            self.snap = true;
            return self.measured(0.0, now);
        }
        let active = found.lyrics.line_at(position);
        let focus = found.lyrics.line_at(position + LEAD);
        self.active = active;
        if focus != self.focus {
            self.focus = focus;
            self.stale = true;
        }
        if !self.stale || self.paused(now) {
            return Task::none();
        }
        self.paused_until = None;
        self.stale = false;
        match focus {
            None => self.measured(0.0, now),
            Some(line) => operate(MeasureLine::new(line_id(line)))
                .map(|offset| Message::Lyrics(Event::Measured(offset))),
        }
    }

    /// How long until the lit or centered line changes, for lyrics that are synced.
    pub fn next_change(&self, position: Duration) -> Option<Duration> {
        let lyrics = self.synced()?;
        let lit = lyrics.next_start_after(position);
        let centered = lyrics
            .next_start_after(position + LEAD)
            .map(|start| start - LEAD);
        lit.into_iter()
            .chain(centered)
            .min()
            .map(|at| at.saturating_sub(position))
    }

    pub fn measured(&mut self, target: f32, now: Instant) -> Task<Message> {
        if self.paused(now) {
            return Task::none();
        }
        if std::mem::take(&mut self.snap) || (target - self.offset).abs() < 1.0 {
            self.animation = None;
            return self.place(target, now);
        }
        self.animation = Some(Animation {
            from: self.offset,
            to: target,
            start: now,
        });
        Task::none()
    }

    pub fn frame(&mut self, now: Instant) -> Task<Message> {
        let Some(animation) = self.animation else {
            return Task::none();
        };
        let t = (now.saturating_duration_since(animation.start).as_secs_f32()
            / SCROLL_DURATION.as_secs_f32())
        .min(1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        if t >= 1.0 {
            self.animation = None;
        }
        self.place(
            animation.from + (animation.to - animation.from) * eased,
            now,
        )
    }

    fn place(&mut self, y: f32, now: Instant) -> Task<Message> {
        self.offset = y;
        self.placed = Some(y);
        self.settle_until = Some(now + SETTLE);
        scroll_to(SCROLL_ID, AbsoluteOffset { x: 0.0, y })
    }

    /// The scrollable reports its offset `y`.
    pub fn scrolled(&mut self, y: f32, now: Instant) {
        let ours = self.animation.is_some()
            || self.settle_until.is_some_and(|until| now < until)
            || self
                .placed
                .is_some_and(|placed| (placed - y).abs() <= DRIFT);
        self.offset = y;
        if !ours {
            self.paused_until = Some(now + MANUAL_SCROLL_PAUSE);
            self.placed = None;
            self.stale = true;
        }
    }

    /// The view got wider or narrower, so its lines may wrap elsewhere: keep the current one in
    /// the middle, without animating. Plain lyrics stay where they are.
    pub fn rewrapped(&mut self, now: Instant) {
        if self.synced().is_none() || self.paused(now) {
            return;
        }
        self.settle_until = Some(now + SETTLE);
        self.animation = None;
        self.stale = true;
        self.snap = true;
    }

    /// Follow the song again right away (after a line was clicked).
    pub fn resume(&mut self) {
        self.paused_until = None;
        self.stale = true;
    }

    fn paused(&self, now: Instant) -> bool {
        self.paused_until.is_some_and(|until| now < until)
    }
}

fn line_id(line: usize) -> Id {
    Id::from(format!("lyric-{line}"))
}

/// Finds where the scrollable has to be for a line to sit in its middle.
struct MeasureLine {
    scrollable: Id,
    line: Id,
    viewport: Option<(Rectangle, Rectangle)>,
    line_bounds: Option<Rectangle>,
}

impl MeasureLine {
    fn new(line: Id) -> Self {
        Self {
            scrollable: Id::new(SCROLL_ID),
            line,
            viewport: None,
            line_bounds: None,
        }
    }
}

impl Operation<f32> for MeasureLine {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<f32>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        _translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        if id == Some(&self.scrollable) {
            self.viewport = Some((bounds, content_bounds));
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.line) {
            self.line_bounds = Some(bounds);
        }
    }

    fn finish(&self) -> Outcome<f32> {
        let (Some((viewport, content)), Some(line)) = (self.viewport, self.line_bounds) else {
            return Outcome::None;
        };
        // Layout bounds ignore scrolling, so this is the line's place within the content.
        let center = line.center_y() - content.y;
        let max = (content.height - viewport.height).max(0.0);
        Outcome::Some((center - viewport.height / 2.0).clamp(0.0, max))
    }
}

/// Synced lyrics from the library, else synced from the online source, else plain from either.
pub async fn find(
    library: Option<Arc<dyn LibraryProvider>>,
    online: Option<Arc<dyn LyricsProvider>>,
    song: Song,
) -> Result<Option<Arc<Found>>, String> {
    let found = |lyrics: Lyrics, source: &str| {
        Arc::new(Found {
            lyrics,
            source: source.to_owned(),
        })
    };
    let mut plain = None;
    if let Some(library) = &library {
        match library.lyrics(&song).await {
            Ok(Some(lyrics)) if !lyrics.lines.is_empty() => {
                if lyrics.synced {
                    return Ok(Some(found(lyrics, library.name())));
                }
                plain = Some(found(lyrics, library.name()));
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "library lyrics lookup failed"),
        }
    }
    if let Some(online) = &online {
        match online.lyrics(&song).await {
            Ok(Some(lyrics)) if !lyrics.lines.is_empty() => {
                if lyrics.synced || plain.is_none() {
                    return Ok(Some(found(lyrics, online.name())));
                }
            }
            Ok(_) => {}
            Err(error) if plain.is_none() => {
                return Err(format!("{}: {}", online.name(), describe(&error)));
            }
            Err(error) => tracing::warn!(%error, "online lyrics lookup failed"),
        }
    }
    Ok(plain)
}

/// Beside the panel's title: what kind of lyrics these are and where they're from.
pub fn caption(state: &State) -> Option<String> {
    let found = state.found()?;
    let kind = if found.lyrics.synced {
        "Synced"
    } else {
        "Not synced"
    };
    Some(format!("{kind} · {}", found.source))
}

/// The lyrics for the side bar.
pub fn view(state: &State) -> Element<'_, Message> {
    sized(state, false)
}

/// The lyrics to read from further away: larger the more room there is, and without a scrollbar.
pub fn big(state: &State) -> Element<'_, Message> {
    sized(state, true)
}

fn sized(state: &State, big: bool) -> Element<'_, Message> {
    match &state.status {
        Status::Idle => widgets::empty("Play a song to see its lyrics."),
        Status::Loading => widgets::empty("Looking for lyrics…"),
        Status::Failed(error) => container(
            column![
                text("Couldn't look up lyrics").size(14),
                // Errors can have long addresses in them.
                text(error)
                    .size(12)
                    .color(theme::MUTED)
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(6)
            .padding(24)
            .align_x(iced::Alignment::Center),
        )
        .center(Fill)
        .into(),
        Status::Ready(None) => widgets::empty("No lyrics found for this song."),
        Status::Ready(Some(found)) if found.lyrics.synced => synced(state, found, big),
        Status::Ready(Some(found)) => plain(found, big),
    }
}

fn synced<'a>(state: &'a State, found: &'a Found, big: bool) -> Element<'a, Message> {
    let active = state.active;
    responsive(move |size: Size| {
        let line_size = if big {
            let fitting = (size.width / 20.0).min(size.height / 8.0);
            fitting.clamp(22.0, 44.0).round()
        } else {
            LINE_SIZE
        };
        // Room above the first line and below the last, so either can sit in the middle.
        let pad = (size.height / 2.0 - line_size).max(0.0);
        let mut lines = column![Space::new().height(pad)].spacing(line_size * 0.7);
        for (i, line) in found.lyrics.lines.iter().enumerate() {
            let label = if line.text.is_empty() {
                "♪"
            } else {
                line.text.as_str()
            };
            let start = line.start.unwrap_or_default();
            lines = lines.push(
                container(
                    button(
                        text(label)
                            .size(line_size)
                            .font(widgets::bold())
                            .width(Fill),
                    )
                    .padding(0)
                    .width(Fill)
                    .style(theme::lyric_line(active == Some(i)))
                    .on_press(Message::Lyrics(Event::Seek(start))),
                )
                .id(line_id(i)),
            );
        }
        lines = lines.push(Space::new().height(pad));
        scrollable(container(lines).padding([0, 20]).width(Fill))
            .id(SCROLL_ID)
            .height(Fill)
            .direction(scrollbar(big))
            .style(theme::scrollbar)
            .on_scroll(|viewport| Message::Lyrics(Event::Scrolled(viewport)))
            .into()
    })
    .into()
}

fn scrollbar(big: bool) -> scrollable::Direction {
    scrollable::Direction::Vertical(if big {
        scrollable::Scrollbar::hidden()
    } else {
        scrollable::Scrollbar::default()
    })
}

fn plain(found: &Found, big: bool) -> Element<'_, Message> {
    let size = if big { 20.0 } else { 15.0 };
    let lines = found
        .lyrics
        .lines
        .iter()
        .map(move |line| text(&line.text).size(size).into());
    scrollable(
        container(column(lines).spacing(size * 0.4))
            .padding([12, 20])
            .width(Fill),
    )
    .id(SCROLL_ID)
    .height(Fill)
    .direction(scrollbar(big))
    .style(theme::scrollbar)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with(lrc: &str) -> State {
        let mut state = State::new();
        let now = Instant::now();
        let song = SongId::new("s");
        assert!(state.show(Some(&song), now));
        let found = Found {
            lyrics: Lyrics::from_lrc(lrc),
            source: "test".into(),
        };
        state.loaded(song, Ok(Some(Arc::new(found))), now);
        state
    }

    #[test]
    fn lit_line_and_next_change() {
        let mut state = state_with("[00:02.00]a\n[00:05.00]b\n[00:09.00]c");
        let now = Instant::now();
        let _ = state.sync(Duration::from_secs(3), now);
        assert_eq!(state.active, Some(0));
        // Centering "b" starts 0.8 s before it lights up.
        assert_eq!(
            state.next_change(Duration::from_secs(3)),
            Some(Duration::from_millis(1200))
        );
        let _ = state.sync(Duration::from_millis(4300), now);
        assert_eq!((state.active, state.focus), (Some(0), Some(1)));
        assert_eq!(
            state.next_change(Duration::from_millis(4300)),
            Some(Duration::from_millis(700))
        );
    }

    #[test]
    fn the_large_view_doesnt_change_while_looking_up_the_next_song() {
        let now = Instant::now();
        let mut state = state_with("[00:02.00]a");
        assert!(state.expected());
        for (song, found) in [("b", None), ("c", None), ("s", None)] {
            let id = SongId::new(song);
            let before = state.expected();
            if state.show(Some(&id), now) {
                assert_eq!(state.expected(), before, "while looking up {song}");
                state.loaded(id, Ok(found), now);
                assert!(!state.expected() && state.problem().is_some());
            } else {
                assert!(state.expected(), "{song} was looked up before");
            }
        }
    }

    #[test]
    fn manual_scroll_pauses_following() {
        let mut state = state_with("[00:02.00]a\n[00:05.00]b");
        let start = Instant::now();
        let _ = state.measured(120.0, start);
        assert_eq!(state.placed, Some(120.0), "first placement snaps");

        // Our own scroll echoing back isn't the user.
        let later = start + Duration::from_millis(500);
        state.scrolled(121.0, later);
        assert!(!state.paused(later));
        // Far from where we put it: the user scrolled.
        state.scrolled(600.0, later);
        assert!(state.paused(later));
        assert!(state.sync(Duration::from_secs(6), later).units() == 0);
        assert!(!state.paused(later + MANUAL_SCROLL_PAUSE));
        assert!(state.stale, "re-centers once the pause is over");
    }
}
