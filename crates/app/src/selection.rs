//! Songs picked with Ctrl or Shift held, in one list at a time: a page's songs or the queue. A
//! right-click or a drag on one of them is about all of them.

use std::collections::{HashMap, HashSet};

use music_core::{Mbid, Song, SongId};
use player::{Queue, QueueItem};

use crate::app::Placement;
use crate::format;
use crate::reorder::ListId;
use crate::router::PageId;

/// How far a click with a key held reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Just that row, which is taken out again if it's picked already (Ctrl).
    One,
    /// From the row picked last to that one (Shift).
    Range,
}

/// What the menu can do with everything that's selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Play(Placement),
    AddToPlaylist,
    /// Add to the favorites, or take out of them.
    Star(bool),
    /// Take out of the playlist or queue they're in.
    Remove,
}

/// A row that can be picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// A queue item's uid, or where a song is on its page.
    key: u64,
    /// The song on a page, to notice when it isn't in that place any more.
    song: Option<SongId>,
    /// The album that isn't in the library yet. Its rows are only picked together.
    album: Option<Mbid>,
}

impl Row {
    pub fn of_queue(item: &QueueItem) -> Self {
        Self {
            key: item.uid,
            song: None,
            album: item.waiting().map(|track| track.album.clone()),
        }
    }

    pub fn of_page((index, song): (usize, &Song)) -> Self {
        Self {
            key: index as u64,
            song: Some(song.id.clone()),
            album: None,
        }
    }
}

#[derive(Debug, Default)]
pub struct Selection {
    list: Option<ListId>,
    /// By the row's key.
    picked: HashMap<u64, Pick>,
    /// Goes up with every pick.
    turn: u64,
}

#[derive(Debug)]
struct Pick {
    song: Option<SongId>,
    /// When it was picked, compared to the others.
    turn: u64,
}

impl Selection {
    /// The list with the selected rows, if there are any.
    pub fn list(&self) -> Option<ListId> {
        self.list.filter(|_| !self.picked.is_empty())
    }

    pub fn clear(&mut self) {
        self.list = None;
        self.picked.clear();
    }

    /// Row `at` was clicked with a key held. `rows` is the whole list, from top to bottom.
    pub fn click(&mut self, list: ListId, rows: &[Row], at: usize, reach: Reach) {
        let Some(clicked) = rows.get(at) else {
            return;
        };
        if reach == Reach::One && self.list == Some(list) && self.picked.contains_key(&clicked.key)
        {
            for row in rows.iter().filter(|row| row.goes_with(clicked)) {
                self.picked.remove(&row.key);
            }
            return;
        }
        let from = match reach {
            Reach::One => at,
            Reach::Range => self
                .last(list)
                .and_then(|last| rows.iter().position(|row| row.key == last))
                .unwrap_or(at),
        };
        let between = &rows[from.min(at)..=from.max(at)];
        // Only an album at either end can stick out.
        let ends = [&rows[from], clicked];
        let outside = rows
            .iter()
            .filter(|row| ends.iter().any(|end| row.goes_with(end)));
        self.add(list, outside.chain(between).chain([clicked]));
    }

