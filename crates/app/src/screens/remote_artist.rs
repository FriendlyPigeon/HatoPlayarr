//! An artist that isn't in the library: who they are (genres, origin, links and releases from
//! the artist-profile provider), "Add to Lidarr", their discography with request actions, and
//! similar artists. Either source alone is enough to show the page.

use discovery::group_by_release_type;
use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Fill};
use music_core::{ArtistProfile, Mbid, RemoteAlbum, RemoteArtist, SimilarArtist};

use crate::app::{Message, PageMessage};
use crate::icons::{Icon, icon};
use crate::images::{self, ImageKey};
use crate::router::{Page, PageId};
use crate::screens::lidarr::{self, Ctx, RemoteData, Section};
use crate::theme;
use crate::widgets::{self, page_scroll, portrait};

const PORTRAIT_SIZE: f32 = 180.0;
const OVERVIEW_PREVIEW_CHARS: usize = 480;
const GENRES_SHOWN: usize = 6;
/// Release groups shown before "Show more"; the rest (singles, live, compilations, ...) can run
/// into the hundreds.
const MAIN_GROUPS: [&str; 2] = ["Albums", "EPs"];

#[derive(Debug)]
pub struct State {
    pub mbid: Mbid,
    pub remote: Section,
    pub profile: Profile,
    pub similar: Option<Vec<SimilarArtist>>,
    pub overview_expanded: bool,
    pub all_releases: bool,
}

/// The artist-profile provider's view of the artist.
#[derive(Debug, Default)]
pub enum Profile {
    #[default]
    Idle,
    Loading,
    /// `None` when the provider doesn't know the artist.
    Loaded(Option<ArtistProfile>),
    Failed(String),
}

impl Profile {
    pub fn get(&self) -> Option<&ArtistProfile> {
        match self {
            Profile::Loaded(profile) => profile.as_ref(),
            _ => None,
        }
    }
}

impl State {
    pub fn new(mbid: Mbid) -> Self {
        Self {
            mbid,
            remote: Section::Idle,
            profile: Profile::Idle,
            similar: None,
            overview_expanded: false,
            all_releases: false,
        }
    }
}

/// The artist's page on ListenBrainz.
pub fn listenbrainz_url(mbid: &Mbid) -> String {
    format!("https://listenbrainz.org/artist/{}/", mbid.as_str())
}

/// `profiles_on`: whether an artist-profile provider (ListenBrainz) is turned on.
pub fn view<'a>(
    page: &'a Page,
    state: &'a State,
    ctx: &Ctx<'a>,
    web_url: Option<String>,
    profiles_on: bool,
) -> Element<'a, Message> {
    let id = page.id;
    let similar = state.similar.as_deref().and_then(|similar| {
        lidarr::similar_section(ctx, "Similar artists you don't have", similar, 12)
    });
    let lidarr_artist = state.remote.data().and_then(|data| data.artist.as_ref());
    let profile = state.profile.get();
    let name = lidarr_artist
        .map(|artist| artist.name.as_str())
        .or(profile.map(|profile| profile.name.as_str()))
        .filter(|name| !name.trim().is_empty());

    let Some(name) = name else {
        return unknown(id, state, ctx, profiles_on, similar);
    };

    let mut content = column![
        container(header(
            id,
            state,
            ctx,
            name,
            lidarr_artist,
            profile,
            web_url
        ))
        .padding([24, 0])
    ]
    .spacing(32);
    if let Some(about) = about(id, state, lidarr_artist, profile) {
        content = content.push(about);
    }
    content = content.push(discography(id, state, ctx, lidarr_artist, profiles_on));
    if let Some(similar) = similar {
        content = content.push(similar);
    }
    page_scroll(id, content.push(Space::new().height(24)).width(Fill))
}

