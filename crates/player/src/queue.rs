//! The play queue. Items are stored in play order (what the UI shows); shuffling reorders
//! them and remembers the original order so turning shuffle off restores it.
//!
//! Besides songs, the queue can hold albums that are still on their way into the library. Their
//! rows show what's coming but are never played: everything that moves through the queue skips
//! them, so the current item is always a song. [`Queue::settle`] keeps them ahead of what's
//! playing, and [`Queue::arrive`] swaps in the real songs.

use std::time::Duration;

use music_core::{Mbid, Song};
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    /// Off → All → One → Off, like most players' repeat button.
    pub fn cycle(self) -> Self {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }
}

/// Who put an item in the queue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Origin {
    #[default]
    User,
    AutoDj,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueItem {
    /// Unique within the queue, so the same song can be queued twice.
    pub uid: u64,
    #[serde(flatten)]
    pub content: Content,
    pub origin: Origin,
}

/// What a queue item is. Saved under its own name (`"song": {…}`), which is also how queues
/// were saved when there were only songs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    Song(Box<Song>),
    Waiting(WaitingTrack),
}

impl QueueItem {
    /// The song, unless it isn't in the library yet.
    pub fn song(&self) -> Option<&Song> {
        match &self.content {
            Content::Song(song) => Some(song),
            Content::Waiting(_) => None,
        }
    }

    pub fn waiting(&self) -> Option<&WaitingTrack> {
        match &self.content {
            Content::Song(_) => None,
            Content::Waiting(track) => Some(track),
        }
    }

    fn is_song(&self) -> bool {
        self.song().is_some()
    }

    fn belongs_to(&self, album: &Mbid) -> bool {
        self.waiting().is_some_and(|track| &track.album == album)
    }
}

/// A track of an album that isn't in the library yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingTrack {
    /// The [`WaitingAlbum`] it's part of.
    pub album: Mbid,
    /// `None` until the track list is known; one row then stands for the whole album.
    pub title: Option<String>,
    pub duration: Option<Duration>,
}

/// When an album should play once it's in the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum When {
    /// At once, interrupting what's playing.
    Now,
    /// After the song that's playing by then.
    Next,
    /// When its place in the queue comes up.
    InPlace,
}

/// An album that joins the queue once it's in the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingAlbum {
    /// Release-group MBID.
    pub mbid: Mbid,
    pub artist_mbid: Option<Mbid>,
    pub title: String,
    pub artist: String,
    pub year: Option<i32>,
    pub when: When,
    /// When it was asked for, in seconds since the Unix epoch.
    pub requested_at: u64,
}

/// A place between two items, by uid, since rows may come and go before something is put there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Gap {
    /// The item above it; `None` at the very top.
    pub after: Option<u64>,
    /// The item below it; `None` at the very end.
    pub before: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Queue {
    items: Vec<QueueItem>,
    /// Always a song.
    current: Option<usize>,
    /// Item order from before shuffle was turned on. `Some` means shuffle is on.
    unshuffled: Option<Vec<u64>>,
    repeat: Repeat,
    next_uid: u64,
    /// The albums that waiting items belong to.
    #[serde(default)]
    waiting: Vec<WaitingAlbum>,
}

