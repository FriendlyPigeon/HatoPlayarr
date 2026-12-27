//! An album that isn't in the library: laid out like a library album's page, with the songs
//! listed but not playable, and buttons to queue it for when it's ready or just request it.

use std::sync::Arc;
use std::time::Duration;

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Fill};
use music_core::{
    AcquisitionProvider, AlbumAcquisitionState, ArtistProfileProvider, Mbid, RemoteAlbum,
    RemoteTrack,
};

use crate::app::{Message, PageMessage};
use crate::format;
use crate::icons::{Icon, icon};
use crate::images::{self, ImageKey};
use crate::router::Page;
use crate::screens::album::{self, TRACK_ROW_HEIGHT};
use crate::screens::lidarr::{self, Ctx};
use crate::services::describe;
use crate::theme;
use crate::widgets::{self, page_scroll};

#[derive(Debug)]
pub struct State {
    /// As the card that opened the page had it, until the provider answers.
    pub album: Arc<RemoteAlbum>,
    /// The provider was asked about the album.
    pub looked_up: bool,
    pub songs: Songs,
}

#[derive(Debug, Default)]
pub enum Songs {
    /// Nowhere to get them from.
    #[default]
    Idle,
    Loading,
    /// Empty when nobody knows them.
    Loaded(Vec<RemoteTrack>),
    Failed(String),
}

impl State {
    pub fn new(album: Arc<RemoteAlbum>) -> Self {
        Self {
            album,
            looked_up: false,
            songs: Songs::Idle,
        }
    }

    pub fn songs(&self) -> &[RemoteTrack] {
        match &self.songs {
            Songs::Loaded(songs) => songs,
            _ => &[],
        }
    }

    /// Whether there are no songs and none on their way.
    pub fn wants_songs(&self) -> bool {
        match &self.songs {
            Songs::Idle => true,
            Songs::Loaded(songs) => songs.is_empty(),
            Songs::Loading | Songs::Failed(_) => false,
        }
    }

    /// The provider's answer about the album; `None` when it doesn't know it.
    pub fn found(&mut self, found: Option<RemoteAlbum>) {
        let known = &self.album;
        self.album = Arc::new(match found {
            Some(found) => RemoteAlbum {
                cover_url: found.cover_url.or_else(|| known.cover_url.clone()),
                artist_mbid: found.artist_mbid.or_else(|| known.artist_mbid.clone()),
                year: found.year.or(known.year),
                artist_name: if found.artist_name.is_empty() {
                    known.artist_name.clone()
                } else {
                    found.artist_name
                },
                ..found
            },
            None => RemoteAlbum {
                provider_id: None,
                state: AlbumAcquisitionState::NotTracked,
                monitored: false,
                ..RemoteAlbum::clone(known)
            },
        });
    }

    /// The songs were looked up. What was already listed outlives a failed or empty answer.
    pub fn songs_found(&mut self, result: Result<Vec<RemoteTrack>, String>) {
        let nothing_new = !matches!(&result, Ok(songs) if !songs.is_empty());
        if nothing_new && !self.songs().is_empty() {
            return;
        }
        self.songs = match result {
            Ok(songs) => Songs::Loaded(songs),
            Err(error) => Songs::Failed(error),
        };
    }
}

/// An album's songs: from the acquisition provider if it tracks the album, else from the
/// artist-profile provider.
pub async fn find_songs(
    album: &Mbid,
    acquisition: Option<Arc<dyn AcquisitionProvider>>,
    profiles: Option<Arc<dyn ArtistProfileProvider>>,
) -> Result<Vec<RemoteTrack>, String> {
    let sources = [
        acquisition.as_ref().map(|from| from.album_tracks(album)),
        profiles.as_ref().map(|from| from.album_tracks(album)),
    ];
    first_listed(sources.into_iter().flatten()).await
}

/// The first list with songs on it. Later sources are only asked when the ones before had none.
async fn first_listed(
    sources: impl IntoIterator<Item = impl Future<Output = music_core::Result<Vec<RemoteTrack>>>>,
) -> Result<Vec<RemoteTrack>, String> {
    let mut failed = None;
    for source in sources {
        match source.await {
            Ok(songs) if songs.is_empty() => {}
            Ok(songs) => return Ok(songs),
            Err(error) => {
                failed.get_or_insert(describe(&error));
            }
        }
    }
    failed.map_or(Ok(Vec::new()), Err)
}