/// Neither source has named the artist (yet).
fn unknown<'a>(
    id: PageId,
    state: &'a State,
    ctx: &Ctx<'a>,
    profiles_on: bool,
    similar: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let waiting_on_lidarr = matches!(state.remote, Section::Loading)
        || (ctx.connected && matches!(state.remote, Section::Idle));
    let waiting_on_profile = matches!(state.profile, Profile::Loading)
        || (profiles_on && matches!(state.profile, Profile::Idle));
    if waiting_on_lidarr || waiting_on_profile {
        return widgets::loading();
    }
    if let Section::Failed(error) = &state.remote {
        return widgets::failed(id, error);
    }
    if let Profile::Failed(error) = &state.profile {
        return widgets::failed(id, error);
    }
    let message = match (ctx.connected, profiles_on) {
        (true, true) => "Neither Lidarr nor ListenBrainz knows this artist.",
        (true, false) => "Lidarr doesn't know this artist.",
        (false, true) => {
            "ListenBrainz doesn't know this artist. Connect Lidarr in Settings to look them up \
             there."
        }
        (false, false) => {
            "Connect Lidarr or turn on ListenBrainz in Settings to see this artist's albums."
        }
    };
    let mut content = column![
        widgets::heading("Not in your library"),
        text(message).color(theme::MUTED),
    ]
    .spacing(12);
    if let Some(similar) = similar {
        content = content.push(Space::new().height(16)).push(similar);
    }
    page_scroll(id, content.width(Fill))
}

fn header<'a>(
    id: PageId,
    state: &'a State,
    ctx: &Ctx<'a>,
    name: &'a str,
    lidarr_artist: Option<&'a RemoteArtist>,
    profile: Option<&'a ArtistProfile>,
    web_url: Option<String>,
) -> Element<'a, Message> {
    let mut subtitle = vec!["Not in your library".to_owned()];
    if let Some(disambiguation) = lidarr_artist.and_then(|a| a.disambiguation.as_ref()) {
        subtitle.push(disambiguation.clone());
    }
    let mut details = column![
        text("ARTIST").size(12).color(theme::MUTED),
        text(name).size(38).font(widgets::bold()),
        text(subtitle.join("  ·  ")).size(15).color(theme::MUTED),
    ]
    .spacing(6);
    if let Some(profile) = profile {
        let facts = facts(profile);
        if !facts.is_empty() {
            details = details.push(text(facts).size(14).color(theme::MUTED));
        }
        if !profile.genres.is_empty() {
            details = details.push(
                row(profile.genres.iter().take(GENRES_SHOWN).map(|genre| {
                    container(text(genre).size(12))
                        .padding([3, 10])
                        .style(theme::badge(theme::MUTED))
                        .into()
                }))
                .spacing(6)
                .wrap(),
            );
        }
    }
    details =
        details
            .push(Space::new().height(8))
            .push(actions(id, state, ctx, lidarr_artist, web_url));

    row![
        portrait(
            ctx.images,
            lidarr_artist
                .and_then(|artist| artist.image_url.as_deref())
                .map(|url| ImageKey::url(url, images::LARGE)),
            PORTRAIT_SIZE
        ),
        details,
    ]
    .spacing(28)
    .align_y(Alignment::Center)
    .into()
}