impl Queue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn items(&self) -> &[QueueItem] {
        &self.items
    }

    /// The songs, leaving out what isn't in the library yet.
    pub fn songs(&self) -> impl DoubleEndedIterator<Item = &Song> {
        self.items.iter().filter_map(QueueItem::song)
    }

    /// Number of rows, waiting ones included.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Whether there's anything to play right now.
    pub fn has_songs(&self) -> bool {
        self.items.iter().any(QueueItem::is_song)
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    pub fn current(&self) -> Option<&QueueItem> {
        self.current.and_then(|i| self.items.get(i))
    }

    pub fn current_song(&self) -> Option<&Song> {
        self.current().and_then(QueueItem::song)
    }

    pub fn get(&self, index: usize) -> Option<&QueueItem> {
        self.items.get(index)
    }

    pub fn position_of(&self, uid: u64) -> Option<usize> {
        self.items.iter().position(|item| item.uid == uid)
    }

    pub fn repeat(&self) -> Repeat {
        self.repeat
    }

    pub fn set_repeat(&mut self, repeat: Repeat) {
        self.repeat = repeat;
    }

    pub fn is_shuffled(&self) -> bool {
        self.unshuffled.is_some()
    }

    /// Songs after the current one (all of them if nothing is current).
    pub fn remaining(&self) -> usize {
        self.items[self.after_current()..]
            .iter()
            .filter(|item| item.is_song())
            .count()
    }

    /// Albums that aren't in the library yet.
    pub fn waiting(&self) -> &[WaitingAlbum] {
        &self.waiting
    }

    pub fn waiting_album(&self, album: &Mbid) -> Option<&WaitingAlbum> {
        self.waiting.iter().find(|waiting| &waiting.mbid == album)
    }

    /// Where the item after the current one is or would go.
    fn after_current(&self) -> usize {
        self.current.map_or(0, |i| i + 1)
    }

    fn make_items(
        &mut self,
        contents: impl IntoIterator<Item = Content>,
        origin: Origin,
    ) -> Vec<QueueItem> {
        contents
            .into_iter()
            .map(|content| {
                self.next_uid += 1;
                QueueItem {
                    uid: self.next_uid,
                    content,
                    origin,
                }
            })
            .collect()
    }

    fn make_songs(&mut self, songs: Vec<Song>, origin: Origin) -> Vec<QueueItem> {
        let songs = songs.into_iter().map(|song| Content::Song(Box::new(song)));
        self.make_items(songs, origin)
    }

    /// Replace the queue and make `start` current. With shuffle on, `start` plays first and
    /// the rest is shuffled. Albums that aren't here yet stay in the queue.
    pub fn replace(&mut self, songs: Vec<Song>, start: usize) -> Option<usize> {
        let waiting: Vec<QueueItem> = std::mem::take(&mut self.items)
            .into_iter()
            .filter(|item| !item.is_song())
            .collect();
        self.items = self.make_songs(songs, Origin::User);
        self.current = (!self.items.is_empty()).then(|| start.min(self.items.len() - 1));
        if self.unshuffled.is_some() {
            let mut order = uids(&self.items);
            order.extend(uids(&waiting));
            self.unshuffled = Some(order);
            if let Some(start) = self.current {
                let first = self.items.remove(start);
                self.items.insert(0, first);
                self.items[1..].shuffle(&mut rand::rng());
                self.current = Some(0);
            }
        }
        self.items.extend(waiting);
        self.settle();
        self.current
    }

    /// Append songs. Returns their uids.
    pub fn add_last(&mut self, songs: Vec<Song>, origin: Origin) -> Vec<u64> {
        let items = self.make_songs(songs, origin);
        self.push_last(items)
    }

    /// Insert songs right after the current one (or at the front if nothing is current).
    pub fn play_next(&mut self, songs: Vec<Song>) -> Vec<u64> {
        let items = self.make_songs(songs, Origin::User);
        let uids = self.insert_next(items);
        self.settle();
        uids
    }

    fn push_last(&mut self, items: Vec<QueueItem>) -> Vec<u64> {
        let uids = uids(&items);
        if let Some(order) = &mut self.unshuffled {
            order.extend(&uids);
        }
        self.items.extend(items);
        uids
    }

    fn insert_next(&mut self, items: Vec<QueueItem>) -> Vec<u64> {
        let uids = uids(&items);
        let current = self.current().map(|item| item.uid);
        if let Some(order) = &mut self.unshuffled {
            let at = current
                .and_then(|uid| order.iter().position(|u| *u == uid))
                .map_or(0, |p| p + 1);
            order.splice(at..at, uids.iter().copied());
        }
        let at = self.after_current();
        self.items.splice(at..at, items);
        uids
    }

    /// Insert songs into a gap. Should the items around it be gone, they go last. Returns their
    /// uids.
    pub fn insert(&mut self, songs: Vec<Song>, gap: Gap) -> Vec<u64> {
        let items = self.make_songs(songs, Origin::User);
        let uids = uids(&items);
        let position = |uid: Option<u64>| uid.and_then(|uid| self.position_of(uid));
        let at = match gap.after {
            None => 0,
            after => position(after)
                .map(|i| i + 1)
                .or_else(|| position(gap.before))
                .unwrap_or(self.items.len()),
        };
        let above = at.checked_sub(1).map(|i| self.items[i].uid);
        if let Some(order) = &mut self.unshuffled {
            // After the same item in the original order.
            let at = above.map_or(0, |above| {
                let above = order.iter().position(|uid| *uid == above);
                above.map_or(order.len(), |p| p + 1)
            });
            order.splice(at..at, uids.iter().copied());
        }
        self.items.splice(at..at, items);
        self.current = self
            .current
            .map(|i| if i >= at { i + uids.len() } else { i });
        self.settle();
        uids
    }

    /// Remove items. Returns `true` if the current item was among them; the next surviving
    /// song becomes current (or none, if nothing followed it). Removing any track of a waiting
    /// album removes the album.
    pub fn remove(&mut self, uids: &[u64]) -> bool {
        let albums: Vec<Mbid> = self
            .items
            .iter()
            .filter(|item| uids.contains(&item.uid))
            .filter_map(|item| item.waiting().map(|track| track.album.clone()))
            .collect();
        self.waiting.retain(|album| !albums.contains(&album.mbid));
        let gone = |item: &QueueItem| {
            uids.contains(&item.uid) || albums.iter().any(|album| item.belongs_to(album))
        };

        let current_removed = self.current().is_some_and(gone);
        // The first surviving song at or after the current position takes over.
        let successor = self.current.and_then(|i| {
            self.items[i..]
                .iter()
                .find(|item| item.is_song() && !gone(item))
                .map(|item| item.uid)
        });

        if let Some(order) = &mut self.unshuffled {
            let removed: Vec<u64> = self
                .items
                .iter()
                .filter(|item| gone(item))
                .map(|item| item.uid)
                .collect();
            order.retain(|uid| !removed.contains(uid));
        }
        self.items.retain(|item| !gone(item));
        self.current = successor.and_then(|uid| self.position_of(uid));
        self.settle();
        current_removed
    }

    /// Move an item to index `to` (clamped). The current item stays current. A waiting track
    /// takes its whole album along, which then keeps its new place.
    pub fn move_item(&mut self, uid: u64, to: usize) {
        let Some(from) = self.position_of(uid) else {
            return;
        };
        let current_uid = self.current().map(|item| item.uid);
        let before = uids(&self.items);
        let item = self.items.remove(from);
        let to = to.min(self.items.len());
        let album = item.waiting().map(|track| track.album.clone());
        if let Some(album) = &album {
            // `to` counts with one track taken out; the rest of its album comes along.
            let anchor = self.items[to..]
                .iter()
                .find(|item| !item.belongs_to(album))
                .map(|item| item.uid);
            self.items.insert(from, item);
            let (block, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.items)
                .into_iter()
                .partition(|item| item.belongs_to(album));
            self.items = others;
            let at = anchor
                .and_then(|uid| self.position_of(uid))
                .unwrap_or(self.items.len());
            self.items.splice(at..at, block);
        } else {
            self.items.insert(to, item);
        }
        self.current = current_uid.and_then(|uid| self.position_of(uid));
        if let Some(album) = album
            && uids(&self.items) != before
        {
            self.set_when(&album, When::InPlace);
        }
        self.settle();
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.waiting.clear();
        self.current = None;
        if self.unshuffled.is_some() {
            self.unshuffled = Some(Vec::new());
        }
    }

    /// Remove Auto DJ items that haven't played yet.
    pub fn clear_upcoming_auto_dj(&mut self) {
        let uids: Vec<u64> = self.items[self.after_current()..]
            .iter()
            .filter(|item| item.origin == Origin::AutoDj)
            .map(|item| item.uid)
            .collect();
        self.remove(&uids);
    }

    /// Make a song current. `None` if it's gone or not here yet.
    pub fn jump_to(&mut self, uid: u64) -> Option<usize> {
        let index = self.position_of(uid)?;
        if !self.items[index].is_song() {
            return None;
        }
        self.go_to(index)
    }

    pub fn set_shuffle(&mut self, on: bool) {
        match (on, self.unshuffled.is_some()) {
            (true, false) => {
                self.unshuffled = Some(uids(&self.items));
                // Keep what has played (and the current item) in place; shuffle the songs
                // ahead. Albums that aren't here yet keep their places among them.
                let places: Vec<usize> = (self.after_current()..self.items.len())
                    .filter(|i| self.items[*i].is_song())
                    .collect();
                let mut songs: Vec<QueueItem> =
                    places.iter().map(|i| self.items[*i].clone()).collect();
                songs.shuffle(&mut rand::rng());
                for (place, song) in places.into_iter().zip(songs) {
                    self.items[place] = song;
                }
            }
            (false, true) => {
                let order = self.unshuffled.take().unwrap_or_default();
                let current_uid = self.current().map(|item| item.uid);
                // Items added while shuffled aren't in `order`; they keep their place at the end.
                self.items.sort_by_key(|item| {
                    order
                        .iter()
                        .position(|uid| *uid == item.uid)
                        .unwrap_or(usize::MAX)
                });
                self.current = current_uid.and_then(|uid| self.position_of(uid));
                self.settle();
            }
            _ => {}
        }
    }

    /// What plays after the current item. `auto` is a natural end of track (where
    /// repeat-one applies), as opposed to the user pressing next.
    pub fn peek_next(&self, auto: bool) -> Option<usize> {
        if auto && self.repeat == Repeat::One && self.current.is_some() {
            return self.current;
        }
        let song_from = |start: usize| (start..self.items.len()).find(|i| self.items[*i].is_song());
        song_from(self.after_current())
            .or_else(|| (self.repeat == Repeat::All).then(|| song_from(0)).flatten())
    }

    /// Move to what [`Queue::peek_next`] returns. Leaves the queue unchanged at the end.
    pub fn advance(&mut self, auto: bool) -> Option<usize> {
        let next = self.peek_next(auto)?;
        self.go_to(next)
    }

    /// Move back one song (wrapping with repeat-all; staying on the first one otherwise).
    pub fn previous(&mut self) -> Option<usize> {
        let current = self.current?;
        let last_song = |items: &[QueueItem]| items.iter().rposition(QueueItem::is_song);
        let previous = last_song(&self.items[..current])
            .or_else(|| {
                (self.repeat == Repeat::All)
                    .then(|| last_song(&self.items))
                    .flatten()
            })
            .unwrap_or(current);
        self.go_to(previous)
    }

    fn go_to(&mut self, index: usize) -> Option<usize> {
        self.current = Some(index);
        self.settle();
        self.current
    }

    // --- Albums that aren't in the library yet ---

    /// Queue an album that isn't in the library yet, or change when a waiting one plays.
    pub fn wait(&mut self, album: WaitingAlbum) {
        let (mbid, when) = (album.mbid.clone(), album.when);
        let rows = if let Some(known) = self.waiting.iter_mut().find(|known| known.mbid == mbid) {
            *known = album;
            self.take_rows(&mbid)
        } else {
            self.waiting.push(album);
            let row = Content::Waiting(WaitingTrack {
                album: mbid,
                title: None,
                duration: None,
            });
            self.make_items([row], Origin::User)
        };
        match when {
            When::InPlace => self.push_last(rows),
            When::Now | When::Next => self.insert_next(rows),
        };
        self.settle();
    }

    /// Show the tracks of a waiting album, once they're known.
    pub fn set_waiting_tracks(&mut self, album: &Mbid, tracks: Vec<WaitingTrack>) {
        if tracks.is_empty() || self.waiting_album(album).is_none() {
            return;
        }
        let rows = self.make_items(tracks.into_iter().map(Content::Waiting), Origin::User);
        self.swap_rows(album, rows);
    }

    /// A waiting album is in the library: its songs take its place. Returns when it was meant
    /// to play and its first song's uid, or `None` if it isn't waiting (any more).
    pub fn arrive(&mut self, album: &Mbid, songs: Vec<Song>) -> Option<(When, u64)> {
        let when = self.waiting_album(album)?.when;
        let items = self.make_songs(songs, Origin::User);
        let first = items.first()?.uid;
        self.swap_rows(album, items);
        self.waiting.retain(|waiting| &waiting.mbid != album);
        self.settle();
        Some((when, first))
    }

    fn set_when(&mut self, album: &Mbid, when: When) {
        if let Some(waiting) = self.waiting.iter_mut().find(|w| &w.mbid == album) {
            waiting.when = when;
        }
    }

    /// Take a waiting album's rows out of the queue.
    fn take_rows(&mut self, album: &Mbid) -> Vec<QueueItem> {
        let current_uid = self.current().map(|item| item.uid);
        let (rows, others) = std::mem::take(&mut self.items)
            .into_iter()
            .partition(|item| item.belongs_to(album));
        self.items = others;
        self.current = current_uid.and_then(|uid| self.position_of(uid));
        if let Some(order) = &mut self.unshuffled {
            let taken = uids(&rows);
            order.retain(|uid| !taken.contains(uid));
        }
        rows
    }

    /// Put `items` where a waiting album's rows are.
    fn swap_rows(&mut self, album: &Mbid, items: Vec<QueueItem>) {
        let Some(at) = self.items.iter().position(|item| item.belongs_to(album)) else {
            return;
        };
        let current_uid = self.current().map(|item| item.uid);
        let floats = self
            .waiting_album(album)
            .is_some_and(|waiting| waiting.when != When::InPlace);
        let new = uids(&items);
        let old: Vec<u64> = self
            .items
            .iter()
            .filter(|item| item.belongs_to(album))
            .map(|item| item.uid)
            .collect();
        self.items.retain(|item| !old.contains(&item.uid));
        self.items.splice(at..at, items);
        if let Some(order) = &mut self.unshuffled {
            // An album that moved along with the current song belongs after it in the original
            // order too; others keep their place there.
            let place = order.iter().position(|uid| old.contains(uid));
            order.retain(|uid| !old.contains(uid));
            let after_current = current_uid
                .and_then(|uid| order.iter().position(|u| *u == uid))
                .map(|p| p + 1);
            let at = if floats { after_current } else { None }
                .or(place)
                .unwrap_or(order.len())
                .min(order.len());
            order.splice(at..at, new);
        }
        self.current = current_uid.and_then(|uid| self.position_of(uid));
    }

    /// Keep waiting albums where they belong, each in one piece. Those to play now or next sit
    /// right after the current song, whichever that is. Others keep their place until playback
    /// passes it; from then on they move along too, so they don't lose their turn.
    fn settle(&mut self) {
        if self.waiting.is_empty() {
            return;
        }
        let current_uid = self.current().map(|item| item.uid);
        let mut rows = Vec::with_capacity(self.items.len());
        // Waiting rows by album (an index into `waiting`), and where each album first showed.
        let mut albums: Vec<(usize, usize, Vec<QueueItem>)> = Vec::new();
        for (at, item) in std::mem::take(&mut self.items).into_iter().enumerate() {
            let Some(track) = item.waiting() else {
                rows.push((at, vec![item]));
                continue;
            };
            let Some(album) = self.waiting.iter().position(|w| w.mbid == track.album) else {
                continue;
            };
            match albums.iter_mut().find(|(known, _, _)| *known == album) {
                Some((_, _, tracks)) => tracks.push(item),
                None => albums.push((album, at, vec![item])),
            }
        }
        let current = self.current;
        let mut floating = Vec::new();
        for (album, at, tracks) in albums {
            let passed = current.is_some_and(|current| at < current);
            let when = &mut self.waiting[album].when;
            let rank = match *when {
                When::Now => 0,
                When::Next => 1,
                When::InPlace if passed => {
                    *when = When::Next;
                    2
                }
                When::InPlace => {
                    rows.push((at, tracks));
                    continue;
                }
            };
            floating.push((rank, tracks));
        }
        floating.sort_by_key(|(rank, _)| *rank);
        rows.sort_by_key(|(at, _)| *at);

        let mut floating = floating.into_iter().flat_map(|(_, tracks)| tracks);
        if current.is_none() {
            self.items.extend(floating.by_ref());
        }
        for (at, items) in rows {
            self.items.extend(items);
            if Some(at) == current {
                self.items.extend(floating.by_ref());
            }
        }
        self.current = current_uid.and_then(|uid| self.position_of(uid));
    }
}

