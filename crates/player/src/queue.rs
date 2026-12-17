//! The play queue. Items are stored in play order (what the UI shows); shuffling reorders
//! them and remembers the original order so turning shuffle off restores it.

use music_core::Song;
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
    pub song: Song,
    pub origin: Origin,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Queue {
    items: Vec<QueueItem>,
    current: Option<usize>,
    /// Item order from before shuffle was turned on. `Some` means shuffle is on.
    unshuffled: Option<Vec<u64>>,
    repeat: Repeat,
    next_uid: u64,
}

impl Queue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn items(&self) -> &[QueueItem] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    pub fn current(&self) -> Option<&QueueItem> {
        self.current.and_then(|i| self.items.get(i))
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

    /// Items after the current one (all of them if nothing is current).
    pub fn remaining(&self) -> usize {
        match self.current {
            Some(i) => self.items.len() - i - 1,
            None => self.items.len(),
        }
    }

    fn make_items(&mut self, songs: Vec<Song>, origin: Origin) -> Vec<QueueItem> {
        songs
            .into_iter()
            .map(|song| {
                self.next_uid += 1;
                QueueItem {
                    uid: self.next_uid,
                    song,
                    origin,
                }
            })
            .collect()
    }

    /// Replace the queue and make `start` current. With shuffle on, `start` plays first and
    /// the rest is shuffled.
    pub fn replace(&mut self, songs: Vec<Song>, start: usize) -> Option<usize> {
        let items = self.make_items(songs, Origin::User);
        self.items = items;
        if self.items.is_empty() {
            self.current = None;
            if self.unshuffled.is_some() {
                self.unshuffled = Some(Vec::new());
            }
            return None;
        }
        let start = start.min(self.items.len() - 1);
        self.current = Some(start);
        if self.unshuffled.is_some() {
            self.unshuffled = Some(self.uids());
            let first = self.items.remove(start);
            self.items.insert(0, first);
            self.items[1..].shuffle(&mut rand::rng());
            self.current = Some(0);
        }
        self.current
    }

    /// Append songs. Returns their uids.
    pub fn add_last(&mut self, songs: Vec<Song>, origin: Origin) -> Vec<u64> {
        let items = self.make_items(songs, origin);
        let uids: Vec<u64> = items.iter().map(|item| item.uid).collect();
        if let Some(order) = &mut self.unshuffled {
            order.extend(&uids);
        }
        self.items.extend(items);
        uids
    }

    /// Insert songs right after the current one (or at the front if nothing is current).
    pub fn play_next(&mut self, songs: Vec<Song>) -> Vec<u64> {
        let items = self.make_items(songs, Origin::User);
        let uids: Vec<u64> = items.iter().map(|item| item.uid).collect();
        let at = self.current.map_or(0, |i| i + 1);

        if let Some(order) = &mut self.unshuffled {
            let current_uid = self.current.map(|i| self.items[i].uid);
            let order_at = current_uid
                .and_then(|uid| order.iter().position(|u| *u == uid))
                .map_or(0, |p| p + 1);
            order.splice(order_at..order_at, uids.iter().copied());
        }
        self.items.splice(at..at, items);
        uids
    }

    /// Remove items. Returns `true` if the current item was among them; the next surviving
    /// item becomes current (or none, if nothing followed it).
    pub fn remove(&mut self, uids: &[u64]) -> bool {
        let current_uid = self.current().map(|item| item.uid);
        let current_removed = current_uid.is_some_and(|uid| uids.contains(&uid));

        // The first surviving item at or after the current position takes over.
        let successor = self.current.and_then(|i| {
            self.items[i..]
                .iter()
                .find(|item| !uids.contains(&item.uid))
                .map(|item| item.uid)
        });

        self.items.retain(|item| !uids.contains(&item.uid));
        if let Some(order) = &mut self.unshuffled {
            order.retain(|uid| !uids.contains(uid));
        }
        self.current = successor.and_then(|uid| self.position_of(uid));
        current_removed
    }

    /// Move an item to index `to` (clamped). The current item stays current.
    pub fn move_item(&mut self, uid: u64, to: usize) {
        let Some(from) = self.position_of(uid) else {
            return;
        };
        let current_uid = self.current().map(|item| item.uid);
        let item = self.items.remove(from);
        let to = to.min(self.items.len());
        self.items.insert(to, item);
        self.current = current_uid.and_then(|uid| self.position_of(uid));
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.current = None;
        if self.unshuffled.is_some() {
            self.unshuffled = Some(Vec::new());
        }
    }

    /// Remove Auto DJ items that haven't played yet.
    pub fn clear_upcoming_auto_dj(&mut self) {
        let start = self.current.map_or(0, |i| i + 1);
        let uids: Vec<u64> = self.items[start..]
            .iter()
            .filter(|item| item.origin == Origin::AutoDj)
            .map(|item| item.uid)
            .collect();
        self.remove(&uids);
    }

    pub fn jump_to(&mut self, uid: u64) -> Option<usize> {
        let index = self.position_of(uid)?;
        self.current = Some(index);
        Some(index)
    }

    pub fn set_shuffle(&mut self, on: bool) {
        match (on, self.unshuffled.is_some()) {
            (true, false) => {
                self.unshuffled = Some(self.uids());
                // Keep what has played (and the current item) in place; shuffle what's ahead.
                let start = self.current.map_or(0, |i| i + 1);
                self.items[start..].shuffle(&mut rand::rng());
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
            }
            _ => {}
        }
    }

    /// What plays after the current item. `auto` is a natural end of track (where
    /// repeat-one applies), as opposed to the user pressing next.
    pub fn peek_next(&self, auto: bool) -> Option<usize> {
        if self.items.is_empty() {
            return None;
        }
        let Some(current) = self.current else {
            return Some(0);
        };
        if auto && self.repeat == Repeat::One {
            Some(current)
        } else if current + 1 < self.items.len() {
            Some(current + 1)
        } else if self.repeat == Repeat::All {
            Some(0)
        } else {
            None
        }
    }

    /// Move to what [`Queue::peek_next`] returns. Leaves the queue unchanged at the end.
    pub fn advance(&mut self, auto: bool) -> Option<usize> {
        let next = self.peek_next(auto)?;
        self.current = Some(next);
        Some(next)
    }

    /// Move back one item (wrapping with repeat-all; staying on the first item otherwise).
    pub fn previous(&mut self) -> Option<usize> {
        let current = self.current?;
        let previous = match current {
            0 if self.repeat == Repeat::All => self.items.len() - 1,
            0 => 0,
            i => i - 1,
        };
        self.current = Some(previous);
        Some(previous)
    }

    fn uids(&self) -> Vec<u64> {
        self.items.iter().map(|item| item.uid).collect()
    }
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
            .map(|item| item.song.title.replace("Song 1.1.", ""))
            .collect()
    }

    fn current_title(queue: &Queue) -> String {
        queue.current().unwrap().song.title.replace("Song 1.1.", "")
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
}