fn actions<'a>(
    id: PageId,
    state: &'a State,
    ctx: &Ctx<'a>,
    lidarr_artist: Option<&'a RemoteArtist>,
    web_url: Option<String>,
) -> Element<'a, Message> {
    let mut actions = row![].spacing(12).align_y(Alignment::Center);
    match (lidarr_artist, &state.remote) {
        (Some(artist), _) if artist.tracked.is_none() => {
            actions = actions.push(lidarr::add_artist_button(ctx, &artist.mbid, &artist.name));
        }
        (Some(_), _) => {
            if let Some(url) = web_url {
                actions = actions.push(widgets::pill_button(
                    Icon::Open,
                    "Open in Lidarr",
                    Some(Message::OpenUrl(url)),
                ));
            }
        }
        (None, Section::Loading) => {
            actions = actions.push(text("Checking Lidarr…").size(13).color(theme::MUTED));
        }
        _ => {}
    }
    actions = actions.push(widgets::pill_button(
        Icon::Open,
        "ListenBrainz",
        Some(Message::OpenUrl(listenbrainz_url(&state.mbid))),
    ));
    if let Section::Failed(error) = &state.remote {
        actions = actions.push(
            text(format!("Couldn't reach Lidarr: {error}"))
                .size(13)
                .color(theme::MUTED),
        );
        actions = actions.push(
            button(text("Retry").size(13))
                .padding([4, 10])
                .style(theme::flat(false))
                .on_press(Message::Page(id, PageMessage::Retry)),
        );
    }
    actions.wrap().into()
}

/// Lidarr's biography and the profile's links.
fn about<'a>(
    id: PageId,
    state: &'a State,
    lidarr_artist: Option<&'a RemoteArtist>,
    profile: Option<&'a ArtistProfile>,
) -> Option<Element<'a, Message>> {
    let overview = lidarr_artist
        .and_then(|artist| artist.overview.as_deref())
        .filter(|overview| !overview.trim().is_empty());
    let links = profile
        .map(|profile| profile.links.as_slice())
        .unwrap_or_default();
    if overview.is_none() && links.is_empty() {
        return None;
    }
    let mut about = column![widgets::section_title("About")]
        .spacing(10)
        .max_width(860);
    if let Some(overview) = overview {
        let long = overview.chars().count() > OVERVIEW_PREVIEW_CHARS;
        let shown: String = if long && !state.overview_expanded {
            let cut: String = overview.chars().take(OVERVIEW_PREVIEW_CHARS).collect();
            format!("{}…", cut.trim_end())
        } else {
            overview.to_owned()
        };
        about = about.push(text(shown).size(14).color(theme::MUTED));
        if long {
            about = about.push(
                button(
                    text(if state.overview_expanded {
                        "Show less"
                    } else {
                        "Read more"
                    })
                    .size(13),
                )
                .padding(0)
                .style(theme::link)
                .on_press(Message::Page(id, PageMessage::ToggleBio)),
            );
        }
    }
    if !links.is_empty() {
        about = about.push(
            row(links.iter().map(|link| {
                button(
                    row![icon(Icon::Open, 14.0), text(&link.label).size(13)]
                        .spacing(6)
                        .align_y(Alignment::Center),
                )
                .padding([4, 10])
                .style(theme::flat(false))
                .on_press(Message::OpenUrl(link.url.clone()))
                .into()
            }))
            .spacing(4)
            .wrap(),
        );
    }
    Some(about.into())
}

