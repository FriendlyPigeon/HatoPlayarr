//! "Choose a release": what Lidarr's indexers have for an album, to pick one by hand. A table
//! with the columns of Lidarr's own "interactive search".

use std::cmp::Ordering;

use iced::widget::{Space, button, column, container, responsive, row, scrollable, text};
use iced::{Alignment, Element, Fill, Length, Shrink};
use music_core::{Mbid, Release, ReleaseSource};

use crate::app::Message;
use crate::format;
use crate::icons::{Icon, tinted};
use crate::theme;
use crate::widgets;

/// How many to list at first, and to add with "Show more".
const PAGE: usize = 100;
/// The list's scrollable, to go back to its top.
pub const SCROLL: &str = "releases";
/// Narrower tables take two lines for each release.
const STACKED_BELOW: f32 = 860.0;
const COLUMN_GAP: f32 = 10.0;
const SCROLLBAR_ROOM: f32 = 14.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Source,
    Age,
    Title,
    Indexer,
    Size,
    Peers,
    Quality,
    /// How the release does with the user's custom formats.
    Score,
    /// Why Lidarr would skip it.
    Rejections,
    /// The button; sorts by how much Lidarr likes a release.
    Download,
}

impl Column {
    const ALL: [Column; 10] = [
        Column::Source,
        Column::Age,
        Column::Title,
        Column::Indexer,
        Column::Size,
        Column::Peers,
        Column::Quality,
        Column::Score,
        Column::Rejections,
        Column::Download,
    ];

    /// Its name, or a symbol and what sorting by it does.
    fn label(self) -> Result<&'static str, (Icon, &'static str)> {
        Ok(match self {
            Column::Source => "Source",
            Column::Age => "Age",
            Column::Title => "Title",
            Column::Indexer => "Indexer",
            Column::Size => "Size",
            Column::Peers => "Peers",
            Column::Quality => "Quality",
            Column::Score => "Score",
            Column::Rejections => return Err((Icon::Warning, "What Lidarr would pick first")),
            Column::Download => return Err((Icon::Download, "In Lidarr's order")),
        })
    }

    /// Whether the first click puts the highest on top.
    fn starts_descending(self) -> bool {
        matches!(
            self,
            Column::Size | Column::Peers | Column::Quality | Column::Score
        )
    }

    fn sorts_both_ways(self) -> bool {
        !matches!(self, Column::Rejections | Column::Download)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sort {
    column: Column,
    descending: bool,
}

impl Sort {
    fn compare(self, a: &Release, b: &Release) -> Ordering {
        let source = |release: &Release| release.source.map(source_name);
        let indexer = |release: &Release| release.indexer.as_ref().map(|name| name.to_lowercase());
        let peers = |release: &Release| Some((release.seeders?, release.leechers.unwrap_or(0)));
        match self.column {
            Column::Source => self.known(source(a), source(b)),
            Column::Age => self.known(a.age, b.age),
            Column::Title => self.known(Some(a.title.to_lowercase()), Some(b.title.to_lowercase())),
            Column::Indexer => self.known(indexer(a), indexer(b)),
            Column::Size => self.known(a.size, b.size),
            Column::Peers => self.known(peers(a), peers(b)),
            Column::Quality => self.known(a.quality_rank, b.quality_rank),
            Column::Score => self.known(Some(a.score), Some(b.score)),
            Column::Rejections => (!a.rejections.is_empty()).cmp(&!b.rejections.is_empty()),
            Column::Download => Ordering::Equal,
        }
    }

    /// What isn't known goes last either way.
    fn known<T: Ord>(self, a: Option<T>, b: Option<T>) -> Ordering {
        match (a, b) {
            (Some(a), Some(b)) if self.descending => b.cmp(&a),
            (Some(a), Some(b)) => a.cmp(&b),
            (a, b) => b.is_some().cmp(&a.is_some()),
        }
    }
}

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
    /// Sort by a column, or the other way around if it already is.
    Sort(Column),
    /// List more of them.
    More,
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
    /// `None` while searching. In Lidarr's order, the one it likes best first.
    found: Option<Result<Vec<Release>, String>>,
    sort: Sort,
    /// Where in `found` the sorted releases are.
    order: Vec<usize>,
    /// How many of them are listed.
    shown: usize,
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
            sort: Sort {
                column: Column::Rejections,
                descending: false,
            },
            order: Vec::new(),
            shown: PAGE,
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
            self.found = Some(result);
            self.shown = PAGE;
            self.put_in_order();
        }
    }

    pub fn sort_by(&mut self, column: Column) {
        self.sort = Sort {
            column,
            descending: if self.sort.column == column && column.sorts_both_ways() {
                !self.sort.descending
            } else {
                column.starts_descending()
            },
        };
        self.put_in_order();
    }

    fn put_in_order(&mut self) {
        let releases = match &self.found {
            Some(Ok(releases)) => releases.as_slice(),
            _ => &[],
        };
        self.order = (0..releases.len()).collect();
        // Equals stay in Lidarr's order.
        self.order
            .sort_by(|&a, &b| self.sort.compare(&releases[a], &releases[b]));
    }

    pub fn show_more(&mut self) {
        self.shown += PAGE;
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
    column![
        status(window),
        responsive(|size| table(window, releases, size.width)).height(Shrink),
    ]
    .spacing(12)
    .into()
}