fn uids(items: &[QueueItem]) -> Vec<u64> {
    items.iter().map(|item| item.uid).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use music_core::memory::MemoryLibrary;

    fn songs(n: usize) -> Vec<Song> {
        MemoryLibrary::generate(1, 1, n, &["Rock"]).songs
    }

    fn titles(queue: &Queue) -> Vec<String> {
        queue
            .items()
            .iter()
            .map(|item| match (item.song(), item.waiting()) {
                (Some(song), _) => song.title.replace("Song 1.1.", ""),
                (_, Some(track)) => match &track.title {
                    Some(title) => format!("({title})"),
                    None => format!("({})", track.album),
                },
                _ => unreachable!(),
            })
            .collect()
    }

    fn current_title(queue: &Queue) -> String {
        queue.current_song().unwrap().title.replace("Song 1.1.", "")
    }

    #[test]
    fn replace_sets_current_and_advance_walks_forward() {
        let mut queue = Queue::new();
        assert_eq!(queue.replace(songs(3), 1), Some(1));
        assert_eq!(current_title(&queue), "2");
        assert_eq!(queue.remaining(), 1);
        assert_eq!(queue.advance(false), Some(2));
        assert_eq!(queue.advance(false), None, "end of queue without repeat");
        assert_eq!(queue.current_index(), Some(2), "stays on the last item");
    }

    #[test]
    fn repeat_modes() {
        let mut queue = Queue::new();
        queue.replace(songs(2), 1);
        queue.set_repeat(Repeat::All);
        assert_eq!(queue.peek_next(true), Some(0));
        queue.set_repeat(Repeat::One);
        assert_eq!(queue.peek_next(true), Some(1), "track ends: repeat it");
        assert_eq!(queue.peek_next(false), None, "user presses next: move on");
        assert_eq!(Repeat::Off.cycle().cycle().cycle(), Repeat::Off);
    }

    #[test]
    fn play_next_inserts_after_current() {
        let mut queue = Queue::new();
        queue.replace(songs(3), 0);
        queue.play_next(
            songs(1)
                .into_iter()
                .map(|mut s| {
                    s.title = "X".into();
                    s
                })
                .collect(),
        );
        assert_eq!(titles(&queue), ["1", "X", "2", "3"]);
        assert_eq!(current_title(&queue), "1");
    }

    /// The gap above row `slot`.
    fn gap(queue: &Queue, slot: usize) -> Gap {
        let uid = |i: usize| queue.get(i).map(|item| item.uid);
        Gap {
            after: slot.checked_sub(1).and_then(uid),
            before: uid(slot),
        }
    }

    #[test]
    fn songs_go_into_the_gap_they_are_dropped_in() {
        let mut queue = Queue::new();
        queue.insert(named(&["x"]), gap(&queue, 0));
        assert_eq!(titles(&queue), ["x"]);
        assert_eq!(queue.current(), None, "dropping doesn't play");

        queue.replace(songs(4), 1);
        let uids = queue.insert(named(&["x", "y"]), gap(&queue, 3));
        assert_eq!(titles(&queue), ["1", "2", "3", "x", "y", "4"]);
        assert_eq!(uids, [queue.items()[3].uid, queue.items()[4].uid]);
        assert_eq!(current_title(&queue), "2");
        // Above the current song, which stays current.
        queue.insert(named(&["top"]), gap(&queue, 0));
        assert_eq!(titles(&queue), ["top", "1", "2", "3", "x", "y", "4"]);
        assert_eq!(current_title(&queue), "2");
        queue.insert(named(&["next"]), gap(&queue, 3));
        assert_eq!(queue.peek_next(true), Some(3));
        queue.insert(named(&["last"]), gap(&queue, queue.len()));
        assert_eq!(
            titles(&queue),
            ["top", "1", "2", "next", "3", "x", "y", "4", "last"]
        );
    }

    #[test]
    fn a_gap_is_found_again_when_the_queue_changed() {
        let mut queue = Queue::new();
        queue.replace(songs(4), 0);
        let between = gap(&queue, 2);
        let end = gap(&queue, 4);
        // Auto DJ adding songs doesn't push it further down.
        queue.add_last(named(&["dj"]), Origin::AutoDj);
        queue.insert(named(&["x"]), end);
        assert_eq!(titles(&queue), ["1", "2", "3", "4", "x", "dj"]);
        queue.remove(&[between.after.unwrap()]);
        queue.insert(named(&["y"]), between);
        assert_eq!(titles(&queue), ["1", "y", "3", "4", "x", "dj"]);
        queue.remove(&[between.before.unwrap()]);
        queue.insert(named(&["z"]), between);
        assert_eq!(titles(&queue), ["1", "y", "4", "x", "dj", "z"]);
    }

    #[test]
    fn inserted_songs_keep_their_neighbour_when_unshuffled() {
        let mut queue = Queue::new();
        queue.replace(songs(8), 0);
        queue.set_shuffle(true);
        queue.insert(named(&["x", "y"]), gap(&queue, 4));
        let shuffled = titles(&queue);
        assert_eq!(shuffled[4..6], ["x", "y"], "not shuffled in");
        queue.set_shuffle(false);
        let order = titles(&queue);
        let at = order
            .iter()
            .position(|title| *title == shuffled[3])
            .unwrap();
        assert_eq!(order[at + 1..at + 3], ["x", "y"]);
        assert_eq!(order.len(), 10);
        assert_eq!(current_title(&queue), "1");
    }

    #[test]
    fn same_song_twice_gets_distinct_uids() {
        let mut queue = Queue::new();
        let song = songs(1);
        let a = queue.add_last(song.clone(), Origin::User);
        let b = queue.add_last(song, Origin::User);
        assert_ne!(a, b);
        assert_eq!(queue.len(), 2);
    }

    #[test]
    fn removing_current_moves_to_next_survivor() {
        let mut queue = Queue::new();
        queue.replace(songs(4), 1);
        let uids: Vec<u64> = queue.items()[1..3].iter().map(|i| i.uid).collect();
        assert!(queue.remove(&uids));
        assert_eq!(titles(&queue), ["1", "4"]);
        assert_eq!(current_title(&queue), "4");

        let last = queue.items()[1].uid;
        assert!(queue.remove(&[last]));
        assert_eq!(
            queue.current_index(),
            None,
            "nothing followed the removed current"
        );
    }

    #[test]
    fn removing_other_items_keeps_current() {
        let mut queue = Queue::new();
        queue.replace(songs(3), 2);
        let first = queue.items()[0].uid;
        assert!(!queue.remove(&[first]));
        assert_eq!(current_title(&queue), "3");
        assert_eq!(queue.current_index(), Some(1));
    }

    #[test]
    fn move_keeps_current_item() {
        let mut queue = Queue::new();
        queue.replace(songs(4), 1);
        let last = queue.items()[3].uid;
        queue.move_item(last, 0);
        assert_eq!(titles(&queue), ["4", "1", "2", "3"]);
        assert_eq!(current_title(&queue), "2");
        assert_eq!(queue.current_index(), Some(2));
    }

    #[test]
    fn shuffle_keeps_history_and_restores_order() {
        let mut queue = Queue::new();
        queue.replace(songs(30), 4);
        queue.set_shuffle(true);
        assert!(queue.is_shuffled());
        assert_eq!(
            titles(&queue)[..5],
            ["1", "2", "3", "4", "5"],
            "played part untouched"
        );
        assert_eq!(current_title(&queue), "5");
        let mut sorted = titles(&queue);
        sorted.sort_by_key(|t| t.parse::<u32>().unwrap());
        assert_eq!(sorted.len(), 30, "shuffle is a permutation");

        queue.add_last(
            songs(1)
                .into_iter()
                .map(|mut s| {
                    s.title = "X".into();
                    s
                })
                .collect(),
            Origin::User,
        );
        queue.advance(false);
        let now_playing = current_title(&queue);

        queue.set_shuffle(false);
        let expected: Vec<String> = (1..=30)
            .map(|n| n.to_string())
            .chain(["X".to_owned()])
            .collect();
        assert_eq!(titles(&queue), expected);
        assert_eq!(
            current_title(&queue),
            now_playing,
            "current survives unshuffle"
        );
    }

    #[test]
    fn replace_while_shuffled_plays_chosen_track_first() {
        let mut queue = Queue::new();
        queue.set_shuffle(true);
        queue.replace(songs(10), 6);
        assert_eq!(queue.current_index(), Some(0));
        assert_eq!(current_title(&queue), "7");
        queue.set_shuffle(false);
        assert_eq!(queue.current_index(), Some(6));
    }

    #[test]
    fn clear_upcoming_auto_dj_keeps_played_and_user_items() {
        let mut queue = Queue::new();
        queue.replace(songs(2), 0);
        queue.add_last(songs(2), Origin::AutoDj);
        queue.advance(false);
        queue.advance(false); // now on the first Auto DJ item
        queue.add_last(songs(1), Origin::User);
        queue.clear_upcoming_auto_dj();
        let origins: Vec<Origin> = queue.items().iter().map(|i| i.origin).collect();
        assert_eq!(
            origins,
            [Origin::User, Origin::User, Origin::AutoDj, Origin::User]
        );
        assert_eq!(queue.current_index(), Some(2));
    }

    #[test]
    fn previous_stays_on_first_or_wraps() {
        let mut queue = Queue::new();
        queue.replace(songs(3), 0);
        assert_eq!(queue.previous(), Some(0));
        queue.set_repeat(Repeat::All);
        assert_eq!(queue.previous(), Some(2));
    }

    #[test]
    fn serializes_round_trip() {
        let mut queue = Queue::new();
        queue.replace(songs(3), 1);
        queue.set_shuffle(true);
        let json = serde_json::to_string(&queue).unwrap();
        let restored: Queue = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, queue);
    }

    // --- Albums that aren't in the library yet ---

    fn named(titles: &[&str]) -> Vec<Song> {
        songs(titles.len())
            .into_iter()
            .zip(titles)
            .map(|(mut song, title)| {
                song.title = (*title).into();
                song
            })
            .collect()
    }

    fn album(mbid: &str, when: When) -> WaitingAlbum {
        WaitingAlbum {
            mbid: Mbid::new(mbid),
            artist_mbid: None,
            title: format!("Album {mbid}"),
            artist: "Somebody".into(),
            year: None,
            when,
            requested_at: 0,
        }
    }

    fn tracks(mbid: &str, titles: &[&str]) -> Vec<WaitingTrack> {
        titles
            .iter()
            .map(|title| WaitingTrack {
                album: Mbid::new(mbid),
                title: Some((*title).into()),
                duration: None,
            })
            .collect()
    }

    /// Songs 1 to `n` with the first one playing, and an album of two tracks (a, b) on its way.
    fn waiting_queue(n: usize, when: When) -> Queue {
        let mut queue = Queue::new();
        queue.replace(songs(n), 0);
        queue.wait(album("A", when));
        queue.set_waiting_tracks(&Mbid::new("A"), tracks("A", &["a", "b"]));
        queue
    }

    #[test]
    fn a_waiting_album_is_one_row_until_its_tracks_are_known() {
        let mut queue = Queue::new();
        queue.replace(songs(2), 0);
        queue.wait(album("A", When::Next));
        assert_eq!(titles(&queue), ["1", "(A)", "2"]);
        queue.set_waiting_tracks(&Mbid::new("A"), Vec::new());
        assert_eq!(titles(&queue), ["1", "(A)", "2"]);
        queue.set_waiting_tracks(&Mbid::new("A"), tracks("A", &["a", "b"]));
        assert_eq!(titles(&queue), ["1", "(a)", "(b)", "2"]);
        queue.set_waiting_tracks(&Mbid::new("B"), tracks("B", &["x"]));
        assert_eq!(queue.len(), 4, "not an album that's waiting");
    }

    #[test]
    fn next_albums_move_along_with_the_current_song() {
        for when in [When::Now, When::Next] {
            let mut queue = waiting_queue(4, when);
            assert_eq!(titles(&queue), ["1", "(a)", "(b)", "2", "3", "4"]);
            assert_eq!(queue.remaining(), 3, "only songs count");
            assert_eq!(queue.peek_next(true), Some(3), "waiting rows don't play");

            queue.advance(true);
            assert_eq!(titles(&queue), ["1", "2", "(a)", "(b)", "3", "4"]);
            assert_eq!(current_title(&queue), "2");

            let last = queue.items().last().unwrap().uid;
            queue.jump_to(last);
            assert_eq!(titles(&queue), ["1", "2", "3", "4", "(a)", "(b)"]);
            assert_eq!(queue.advance(true), None, "nothing left that can play");
            assert_eq!(current_title(&queue), "4");

            queue.previous();
            assert_eq!(titles(&queue), ["1", "2", "3", "(a)", "(b)", "4"]);
            assert_eq!(current_title(&queue), "3");
        }
    }

    #[test]
    fn an_album_in_place_moves_along_once_playback_passes_it() {
        let mut queue = waiting_queue(2, When::InPlace);
        queue.add_last(named(&["X", "Y"]), Origin::User);
        assert_eq!(titles(&queue), ["1", "2", "(a)", "(b)", "X", "Y"]);
        queue.advance(true);
        assert_eq!(titles(&queue), ["1", "2", "(a)", "(b)", "X", "Y"]);
        queue.advance(true);
        assert_eq!(titles(&queue), ["1", "2", "X", "(a)", "(b)", "Y"]);
        assert_eq!(current_title(&queue), "X");
        queue.advance(true);
        assert_eq!(titles(&queue), ["1", "2", "X", "Y", "(a)", "(b)"]);
    }

    #[test]
    fn arrived_songs_take_the_waiting_rows_place() {
        let mut queue = waiting_queue(3, When::Next);
        queue.advance(true);
        let (when, first) = queue
            .arrive(&Mbid::new("A"), named(&["a", "b", "c"]))
            .unwrap();
        assert_eq!(when, When::Next);
        assert_eq!(titles(&queue), ["1", "2", "a", "b", "c", "3"]);
        assert_eq!(current_title(&queue), "2");
        assert_eq!(queue.position_of(first), Some(2));
        assert!(queue.waiting().is_empty());
        assert_eq!(queue.arrive(&Mbid::new("A"), named(&["a"])), None);

        let mut queue = waiting_queue(2, When::InPlace);
        queue.add_last(named(&["X"]), Origin::User);
        queue.arrive(&Mbid::new("A"), named(&["a", "b"]));
        assert_eq!(titles(&queue), ["1", "2", "a", "b", "X"]);
    }

    #[test]
    fn albums_to_play_now_go_before_those_to_play_next() {
        let mut queue = waiting_queue(2, When::Next);
        queue.wait(album("B", When::Now));
        queue.wait(album("C", When::InPlace));
        assert_eq!(titles(&queue), ["1", "(B)", "(a)", "(b)", "2", "(C)"]);
        // Asking again changes when it plays instead of queueing it twice.
        queue.wait(album("B", When::InPlace));
        assert_eq!(titles(&queue), ["1", "(a)", "(b)", "2", "(C)", "(B)"]);
        queue.wait(album("C", When::Now));
        assert_eq!(titles(&queue), ["1", "(C)", "(a)", "(b)", "2", "(B)"]);
        assert_eq!(queue.waiting().len(), 3);
    }

    #[test]
    fn an_album_is_removed_and_moved_as_a_whole() {
        let mut queue = waiting_queue(4, When::Next);
        let b = queue.items()[2].uid;
        // Within itself: not a move.
        queue.move_item(b, 1);
        assert_eq!(titles(&queue), ["1", "(a)", "(b)", "2", "3", "4"]);
        assert_eq!(queue.waiting()[0].when, When::Next);
        // Between 3 and 4, counted with the track taken out.
        queue.move_item(b, 4);
        assert_eq!(titles(&queue), ["1", "2", "3", "(a)", "(b)", "4"]);
        assert_eq!(queue.waiting()[0].when, When::InPlace);
        // A song dropped inside an album doesn't split it.
        let two = queue.items()[1].uid;
        queue.move_item(two, 3);
        assert_eq!(titles(&queue), ["1", "3", "(a)", "(b)", "2", "4"]);
        // Nor do songs dropped there from elsewhere.
        let inside = gap(&queue, 3);
        let x = queue.insert(named(&["x"]), inside);
        assert_eq!(titles(&queue), ["1", "3", "(a)", "(b)", "x", "2", "4"]);
        queue.remove(&x);
        // Among the songs already played: next up instead.
        queue.jump_to(two);
        queue.move_item(b, 0);
        assert_eq!(titles(&queue), ["1", "3", "2", "(a)", "(b)", "4"]);
        assert_eq!(current_title(&queue), "2");

        let a = queue.items()[3].uid;
        assert!(!queue.remove(&[a]));
        assert_eq!(titles(&queue), ["1", "3", "2", "4"]);
        assert!(queue.waiting().is_empty());
    }

    #[test]
    fn removing_the_current_song_skips_waiting_rows() {
        let mut queue = waiting_queue(2, When::Next);
        let current = queue.current().unwrap().uid;
        assert!(queue.remove(&[current]));
        assert_eq!(current_title(&queue), "2");
        assert_eq!(titles(&queue), ["2", "(a)", "(b)"]);
        let current = queue.current().unwrap().uid;
        assert!(queue.remove(&[current]));
        assert_eq!(queue.current_index(), None);
        assert_eq!(titles(&queue), ["(a)", "(b)"]);
        assert!(!queue.has_songs());
        assert_eq!(queue.peek_next(false), None);
    }

    #[test]
    fn playing_something_else_keeps_waiting_albums_but_clearing_drops_them() {
        for shuffle in [false, true] {
            let mut queue = Queue::new();
            queue.set_shuffle(shuffle);
            queue.wait(album("A", When::Next));
            queue.wait(album("B", When::InPlace));
            assert_eq!(titles(&queue), ["(A)", "(B)"]);
            assert_eq!(queue.current_index(), None);
            queue.replace(named(&["X", "X"]), 0);
            assert_eq!(titles(&queue), ["X", "(A)", "X", "(B)"]);
            queue.clear();
            assert!(queue.is_empty() && queue.waiting().is_empty());
        }
    }

    #[test]
    fn repeat_and_waiting_albums() {
        let mut queue = waiting_queue(2, When::InPlace);
        queue.set_repeat(Repeat::All);
        queue.advance(true);
        queue.advance(true);
        assert_eq!(current_title(&queue), "1", "wraps past the waiting rows");
        assert_eq!(titles(&queue), ["1", "2", "(a)", "(b)"]);
        queue.previous();
        assert_eq!(current_title(&queue), "2", "and back");
        queue.set_repeat(Repeat::One);
        assert_eq!(queue.peek_next(true), queue.current_index());
    }

    #[test]
    fn shuffling_mixes_only_songs_and_unshuffling_places_arrived_ones() {
        let mut queue = waiting_queue(20, When::InPlace);
        queue.add_last(named(&["X"]), Origin::User);
        queue.set_shuffle(true);
        assert_eq!(titles(&queue)[20..22], ["(a)", "(b)"], "kept its place");
        queue.arrive(&Mbid::new("A"), named(&["a", "b", "c"]));
        assert_eq!(titles(&queue)[20..23], ["a", "b", "c"]);
        queue.set_shuffle(false);
        let mut expected: Vec<String> = (1..=20).map(|n| n.to_string()).collect();
        expected.extend(["a", "b", "c", "X"].map(String::from));
        assert_eq!(titles(&queue), expected);

        // One that moved along belongs after the song it followed.
        let mut queue = waiting_queue(3, When::Next);
        queue.set_shuffle(true);
        queue.advance(true);
        let playing = current_title(&queue);
        queue.arrive(&Mbid::new("A"), named(&["a", "b"]));
        queue.set_shuffle(false);
        let titles = titles(&queue);
        let at = titles.iter().position(|t| *t == playing).unwrap();
        assert_eq!(titles[at + 1..at + 3], ["a", "b"]);
    }

    #[test]
    fn auto_dj_songs_can_be_cleared_around_waiting_albums() {
        let mut queue = waiting_queue(1, When::InPlace);
        queue.add_last(songs(2), Origin::AutoDj);
        assert_eq!(queue.remaining(), 2);
        queue.clear_upcoming_auto_dj();
        assert_eq!(titles(&queue), ["1", "(a)", "(b)"]);
    }

    #[test]
    fn loads_queues_saved_before_albums_could_wait() {
        let saved = include_str!("../tests/fixtures/queue_songs_only.json");
        let queue: Queue = serde_json::from_str(saved).unwrap();
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.songs().count(), 2);
        assert_eq!(queue.current_song().unwrap().title, "Fern Song 2");
        assert!(queue.waiting().is_empty());
    }

    #[test]
    fn waiting_albums_survive_saving() {
        let mut queue = waiting_queue(2, When::Now);
        queue.wait(album("B", When::InPlace));
        let json = serde_json::to_string(&queue).unwrap();
        let restored: Queue = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, queue);
    }
}