fn discography<'a>(
    id: PageId,
    state: &'a State,
    ctx: &Ctx<'a>,
    lidarr_artist: Option<&'a RemoteArtist>,
    profiles_on: bool,
) -> Element<'a, Message> {
    // Lidarr's own discography, with wanted/downloading states, once it tracks the artist.
    if lidarr_artist.is_some_and(|artist| artist.tracked.is_some()) {
        let discography = state
            .remote
            .data()
            .map(|data: &RemoteData| data.discography.as_slice())
            .unwrap_or_default();
        let albums: Element<'a, Message> = if discography.is_empty() {
            note("Lidarr is still fetching this artist's albums…")
        } else {
            lidarr::album_groups(ctx, discography)
        };
        return column![
            row![
                widgets::section_title("Discography"),
                Space::new().width(Fill),
                button(
                    row![icon(Icon::Refresh, 14.0), text("Refresh").size(13)]
                        .spacing(6)
                        .align_y(Alignment::Center)
                )
                .padding([4, 10])
                .style(theme::flat(false))
                .on_press(Message::Page(id, PageMessage::Retry)),
            ]
            .align_y(Alignment::Center),
            albums
        ]
        .spacing(14)
        .into();
    }

    // Otherwise, every release the profile provider knows. Requests need Lidarr to know the
    // artist; it adds them with nothing else wanted.
    let lidarr_knows = lidarr_artist.is_some();
    let ctx = Ctx {
        connected: ctx.connected && lidarr_knows,
        ..*ctx
    };
    let mut section = column![widgets::section_title("Discography")].spacing(14);
    let releases = match &state.profile {
        Profile::Idle if !profiles_on => {
            return section
                .push(note(
                    "Turn on ListenBrainz in Settings to see this artist's genres and releases.",
                ))
                .into();
        }
        Profile::Idle | Profile::Loading => {
            return section
                .push(note("Loading releases from ListenBrainz…"))
                .into();
        }
        Profile::Failed(error) => {
            return section
                .push(note(format!(
                    "Couldn't load releases from ListenBrainz: {error}"
                )))
                .into();
        }
        Profile::Loaded(None) => {
            return section
                .push(note("ListenBrainz doesn't know this artist."))
                .into();
        }
        Profile::Loaded(Some(profile)) if profile.releases.is_empty() => {
            return section
                .push(note("ListenBrainz lists no releases for this artist."))
                .into();
        }
        Profile::Loaded(Some(profile)) => &profile.releases,
    };
    let caption = if !ctx.connected && lidarr_knows {
        "From ListenBrainz."
    } else if ctx.connected {
        "From ListenBrainz. Requesting an album gets just that one: Lidarr adds the artist with \
         nothing else wanted."
    } else if matches!(state.remote, Section::Loaded(_)) {
        "From ListenBrainz. Lidarr doesn't know this artist, so albums can't be requested."
    } else {
        "From ListenBrainz. Connect Lidarr in Settings to request albums."
    };
    section = section.push(text(caption).size(13).color(theme::MUTED));

    let (main, rest) = split_releases(releases);
    section = section.push(lidarr::labelled_groups(&ctx, main));
    if !rest.is_empty() {
        let hidden: usize = rest.iter().map(|(_, group)| group.len()).sum();
        let labels: Vec<&str> = rest.iter().map(|(label, _)| *label).collect();
        let label = if state.all_releases {
            "Show fewer releases".to_owned()
        } else {
            format!("Show {hidden} more: {}", labels.join(" · "))
        };
        if state.all_releases {
            section = section.push(lidarr::labelled_groups(&ctx, rest));
        }
        section = section.push(
            button(text(label).size(13))
                .padding([6, 14])
                .style(theme::pill)
                .on_press(Message::Page(id, PageMessage::ToggleReleases)),
        );
    }
    section.into()
}

type Groups<'a> = Vec<(&'static str, Vec<&'a RemoteAlbum>)>;

/// Albums and EPs first; everything else behind "Show more". Shows everything when there are no
/// albums or EPs.
fn split_releases(releases: &[RemoteAlbum]) -> (Groups<'_>, Groups<'_>) {
    let (main, rest): (Groups<'_>, Groups<'_>) = group_by_release_type(releases)
        .into_iter()
        .partition(|(label, _)| MAIN_GROUPS.contains(label));
    if main.is_empty() {
        (rest, Vec::new())
    } else {
        (main, rest)
    }
}

fn note<'a>(message: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    text(message).size(13).color(theme::MUTED).into()
}