/// `profiles_on`: whether an artist-profile provider (ListenBrainz) is turned on.
pub fn view<'a>(
    page: &'a Page,
    state: &'a State,
    ctx: &Ctx<'a>,
    web_url: Option<String>,
    profiles_on: bool,
) -> Element<'a, Message> {
    let album = &state.album;
    let kind = if album.release_type.is_empty() {
        "ALBUM".to_owned()
    } else {
        album.release_type.to_uppercase()
    };
    let cover_url = album
        .cover_url
        .as_deref()
        .or_else(|| ctx.waiting.cover_url(&album.mbid));
    let header = album::header(
        ctx.images,
        album::Header {
            kind,
            place: Some(widgets::Place::Missing),
            title: &album.title,
            cover: cover_url.map(|url| ImageKey::url(url, images::LARGE)),
            artists: widgets::artist_links(
                lidarr::album_credits(ctx, album),
                15.0,
                widgets::Ink::Bright,
            )
            .into(),
            facts: facts(album, state.songs()),
            status: Some(lidarr::long_status(ctx, album)),
            actions: actions(state, ctx, web_url),
        },
    );

    let songs: Element<'a, Message> = match &state.songs {
        Songs::Loaded(songs) if !songs.is_empty() => {
            album::track_list(songs, |song| song.disc, |_, song| song_row(song))
        }
        Songs::Loading => note("Loading the songs…".to_owned()),
        Songs::Failed(error) => column![
            note(format!("Couldn't load the songs: {error}")),
            widgets::pill_button(
                Icon::Refresh,
                "Try again",
                Some(Message::Page(page.id, PageMessage::Retry))
            ),
        ]
        .spacing(12)
        .into(),
        Songs::Idle | Songs::Loaded(_) if !profiles_on => note(
            "Turn on ListenBrainz in Settings to see the songs of albums that aren't in Lidarr."
                .to_owned(),
        ),
        Songs::Idle | Songs::Loaded(_) => {
            note("Neither Lidarr nor ListenBrainz lists the songs of this album.".to_owned())
        }
    };

    page_scroll(
        page.id,
        column![
            container(header).padding([24, 0]),
            songs,
            Space::new().height(24)
        ]
        .spacing(16),
    )
}

fn note<'a>(message: String) -> Element<'a, Message> {
    text(message).size(14).color(theme::MUTED).into()
}

fn actions<'a>(
    state: &'a State,
    ctx: &Ctx<'a>,
    web_url: Option<String>,
) -> Option<Element<'a, Message>> {
    let mut actions = row![].spacing(12).align_y(Alignment::Center);
    let mut any = false;
    if let Some([next, now, last]) = lidarr::ready_buttons(ctx, &state.album) {
        any = true;
        actions = actions
            .push(widgets::with_tip_below(
                button(icon(Icon::Play, 26.0))
                    .padding(14)
                    .style(theme::primary_round)
                    .on_press(now.message),
                now.tip,
            ))
            .push(widgets::with_tip_below(
                widgets::pill_button(Icon::PlayNext, "Play next", Some(next.message)),
                next.tip,
            ))
            .push(widgets::with_tip_below(
                widgets::pill_button(Icon::Add, "Add to queue", Some(last.message)),
                last.tip,
            ));
    }
    let asks = [
        lidarr::album_action(ctx, &state.album),
        lidarr::unwant_action(ctx, &state.album),
    ];
    for action in asks.into_iter().flatten() {
        any = true;
        actions = actions.push(widgets::pill_button(
            action.icon,
            action.label,
            action.message,
        ));
    }
    if let Some(url) = web_url {
        any = true;
        actions = actions.push(lidarr::open_button(url));
    }
    any.then(|| actions.wrap().vertical_spacing(8).into())
}

/// Year, number of songs and total length, as far as they're known.
fn facts(album: &RemoteAlbum, songs: &[RemoteTrack]) -> Vec<String> {
    let mut facts = Vec::new();
    if let Some(year) = album.year {
        facts.push(year.to_string());
    }
    let count = match songs.len() {
        0 => album.track_count.filter(|count| *count > 0),
        listed => u32::try_from(listed).ok(),
    };
    if let Some(count) = count {
        facts.push(format::count(count, "song", "songs"));
    }
    // A sum without all of them would be too short.
    let length: Option<Duration> = songs.iter().map(|song| song.duration).sum();
    if let Some(length) = length.filter(|length| !length.is_zero()) {
        facts.push(format::long(length));
    }
    facts
}