/// What's happening with the release that was picked.
fn status(window: &Window) -> Option<Element<'_, Message>> {
    if window.picked.is_some() {
        return Some(note("Lidarr is starting the download…"));
    }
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

/// How the table's columns share its width.
#[derive(Debug, Clone, Copy)]
struct Arrangement {
    /// Title and indexer on a line of their own above the other columns, when there's no room next
    /// to them.
    stacked: bool,
    /// Custom format scores are left out when nobody set any up.
    score: bool,
}

impl Arrangement {
    fn width(self, column: Column) -> Length {
        match column {
            Column::Title => Fill,
            Column::Quality if self.stacked => Fill,
            Column::Indexer => 130.0.into(),
            Column::Source => 60.0.into(),
            Column::Age => 70.0.into(),
            Column::Size | Column::Peers => 64.0.into(),
            Column::Quality => 100.0.into(),
            Column::Score => 52.0.into(),
            Column::Rejections => 28.0.into(),
            Column::Download => 30.0.into(),
        }
    }

    /// The table's header, or one of its rows.
    fn line<'a>(self, cell: impl Fn(Column) -> Element<'a, Message>) -> Element<'a, Message> {
        let (above, below): (Vec<Column>, Vec<Column>) = Column::ALL
            .into_iter()
            .filter(|column| self.score || *column != Column::Score)
            .partition(|column| self.stacked && matches!(column, Column::Title | Column::Indexer));
        let cells = |columns: Vec<Column>| {
            let cells = columns
                .into_iter()
                .map(|column| container(cell(column)).width(self.width(column)).into());
            row(cells).spacing(COLUMN_GAP).align_y(Alignment::Center)
        };
        column![(!above.is_empty()).then(|| cells(above)), cells(below)]
            .spacing(2)
            // Keeps clear of the scrollbar, in the header too so that they line up.
            .padding(iced::Padding::from([6, 0]).right(SCROLLBAR_ROOM))
            .into()
    }
}