/// "Group · Finland · since 2004 · 1.2K listeners".
pub fn facts(profile: &ArtistProfile) -> String {
    let person = profile.kind.as_deref() == Some("Person");
    let mut parts: Vec<String> = Vec::new();
    if let Some(kind) = &profile.kind {
        parts.push(if person {
            "Solo artist".to_owned()
        } else {
            kind.clone()
        });
    }
    if let Some(area) = &profile.area {
        parts.push(area.clone());
    }
    match (profile.begin_year, profile.end_year) {
        (Some(begin), Some(end)) => parts.push(format!("{begin}–{end}")),
        (Some(begin), None) if person => parts.push(format!("born {begin}")),
        (Some(begin), None) => parts.push(format!("since {begin}")),
        (None, Some(end)) => parts.push(format!("until {end}")),
        (None, None) => {}
    }
    if let Some(listeners) = profile.listeners {
        let noun = if listeners == 1 {
            "listener"
        } else {
            "listeners"
        };
        parts.push(format!("{} {noun}", compact(listeners)));
    }
    parts.join("  ·  ")
}

/// 999, 1.2K, 461K, 1.2M, 34M.
fn compact(n: u64) -> String {
    let scaled = |value: u64, unit: u64, suffix: &str| {
        if value < unit * 10 {
            let tenths = value * 10 / unit;
            match tenths % 10 {
                0 => format!("{}{suffix}", tenths / 10),
                rest => format!("{}.{rest}{suffix}", tenths / 10),
            }
        } else {
            format!("{}{suffix}", value / unit)
        }
    };
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => scaled(n, 1_000, "K"),
        _ => scaled(n, 1_000_000, "M"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_read_compactly() {
        let shown: Vec<String> = [
            0, 999, 1_000, 1_250, 9_999, 10_400, 461_120, 1_200_000, 34_000_000,
        ]
        .into_iter()
        .map(compact)
        .collect();
        assert_eq!(
            shown,
            [
                "0", "999", "1K", "1.2K", "9.9K", "10K", "461K", "1.2M", "34M"
            ]
        );
    }

    #[test]
    fn facts_describe_who_and_when() {
        let group = ArtistProfile {
            kind: Some("Group".into()),
            area: Some("Finland".into()),
            begin_year: Some(2004),
            listeners: Some(1_250),
            ..ArtistProfile::default()
        };
        assert_eq!(
            facts(&group),
            "Group  ·  Finland  ·  since 2004  ·  1.2K listeners"
        );
        let person = ArtistProfile {
            kind: Some("Person".into()),
            begin_year: Some(1970),
            end_year: Some(2016),
            ..ArtistProfile::default()
        };
        assert_eq!(facts(&person), "Solo artist  ·  1970–2016");
        let born = ArtistProfile {
            kind: Some("Person".into()),
            begin_year: Some(1990),
            listeners: Some(1),
            ..ArtistProfile::default()
        };
        assert_eq!(facts(&born), "Solo artist  ·  born 1990  ·  1 listener");
        assert_eq!(facts(&ArtistProfile::default()), "");
    }

    fn release(title: &str, kind: &str, secondary: &[&str]) -> RemoteAlbum {
        RemoteAlbum {
            provider_id: None,
            mbid: Mbid::new(title),
            title: title.into(),
            artist_name: String::new(),
            artist_mbid: None,
            year: None,
            release_type: kind.into(),
            secondary_types: secondary.iter().map(|s| (*s).to_owned()).collect(),
            cover_url: None,
            track_count: None,
            state: music_core::AlbumAcquisitionState::NotTracked,
            searched: false,
        }
    }

    #[test]
    fn albums_and_eps_come_first() {
        let releases = [
            release("Single", "single", &[]),
            release("Album", "album", &[]),
            release("Live", "album", &["live"]),
            release("EP", "ep", &[]),
        ];
        let (main, rest) = split_releases(&releases);
        let labels = |groups: &Groups<'_>| groups.iter().map(|(l, _)| *l).collect::<Vec<_>>();
        assert_eq!(labels(&main), ["Albums", "EPs"]);
        assert_eq!(labels(&rest), ["Singles", "Live"]);

        // With no albums or EPs, nothing is hidden.
        let singles = [release("Single", "single", &[])];
        let (main, rest) = split_releases(&singles);
        assert_eq!(labels(&main), ["Singles"]);
        assert!(rest.is_empty());
    }
}
