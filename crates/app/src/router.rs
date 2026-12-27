//! Browser-style navigation. Every visited page keeps its state (loaded data, scroll position),
//! so Back/Forward are instant and don't refetch.

use std::sync::Arc;

use music_core::{AlbumId, ArtistId, Mbid, PlaylistId, RemoteAlbum};

use crate::screens::Screen;

pub type PageId = u64;

const MAX_HISTORY: usize = 50;

#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Home,
    Albums,
    Album(AlbumId),
    Artists,
    Artist(ArtistId),
    Songs,
    Genres,
    /// The albums of a genre, by name.
    Genre(String),
    Favorites,
    Playlists,
    Playlist(PlaylistId),
    Search(String),
    Settings,
    /// An artist that isn't in the library, by MBID (acquisition provider page).
    RemoteArtist(Mbid),
    /// An album that isn't in the library, as far as it's known where it was opened from.
    RemoteAlbum(Arc<RemoteAlbum>),
    Activity,
    /// Every album Lidarr is looking for.
    Wanted,
}

impl Route {
    /// Top-level sections, highlighted in the sidebar.
    pub fn section(&self) -> Route {
        match self {
            Route::Album(_) => Route::Albums,
            Route::Artist(_) => Route::Artists,
            Route::Genre(_) => Route::Genres,
            Route::Playlist(_) => Route::Playlists,
            other => other.clone(),
        }
    }
}

pub struct Page {
    pub id: PageId,
    pub route: Route,
    pub screen: Screen,
    /// Vertical scroll offset of the page's main scrollable, restored on Back/Forward.
    pub scroll: f32,
}

#[derive(Default)]
pub struct Router {
    pages: Vec<Page>,
    index: usize,
    next_id: PageId,
}

impl Router {
    pub fn current(&self) -> Option<&Page> {
        self.pages.get(self.index)
    }

    pub fn current_mut(&mut self) -> Option<&mut Page> {
        self.pages.get_mut(self.index)
    }

    pub fn current_route(&self) -> Option<&Route> {
        self.current().map(|page| &page.route)
    }

    /// Open a new page after the current one, dropping any forward history.
    pub fn push(&mut self, route: Route, screen: Screen) -> PageId {
        if !self.pages.is_empty() {
            self.pages.truncate(self.index + 1);
        }
        self.next_id += 1;
        let id = self.next_id;
        self.pages.push(Page {
            id,
            route,
            screen,
            scroll: 0.0,
        });
        if self.pages.len() > MAX_HISTORY {
            self.pages.remove(0);
        }
        self.index = self.pages.len() - 1;
        id
    }

    /// Replace the current page in place (no new history entry).
    pub fn replace(&mut self, route: Route, screen: Screen) -> PageId {
        if self.pages.is_empty() {
            return self.push(route, screen);
        }
        self.next_id += 1;
        let id = self.next_id;
        self.pages[self.index] = Page {
            id,
            route,
            screen,
            scroll: 0.0,
        };
        id
    }

    pub fn can_go_back(&self) -> bool {
        self.index > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.index + 1 < self.pages.len()
    }

    pub fn back(&mut self) -> bool {
        let moved = self.can_go_back();
        if moved {
            self.index -= 1;
        }
        moved
    }

    pub fn forward(&mut self) -> bool {
        let moved = self.can_go_forward();
        if moved {
            self.index += 1;
        }
        moved
    }

    pub fn page(&self, id: PageId) -> Option<&Page> {
        self.pages.iter().find(|page| page.id == id)
    }

    pub fn page_mut(&mut self, id: PageId) -> Option<&mut Page> {
        self.pages.iter_mut().find(|page| page.id == id)
    }

    pub fn pages_mut(&mut self) -> impl Iterator<Item = &mut Page> {
        self.pages.iter_mut()
    }

    /// Forget all history (e.g. after switching servers, when every ID is invalid).
    pub fn clear(&mut self) {
        self.pages.clear();
        self.index = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_forward_and_truncate() {
        let mut router = Router::default();
        let a = router.push(Route::Home, Screen::Settings);
        let b = router.push(Route::Albums, Screen::Settings);
        assert!(router.back());
        assert_eq!(router.current().unwrap().id, a);
        assert!(router.forward());
        assert_eq!(router.current().unwrap().id, b);
        assert!(!router.forward());

        router.back();
        let c = router.push(Route::Settings, Screen::Settings);
        assert!(!router.can_go_forward(), "pushing drops forward history");
        assert!(router.page_mut(b).is_none());
        assert_eq!(router.current().unwrap().id, c);
    }
}
