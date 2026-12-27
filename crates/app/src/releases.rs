//! "Choose a release": what Lidarr's indexers have for an album, to pick one by hand.

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Fill};
use music_core::{Mbid, Release, ReleaseSource};

use crate::app::Message;
use crate::format;
use crate::icons::{Icon, icon};
use crate::theme;
use crate::widgets;

/// How many to list. Indexers can have hundreds for a popular album, the good ones first.
const MOST: usize = 100;

#[derive(Debug, Clone)]
pub enum Event {
    /// Open the window for an album.
    Open {
        album: Mbid,
        title: String,
    },
    /// Ask the indexers again.
    Again,
    Found(u64, Result<Vec<Release>, String>),
    /// Download the release with this ID.
    Pick(String),
    Picked {
        album: Mbid,
        title: String,
        result: Result<(), String>,
    },
}

/// The open window.
#[derive(Debug)]
pub struct Window {
    pub album: Mbid,
    pub title: String,
    /// The latest search, so that an older one's answer is ignored.
    search: u64,
    /// `None` while searching. Those Lidarr would pick itself come first.
    found: Option<Result<Vec<Release>, String>>,
    /// The release that's on its way to the download client.
    picked: Option<String>,
    /// Why that didn't work.
    error: Option<String>,
}

impl Window {
    pub fn new(album: Mbid, title: String) -> Self {
        Self {
            album,
            title,
            search: 0,
            found: None,
            picked: None,
            error: None,
        }
    }

    /// Start a search; `search` tells it apart from others, also from other windows'.
    pub fn searching(&mut self, search: u64) {
        self.search = search;
        self.found = None;
        self.error = None;
    }

    pub fn found(&mut self, search: u64, result: Result<Vec<Release>, String>) {
        if search == self.search {
            self.found = Some(result.map(|mut releases| {
                releases.sort_by_key(|release| !release.rejections.is_empty());
                releases
            }));
        }
    }

    /// Whether to go ahead with a release: only one at a time.
    pub fn pick(&mut self, release: &str) -> bool {
        if self.picked.is_some() {
            return false;
        }
        self.picked = Some(release.to_owned());
        self.error = None;
        true
    }

    pub fn failed(&mut self, error: String) {
        self.picked = None;
        self.error = Some(error);
    }
}

fn send(event: Event) -> Message {
    Message::Releases(event)
}

/// The window's content, under its title.
pub fn view(window: &Window) -> Element<'_, Message> {
    let releases = match &window.found {
        None => {
            return note("Lidarr is asking its indexers what they have. This can take a minute.");
        }
        Some(Err(error)) => {
            return column![
                text(format!("Couldn't search: {error}"))
                    .size(14)
                    .color(theme::DANGER),
                again("Try again"),
            ]
            .spacing(16)
            .into();
        }
        Some(Ok(releases)) if releases.is_empty() => {
            return column![
                note("The indexers don't have this album right now."),
                again("Search again"),
            ]
            .spacing(16)
            .into();
        }
        Some(Ok(releases)) => releases,
    };

    let mut list = column![].spacing(8);
    let mut accepted = None;
    for release in releases.iter().take(MOST) {
        let good = release.rejections.is_empty();
        if accepted != Some(good) {
            list =
                list.push(
                    container(note(if good {
                        "Lidarr would pick from these"
                    } else {
                        "Lidarr would skip these"
                    }))
                    .padding(iced::Padding::ZERO.top(if accepted.is_some() { 8 } else { 0 })),
                );
            accepted = Some(good);
        }
        list = list.push(entry(release, window.picked.as_deref()));
    }
    if releases.len() > MOST {
        let more = releases.len() - MOST;
        list = list.push(note(format!("{more} more are listed in Lidarr itself.")));
    }
    list.into()
}

/// What stays in view above the list.
pub fn status(window: &Window) -> Option<Element<'_, Message>> {
    let error = window.error.as_ref()?;
    Some(
        row![
            text(format!("Couldn't download it: {error}"))
                .size(13)
                .color(theme::DANGER)
                .width(Fill),
            again("Search again"),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .into(),
    )
}

fn note<'a>(content: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    text(content).size(13).color(theme::MUTED).into()
}

fn again<'a>(label: &'a str) -> Element<'a, Message> {
    widgets::pill_button(Icon::Refresh, label, Some(send(Event::Again)))
}