    /// Select rows along with what's selected already, if that's in the same list.
    pub fn add<'a>(&mut self, list: ListId, rows: impl IntoIterator<Item = &'a Row>) {
        if self.list != Some(list) {
            self.clear();
            self.list = Some(list);
        }
        for row in rows {
            self.turn += 1;
            let pick = Pick {
                song: row.song.clone(),
                turn: self.turn,
            };
            self.picked.insert(row.key, pick);
        }
    }

    /// The row picked last, of those still selected.
    fn last(&self, list: ListId) -> Option<u64> {
        let picked = self.picked.iter().filter(|_| self.list == Some(list));
        picked
            .max_by_key(|(_, pick)| pick.turn)
            .map(|(key, _)| *key)
    }

    /// Whether a queue item is selected.
    pub fn has_item(&self, uid: u64) -> bool {
        self.list == Some(ListId::Queue) && self.picked.contains_key(&uid)
    }

    /// Whether the song in this place on a page is selected.
    pub fn has_song(&self, page: PageId, index: usize, song: &SongId) -> bool {
        self.list == Some(ListId::Page(page))
            && self
                .picked
                .get(&(index as u64))
                .is_some_and(|pick| pick.song.as_ref() == Some(song))
    }

    /// The selected queue items, in the order they're in.
    pub fn items<'a>(&self, queue: &'a Queue) -> Vec<&'a QueueItem> {
        let items = queue.items().iter();
        items.filter(|item| self.has_item(item.uid)).collect()
    }

    /// The selected ones of a page's songs and where they are, from top to bottom.
    pub fn songs<'a>(&self, page: PageId, songs: &'a [Song]) -> Vec<(usize, &'a Song)> {
        let songs = songs.iter().enumerate();
        songs
            .filter(|(index, song)| self.has_song(page, *index, &song.id))
            .collect()
    }

    /// Whether the selected songs are all still where they were on their page.
    pub fn fits(&self, songs: &[Song]) -> bool {
        self.picked.iter().all(|(key, pick)| {
            let song = usize::try_from(*key).ok().and_then(|key| songs.get(key));
            song.map(|song| &song.id) == pick.song.as_ref()
        })
    }

    /// Forget queue items that are gone.
    pub fn queue_changed(&mut self, queue: &Queue) {
        if self.list == Some(ListId::Queue) {
            let left: HashSet<u64> = queue.items().iter().map(|item| item.uid).collect();
            self.picked.retain(|uid, _| left.contains(uid));
        }
    }
}

impl Row {
    /// Whether this row is only picked together with `other`.
    fn goes_with(&self, other: &Row) -> bool {
        self.key == other.key || (self.album.is_some() && self.album == other.album)
    }
}