/// A song that can't be played: dimmed, unless its file is there already.
fn song_row(song: &RemoteTrack) -> Element<'_, Message> {
    let (title, rest): (Element<'_, Message>, _) = if song.has_file {
        (widgets::line(&song.title, 14.0), theme::MUTED)
    } else {
        (widgets::faint_line(&song.title, 14.0), theme::FAINT)
    };
    let number = song.track_number.as_deref().unwrap_or_default();
    container(
        row![
            container(text(number).size(14).color(rest))
                .width(36)
                .align_x(Alignment::Center),
            title,
            text(song.duration.map_or(String::new(), format::clock))
                .size(13)
                .color(rest),
        ]
        .spacing(12)
        .height(Fill)
        .align_y(Alignment::Center),
    )
    .height(TRACK_ROW_HEIGHT)
    .width(Fill)
    .padding([0, 8])
    .into()
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;

    use music_core::ProviderError;

    use super::*;

    fn album() -> RemoteAlbum {
        RemoteAlbum {
            provider_id: None,
            mbid: Mbid::new("rg"),
            title: "Album".into(),
            artist_name: "Band".into(),
            artist_mbid: Some(Mbid::new("band")),
            year: Some(2004),
            release_date: None,
            release_type: "album".into(),
            secondary_types: Vec::new(),
            cover_url: Some("card".into()),
            track_count: None,
            state: AlbumAcquisitionState::NotTracked,
            monitored: false,
            last_search: None,
        }
    }

    fn song(title: &str, seconds: Option<u64>) -> RemoteTrack {
        RemoteTrack {
            title: title.into(),
            disc: Some(1),
            track_number: None,
            duration: seconds.map(Duration::from_secs),
            has_file: false,
        }
    }

    type Answer = music_core::Result<Vec<RemoteTrack>>;

    fn answer(answer: Answer) -> Pin<Box<dyn Future<Output = Answer>>> {
        Box::pin(std::future::ready(answer))
    }

    #[tokio::test]
    async fn songs_come_from_the_first_source_that_has_them() {
        let offline = || answer(Err(ProviderError::Network("offline".into())));
        let empty = || answer(Ok(Vec::new()));
        let listed = |title| answer(Ok(vec![song(title, None)]));
        let unasked = Box::pin(async { panic!("asked without need") });

        let songs = first_listed([listed("Lidarr"), unasked]).await.unwrap();
        assert_eq!(songs[0].title, "Lidarr");
        for lidarr in [empty(), offline()] {
            let songs = first_listed([lidarr, listed("Other")]).await.unwrap();
            assert_eq!(songs[0].title, "Other");
        }
        assert_eq!(first_listed([empty(), empty()]).await, Ok(Vec::new()));
        // Nobody listed them, but one couldn't be asked: that's not "nobody knows".
        assert!(first_listed([offline(), empty()]).await.is_err());
        assert!(first_listed([empty(), offline()]).await.is_err());
    }

    #[test]
    fn facts_only_say_what_is_known() {
        let mut album = album();
        assert_eq!(facts(&album, &[]), ["2004"]);
        album.track_count = Some(9);
        assert_eq!(facts(&album, &[]), ["2004", "9 songs"]);
        let songs = [song("One", Some(100)), song("Two", Some(200))];
        assert_eq!(facts(&album, &songs), ["2004", "2 songs", "5 min"]);
        let songs = [song("One", Some(100)), song("Two", None)];
        assert_eq!(facts(&album, &songs), ["2004", "2 songs"]);
        album.year = None;
        album.track_count = Some(0);
        assert!(facts(&album, &[]).is_empty());
    }

    #[test]
    fn answers_add_to_what_the_card_knew() {
        let mut state = State::new(Arc::new(album()));
        state.found(Some(RemoteAlbum {
            provider_id: Some("7".into()),
            artist_name: String::new(),
            artist_mbid: None,
            year: None,
            cover_url: None,
            state: AlbumAcquisitionState::Missing { monitored: true },
            ..album()
        }));
        assert_eq!(state.album.artist_name, "Band");
        assert_eq!(state.album.artist_mbid, Some(Mbid::new("band")));
        assert_eq!(state.album.cover_url.as_deref(), Some("card"));
        assert_eq!(state.album.year, Some(2004));
        assert_eq!(state.album.provider_id.as_deref(), Some("7"));

        // It's gone from Lidarr.
        state.found(None);
        assert_eq!(state.album.title, "Album");
        assert_eq!(state.album.state, AlbumAcquisitionState::NotTracked);
    }

    #[test]
    fn a_failed_refresh_keeps_the_songs() {
        let mut state = State::new(Arc::new(album()));
        assert!(state.wants_songs());
        state.songs_found(Err("offline".into()));
        assert!(matches!(state.songs, Songs::Failed(_)));
        state.songs_found(Ok(Vec::new()));
        assert!(state.wants_songs(), "another source may be turned on");
        state.songs_found(Ok(vec![song("One", None)]));
        state.songs_found(Err("offline".into()));
        state.songs_found(Ok(Vec::new()));
        assert_eq!(state.songs().len(), 1);
        assert!(!state.wants_songs());
    }
}