fn table<'a>(window: &'a Window, releases: &'a [Release], width: f32) -> Element<'a, Message> {
    let arrangement = Arrangement {
        stacked: width < STACKED_BELOW,
        score: releases.iter().any(|release| release.score != 0),
    };
    let mut rows = column![];
    for release in window.order.iter().take(window.shown) {
        let Some(release) = releases.get(*release) else {
            continue;
        };
        let line = arrangement.line(|column| cell(column, release, window.picked.as_deref()));
        rows = rows.push(separator()).push(line);
    }
    let more = window.order.len().saturating_sub(window.shown);
    if more > 0 {
        rows = rows.push(separator()).push(
            row![
                widgets::pill_button(Icon::Unfolded, "Show more", Some(send(Event::More))),
                note(format!("{more} not shown")),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .padding([12, 0]),
        );
    }
    column![
        arrangement.line(|column| heading(column, window.sort)),
        scrollable(rows).id(SCROLL).style(theme::scrollbar),
    ]
    .into()
}

fn separator<'a>() -> Element<'a, Message> {
    container(Space::new())
        .width(Fill)
        .height(1)
        .style(theme::separator)
        .into()
}

/// A column's name, to sort by it.
fn heading<'a>(column: Column, sort: Sort) -> Element<'a, Message> {
    let sorted = sort.column == column;
    let color = sorted.then_some(theme::ACCENT);
    let content: Element<'_, Message> = match column.label() {
        Ok(label) => {
            let arrow = sorted.then(|| {
                let arrow = if sort.descending {
                    Icon::Descending
                } else {
                    Icon::Ascending
                };
                tinted(arrow, 16.0, color)
            });
            row![text(label).size(12)]
                .push(arrow)
                .align_y(Alignment::Center)
                .into()
        }
        Err((symbol, _)) => tinted(symbol, 16.0, Some(color.unwrap_or(theme::MUTED))).into(),
    };
    let heading = button(content)
        // As far in as the buttons below it.
        .padding([4, if column == Column::Download { 7 } else { 0 }])
        .style(if sorted {
            theme::accent_link
        } else {
            theme::muted_link
        })
        .on_press(send(Event::Sort(column)));
    match column.label() {
        Ok(_) => heading.into(),
        Err((_, tip)) => widgets::with_tip(heading, tip),
    }
}

fn cell<'a>(column: Column, release: &'a Release, picked: Option<&str>) -> Element<'a, Message> {
    let known = |value: Option<String>| -> Element<'a, Message> {
        widgets::muted_line(value.unwrap_or_default(), 13.0)
    };
    match column {
        Column::Source => known(release.source.map(|source| source_name(source).to_owned())),
        Column::Age => known(release.age.map(format::age)),
        // Unbroken names, with dots or underscores for spaces, have to wrap somewhere.
        Column::Title => text(&release.title)
            .size(13)
            .wrapping(text::Wrapping::WordOrGlyph)
            .into(),
        Column::Indexer => known(release.indexer.clone()),
        Column::Size => known(release.size.map(format::size)),
        Column::Peers => match (release.source, release.seeders) {
            (Some(ReleaseSource::Usenet), _) | (_, None) => known(None),
            (_, Some(seeders)) => {
                let leechers = release
                    .leechers
                    .map_or("–".to_owned(), |leechers| leechers.to_string());
                let color = match seeders {
                    0 => theme::DANGER,
                    1..=10 => theme::WARNING,
                    _ => theme::MUTED,
                };
                text(format!("{seeders} / {leechers}"))
                    .size(13)
                    .color(color)
                    .wrapping(text::Wrapping::None)
                    .into()
            }
        },
        Column::Quality => known(release.quality.clone()),
        Column::Score => known(Some(match release.score {
            0 => String::new(),
            score => format!("{score:+}"),
        })),
        Column::Rejections if release.rejections.is_empty() => Space::new().into(),
        Column::Rejections => widgets::with_reasons(
            tinted(Icon::Warning, 16.0, Some(theme::WARNING)),
            "Lidarr would skip this",
            &release.rejections,
        ),
        Column::Download if picked == Some(release.id.as_str()) => {
            container(tinted(Icon::Download, 18.0, Some(theme::ACCENT)))
                .padding(6)
                .into()
        }
        Column::Download => widgets::icon_tip(
            Icon::Download,
            18.0,
            "Download",
            picked
                .is_none()
                .then(|| send(Event::Pick(release.id.clone()))),
        ),
    }
}