/// What a selection is called: "3 songs", or "3 songs and 1 album" with one that's on its way.
pub fn label(songs: usize, albums: usize) -> String {
    let count = |n: usize, one, many| format::count(n as u64, one, many);
    match (songs, albums) {
        (songs, 0) => count(songs, "song", "songs"),
        (0, albums) => count(albums, "album", "albums"),
        (songs, albums) => format!(
            "{} and {}",
            count(songs, "song", "songs"),
            count(albums, "album", "albums")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use music_core::memory::MemoryLibrary;

    const PAGE: ListId = ListId::Page(7);

    fn songs(n: usize) -> Vec<Song> {
        MemoryLibrary::generate(1, 1, n, &["Rock"]).songs
    }

    fn rows(songs: &[Song]) -> Vec<Row> {
        songs.iter().enumerate().map(Row::of_page).collect()
    }

    fn selected(selection: &Selection, songs: &[Song]) -> Vec<usize> {
        let picked = selection.songs(7, songs);
        picked.into_iter().map(|(index, _)| index).collect()
    }

    #[test]
    fn ctrl_picks_one_by_one_and_takes_out_again() {
        let songs = songs(8);
        let rows = rows(&songs);
        let mut selection = Selection::default();
        for at in [5, 1, 3] {
            selection.click(PAGE, &rows, at, Reach::One);
        }
        assert_eq!(selected(&selection, &songs), [1, 3, 5], "as they're listed");
        selection.click(PAGE, &rows, 1, Reach::One);
        assert_eq!(selected(&selection, &songs), [3, 5]);
        selection.click(PAGE, &rows, 3, Reach::One);
        selection.click(PAGE, &rows, 5, Reach::One);
        assert_eq!(selection.list(), None, "nothing left");
        selection.click(PAGE, &rows, 99, Reach::One);
        assert_eq!(selection.list(), None, "not a row");
    }

    #[test]
    fn shift_reaches_from_the_last_pick() {
        let songs = songs(12);
        let rows = rows(&songs);
        let mut selection = Selection::default();
        selection.click(PAGE, &rows, 4, Reach::Range);
        assert_eq!(selected(&selection, &songs), [4], "nothing to reach from");
        selection.click(PAGE, &rows, 2, Reach::Range);
        assert_eq!(selected(&selection, &songs), [2, 3, 4], "upwards");
        selection.click(PAGE, &rows, 8, Reach::One);
        selection.click(PAGE, &rows, 10, Reach::Range);
        assert_eq!(selected(&selection, &songs), [2, 3, 4, 8, 9, 10]);
        // With the last pick taken out, the one before it counts.
        selection.click(PAGE, &rows, 10, Reach::One);
        selection.click(PAGE, &rows, 11, Reach::Range);
        assert_eq!(
            selected(&selection, &songs),
            [2, 3, 4, 8, 9, 10, 11],
            "from 9"
        );
    }

    #[test]
    fn one_list_at_a_time() {
        let songs = songs(4);
        let rows = rows(&songs);
        let mut queue = Queue::new();
        queue.replace(songs.clone(), 0);
        let items: Vec<Row> = queue.items().iter().map(Row::of_queue).collect();
        let mut selection = Selection::default();
        selection.click(PAGE, &rows, 1, Reach::One);
        // A range doesn't reach over from another list.
        selection.click(ListId::Queue, &items, 3, Reach::Range);
        assert_eq!(selection.list(), Some(ListId::Queue));
        assert_eq!(selection.items(&queue).len(), 1);
        assert!(selected(&selection, &songs).is_empty());
    }

    #[test]
    fn notices_when_other_songs_are_in_its_place() {
        let mut songs = songs(6);
        let mut selection = Selection::default();
        selection.add(PAGE, &rows(&songs)[1..3]);
        assert!(selection.fits(&songs));
        songs.remove(4);
        assert!(selection.fits(&songs), "that was below");
        songs.remove(0);
        assert!(!selection.fits(&songs));
        assert!(!selection.fits(&[]));
    }

    #[test]
    fn a_waiting_album_is_picked_as_a_whole() {
        let mut queue = Queue::new();
        queue.replace(songs(4), 0);
        let album = Mbid::new("A");
        queue.wait(player::WaitingAlbum {
            mbid: album.clone(),
            artist_mbid: None,
            title: "Album".into(),
            artist: "Somebody".into(),
            year: None,
            when: player::When::Next,
            requested_at: 0,
        });
        let track = |title: &str| player::WaitingTrack {
            album: album.clone(),
            title: Some(title.into()),
            duration: None,
        };
        queue.set_waiting_tracks(&album, ["a", "b", "c"].map(track).into());
        // 1, a, b, c, 2, 3, 4
        let rows: Vec<Row> = queue.items().iter().map(Row::of_queue).collect();
        let selected = |selection: &Selection| -> Vec<usize> {
            let items = selection.items(&queue);
            let places = items.iter().map(|item| queue.position_of(item.uid));
            places.map(Option::unwrap).collect()
        };
        let mut selection = Selection::default();
        selection.click(ListId::Queue, &rows, 2, Reach::One);
        assert_eq!(selected(&selection), [1, 2, 3]);
        selection.click(ListId::Queue, &rows, 5, Reach::Range);
        assert_eq!(selected(&selection), [1, 2, 3, 4, 5]);
        selection.click(ListId::Queue, &rows, 1, Reach::One);
        assert_eq!(selected(&selection), [4, 5]);
        selection.click(ListId::Queue, &rows, 3, Reach::Range);
        assert_eq!(selected(&selection), [1, 2, 3, 4, 5]);

        // Its songs replace it once they're there.
        queue.arrive(&album, songs(3));
        selection.queue_changed(&queue);
        assert_eq!(selection.items(&queue).len(), 2);
        assert_eq!(selection.picked.len(), 2);
    }

    #[test]
    fn labels() {
        assert_eq!(label(1, 0), "1 song");
        assert_eq!(label(12, 0), "12 songs");
        assert_eq!(label(3, 1), "3 songs and 1 album");
        assert_eq!(label(0, 2), "2 albums");
    }
}
