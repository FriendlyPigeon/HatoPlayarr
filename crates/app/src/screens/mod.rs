//! Routed pages. Each module owns its page state and view; `app` runs their updates.

pub mod activity;
pub mod album;
pub mod albums;
pub mod artist;
pub mod artists;
pub mod favorites;
pub mod genres;
pub mod home;
pub mod lidarr;
pub mod playlist;
pub mod playlists;
pub mod profile;
pub mod remote_album;
pub mod remote_artist;
pub mod search;
pub mod settings;
pub mod songs;
pub mod wanted;

pub enum Screen {
    Home(home::State),
    /// All of them, or a genre's.
    Albums(albums::State),
    Album(album::State),
    Artists(artists::State),
    /// Boxed: the biggest page by far.
    Artist(Box<artist::State>),
    Songs(songs::State),
    Genres(genres::State),
    Favorites(favorites::State),
    /// Lists the app's playlists, kept fresh on the app itself.
    Playlists,
    Playlist(playlist::State),
    Search(search::State),
    Settings,
    RemoteArtist(remote_artist::State),
    RemoteAlbum(remote_album::State),
    Activity(activity::State),
    Wanted(wanted::State),
}
