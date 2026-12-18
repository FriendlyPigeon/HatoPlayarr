//! Routed pages. Each module owns its page state and view; `app` runs their updates.

pub mod activity;
pub mod album;
pub mod albums;
pub mod artist;
pub mod artists;
pub mod home;
pub mod lidarr;
pub mod playlist;
pub mod playlists;
pub mod remote_artist;
pub mod search;
pub mod settings;
pub mod songs;

// Few pages live at once (history is capped), so boxing the big ones buys nothing.
#[expect(clippy::large_enum_variant, reason = "a handful of long-lived pages")]
pub enum Screen {
    Home(home::State),
    Albums(albums::State),
    Album(album::State),
    Artists(artists::State),
    Artist(artist::State),
    Songs(songs::State),
    /// Lists the app's playlists, kept fresh on the app itself.
    Playlists,
    Playlist(playlist::State),
    Search(search::State),
    Settings,
    RemoteArtist(remote_artist::State),
    Activity(activity::State),
}