fn source_name(source: ReleaseSource) -> &'static str {
    match source {
        ReleaseSource::Torrent => "Torrent",
        ReleaseSource::Usenet => "Usenet",
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn release(id: &str) -> Release {
        Release {
            id: id.into(),
            title: format!("Band - Album {id}"),
            indexer: Some("Tracker".into()),
            source: Some(ReleaseSource::Torrent),
            quality: Some("FLAC".into()),
            quality_rank: Some(100),
            score: 0,
            size: Some(412_000_000),
            age: Some(Duration::from_secs(3600)),
            seeders: Some(1),
            leechers: None,
            rejections: Vec::new(),
        }
    }

    fn window(releases: Vec<Release>) -> Window {
        let mut window = Window::new(Mbid::new("rg"), "Album".into());
        window.searching(1);
        window.found(1, Ok(releases));
        window
    }

    fn listed(window: &Window) -> String {
        let Some(Ok(releases)) = &window.found else {
            panic!("nothing found");
        };
        window
            .order
            .iter()
            .map(|&i| releases[i].id.as_str())
            .collect()
    }

    #[test]
    fn what_lidarr_would_pick_comes_first() {
        let mut window = Window::new(Mbid::new("rg"), "Album".into());
        window.searching(1);
        window.searching(2);
        window.found(1, Ok(Vec::new()));
        assert!(window.found.is_none(), "an older search's answer");
        let mut found = ["a", "b", "c", "d"].map(release).to_vec();
        found[0].rejections = vec!["Not wanted".into()];
        found[2].rejections = vec!["Not wanted".into(), "Too big".into()];
        window.found(2, Ok(found));
        assert_eq!(listed(&window), "bdac");
        window.sort_by(Column::Download);
        assert_eq!(listed(&window), "abcd", "in Lidarr's order");
        window.sort_by(Column::Rejections);
        window.sort_by(Column::Rejections);
        assert_eq!(listed(&window), "bdac", "only goes one way");
    }

    #[test]
    fn a_column_sorts_both_ways_with_unknowns_last() {
        let mut found = ["a", "b", "c", "d"].map(release).to_vec();
        for (release, size) in found.iter_mut().zip([Some(5), None, Some(9), Some(5)]) {
            release.size = size;
        }
        let mut window = window(found);
        window.sort_by(Column::Size);
        assert_eq!(listed(&window), "cadb", "biggest first");
        window.sort_by(Column::Size);
        assert_eq!(listed(&window), "adcb");
        window.sort_by(Column::Age);
        assert!(!window.sort.descending, "newest first");
    }

    #[test]
    fn quality_goes_by_rank_and_peers_by_seeders() {
        let mut found = ["a", "b", "c"].map(release).to_vec();
        for (release, (rank, seeders, leechers)) in
            found
                .iter_mut()
                .zip([(300, 2, 9), (700, 10, 0), (100, 2, 11)])
        {
            release.quality_rank = Some(rank);
            release.seeders = Some(seeders);
            release.leechers = Some(leechers);
        }
        let mut window = window(found);
        window.sort_by(Column::Quality);
        assert_eq!(listed(&window), "bac");
        window.sort_by(Column::Peers);
        assert_eq!(listed(&window), "bca");
    }

    #[test]
    fn names_sort_regardless_of_case() {
        let mut found = ["a", "b", "c"].map(release).to_vec();
        for (release, title) in found.iter_mut().zip(["beta", "Alpha", "Gamma"]) {
            release.title = title.into();
        }
        let mut window = window(found);
        window.sort_by(Column::Title);
        assert_eq!(listed(&window), "bac");
    }

    #[test]
    fn the_sorting_survives_another_search() {
        let mut found = ["a", "b"].map(release).to_vec();
        found[1].size = Some(999_000_000);
        let mut window = window(found.clone());
        window.sort_by(Column::Size);
        window.searching(2);
        window.found(2, Ok(found));
        assert_eq!(listed(&window), "ba");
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
}
