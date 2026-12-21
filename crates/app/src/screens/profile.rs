//! What both artist pages show from the artist-profile provider (ListenBrainz): who the artist
//! is, their genres and their pages elsewhere.

use iced::widget::{button, container, row, text};
use iced::{Alignment, Element};
use music_core::{ArtistLink, ArtistProfile, Mbid};

use crate::app::Message;
use crate::icons::{Icon, icon};
use crate::theme;

pub const GENRES_SHOWN: usize = 6;

/// The artist-profile provider's view of the artist.
#[derive(Debug, Default)]
pub enum Profile {
    #[default]
    Idle,
    Loading,
    /// `None` when the provider doesn't know the artist. Boxed: it's big, and pages hold it.
    Loaded(Option<Box<ArtistProfile>>),
    Failed(String),
}

impl Profile {
    pub fn get(&self) -> Option<&ArtistProfile> {
        match self {
            Profile::Loaded(profile) => profile.as_deref(),
            _ => None,
        }
    }

    /// Whether to ask for it: once, and again after a failure when `force`d.
    pub fn wanted(&self, force: bool) -> bool {
        match self {
            Profile::Idle => true,
            Profile::Failed(_) => force,
            Profile::Loading | Profile::Loaded(_) => false,
        }
    }
}

/// The artist's page on ListenBrainz.
pub fn listenbrainz_url(mbid: &Mbid) -> String {
    format!("https://listenbrainz.org/artist/{}/", mbid.as_str())
}

/// The artist's page on MusicBrainz.
pub fn musicbrainz_url(mbid: &Mbid) -> String {
    format!("https://musicbrainz.org/artist/{}", mbid.as_str())
}

/// The artist's pages elsewhere: the profile's own links (website, Bandcamp, ...), then
/// ListenBrainz and MusicBrainz, then Last.fm. Each site once.
pub fn links(
    profile: Option<&ArtistProfile>,
    mbid: Option<&Mbid>,
    lastfm: Option<&str>,
) -> Vec<ArtistLink> {
    let link = |label: &str, url: String| ArtistLink {
        label: label.to_owned(),
        url,
    };
    let candidates = profile
        .map(|profile| profile.links.clone())
        .unwrap_or_default()
        .into_iter()
        .chain(mbid.map(|mbid| link("ListenBrainz", listenbrainz_url(mbid))))
        .chain(mbid.map(|mbid| link("MusicBrainz", musicbrainz_url(mbid))))
        .chain(
            lastfm
                .filter(|url| !url.trim().is_empty())
                .map(|url| link("Last.fm", url.to_owned())),
        );
    let same_url = |a: &str, b: &str| a.trim_end_matches('/') == b.trim_end_matches('/');
    let mut links: Vec<ArtistLink> = Vec::new();
    for candidate in candidates {
        let known = links.iter().any(|link| {
            link.label.eq_ignore_ascii_case(&candidate.label) || same_url(&link.url, &candidate.url)
        });
        if !known {
            links.push(candidate);
        }
    }
    links
}

/// Links as a row of quiet buttons that open them.
pub fn links_row<'a>(links: Vec<ArtistLink>) -> Element<'a, Message> {
    row(links.into_iter().map(|link| {
        button(
            row![icon(Icon::Open, 14.0), text(link.label).size(13)]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .padding([4, 10])
        .style(theme::flat(false))
        .on_press(Message::OpenUrl(link.url))
        .into()
    }))
    .spacing(4)
    .wrap()
    .into()
}

/// The first few genres, as badges.
pub fn genre_badges<'a>(genres: &[String]) -> Element<'a, Message> {
    row(genres.iter().take(GENRES_SHOWN).map(|genre| {
        container(text(genre.clone()).size(12))
            .padding([3, 10])
            .style(theme::badge(theme::MUTED))
            .into()
    }))
    .spacing(6)
    .wrap()
    .into()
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

    #[test]
    fn links_come_in_order_and_once() {
        let labels = |links: Vec<ArtistLink>| -> Vec<String> {
            links.into_iter().map(|link| link.label).collect()
        };
        let mbid = Mbid::new("abc");
        let profile = ArtistProfile {
            links: vec![
                ArtistLink {
                    label: "Website".into(),
                    url: "https://band.example/".into(),
                },
                // MusicBrainz may list ListenBrainz itself.
                ArtistLink {
                    label: "ListenBrainz".into(),
                    url: "https://listenbrainz.org/artist/abc".into(),
                },
            ],
            ..ArtistProfile::default()
        };
        let lastfm = Some("https://www.last.fm/music/Band");
        assert_eq!(
            labels(links(Some(&profile), Some(&mbid), lastfm)),
            ["Website", "ListenBrainz", "MusicBrainz", "Last.fm"]
        );
        // The same site under its own name counts as known too.
        let homepage_is_lastfm = ArtistProfile {
            links: vec![ArtistLink {
                label: "last.fm".into(),
                url: "https://www.last.fm/music/Band/".into(),
            }],
            ..ArtistProfile::default()
        };
        assert_eq!(
            labels(links(Some(&homepage_is_lastfm), None, lastfm)),
            ["last.fm"]
        );
        assert!(links(None, None, Some("  ")).is_empty());
        assert_eq!(labels(links(None, None, lastfm)), ["Last.fm"]);
    }
}