fn entry<'a>(release: &'a Release, picked: Option<&str>) -> Element<'a, Message> {
    let mut about = column![
        // Unbroken names, with dots or underscores for spaces, have to wrap somewhere.
        text(&release.title)
            .size(14)
            .wrapping(text::Wrapping::WordOrGlyph),
        note(details(release)),
    ]
    .spacing(3)
    .width(Fill);
    if !release.rejections.is_empty() {
        about = about.push(
            text(release.rejections.join("  ·  "))
                .size(12)
                .color(theme::WARNING),
        );
    }
    let this = picked == Some(release.id.as_str());
    let download = button(
        row![
            icon(Icon::Download, 16.0),
            text(if this { "Starting…" } else { "Download" }).size(13)
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([7, 12])
    .style(theme::pill)
    .on_press_maybe(
        picked
            .is_none()
            .then(|| send(Event::Pick(release.id.clone()))),
    );
    container(
        row![about, Space::new().width(4), download]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .padding(12)
    .width(Fill)
    .style(theme::card)
    .into()
}

/// "FLAC  ·  412 MB  ·  14 seeders  ·  3 days old  ·  Tracker", as far as it's known.
fn details(release: &Release) -> String {
    let source = match (release.source, release.seeders) {
        (Some(ReleaseSource::Torrent), Some(seeders)) => {
            Some(format::count(seeders, "seeder", "seeders"))
        }
        (Some(ReleaseSource::Torrent), None) => Some("Torrent".to_owned()),
        (Some(ReleaseSource::Usenet), _) => Some("Usenet".to_owned()),
        (None, _) => None,
    };
    let age = release.age_days.map(|days| match days {
        0 => "New today".to_owned(),
        days if days < 365 => format!("{} old", format::count(days, "day", "days")),
        days => format!("{} old", format::count(days / 365, "year", "years")),
    });
    let details = [
        release.quality.clone(),
        release.size.map(format::size),
        source,
        age,
        release.indexer.clone(),
    ];
    let known: Vec<String> = details.into_iter().flatten().collect();
    known.join("  ·  ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(id: &str, rejections: &[&str]) -> Release {
        Release {
            id: id.into(),
            title: format!("Band - Album {id}"),
            indexer: Some("Tracker".into()),
            source: Some(ReleaseSource::Torrent),
            quality: Some("FLAC".into()),
            size: Some(412_000_000),
            age_days: Some(400),
            seeders: Some(1),
            rejections: rejections.iter().map(|&reason| reason.into()).collect(),
        }
    }

    #[test]
    fn what_lidarr_would_pick_comes_first() {
        let mut window = Window::new(Mbid::new("rg"), "Album".into());
        window.searching(1);
        window.searching(2);
        window.found(1, Ok(Vec::new()));
        assert!(window.found.is_none(), "an older search's answer");
        let found = ["a", "b", "c", "d"].map(|id| match id {
            "a" | "c" => release(id, &["Not wanted"]),
            _ => release(id, &[]),
        });
        window.found(2, Ok(found.to_vec()));
        let Some(Ok(releases)) = &window.found else {
            panic!("nothing found");
        };
        let ids: Vec<_> = releases.iter().map(|release| release.id.as_str()).collect();
        assert_eq!(ids, ["b", "d", "a", "c"]);
    }

    #[test]
    fn one_release_is_picked_at_a_time() {
        let mut window = Window::new(Mbid::new("rg"), "Album".into());
        assert!(window.pick("a"));
        assert!(!window.pick("a"));
        assert!(!window.pick("b"));
        window.failed("offline".into());
        assert_eq!(window.error.as_deref(), Some("offline"));
        assert!(window.pick("b"));
        assert_eq!(window.error, None);
    }

    #[test]
    fn details_are_what_is_known() {
        let full = release("a", &[]);
        assert_eq!(
            details(&full),
            "FLAC  ·  412 MB  ·  1 seeder  ·  1 year old  ·  Tracker"
        );
        let bare = Release {
            indexer: None,
            source: Some(ReleaseSource::Usenet),
            quality: None,
            size: None,
            age_days: Some(0),
            seeders: None,
            ..full
        };
        assert_eq!(details(&bare), "Usenet  ·  New today");
    }
}
