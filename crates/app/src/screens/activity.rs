//! Acquisition activity: what's downloading, and what was imported or failed recently.

use iced::widget::{Space, column, container, progress_bar, row, text};
use iced::{Alignment, Color, Element, Fill};
use music_core::{DownloadItem, DownloadState, FailedItem, ImportedItem};

use crate::app::Message;
use crate::downloads::{self, Action, Downloads};
use crate::format;
use crate::icons::{Icon, tinted};
use crate::router::Page;
use crate::screens::lidarr;
use crate::theme;
use crate::widgets::{self, line, muted_line, page_scroll};

/// How many past downloads to list.
const RECENT: usize = 30;

/// The page's own data; the queue is the app's [`Downloads`].
#[derive(Debug)]
pub struct State {
    /// Finished downloads, newest first. `None` until loaded.
    pub recent: Option<Vec<Finished>>,
    pub error: Option<String>,
    /// A load is in flight.
    pub loading: bool,
    /// There's something newer than `recent` to load. Cleared when a load starts, so what
    /// happens during it isn't missed.
    pub stale: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            recent: None,
            error: None,
            loading: false,
            stale: true,
        }
    }
}

impl State {
    pub fn loaded(&mut self, result: Result<(Vec<ImportedItem>, Vec<FailedItem>), String>) {
        self.loading = false;
        match result {
            Ok((imported, failed)) => {
                self.recent = Some(merge(imported, failed));
                self.error = None;
            }
            Err(error) => {
                self.error = Some(error);
                self.stale = true;
            }
        }
    }
}

/// How a download ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Finished {
    Imported(ImportedItem),
    Failed(FailedItem),
}

impl Finished {
    fn date(&self) -> &str {
        match self {
            Finished::Imported(item) => &item.date,
            Finished::Failed(item) => &item.date,
        }
    }
}

/// Both histories as one, newest first.
fn merge(imported: Vec<ImportedItem>, failed: Vec<FailedItem>) -> Vec<Finished> {
    let mut all: Vec<Finished> = imported
        .into_iter()
        .map(Finished::Imported)
        .chain(failed.into_iter().map(Finished::Failed))
        .collect();
    // RFC 3339 timestamps from one server sort correctly as text.
    all.sort_by(|a, b| b.date().cmp(a.date()));
    all.truncate(RECENT);
    all
}

/// What the page needs to know about the connected provider.
pub struct Provider {
    /// Downloads can be removed or retried.
    pub manage: bool,
    /// Its own page for the queue.
    pub web_url: Option<String>,
}

pub fn view<'a>(
    page: &'a Page,
    state: &'a State,
    downloads: &'a Downloads,
    provider: Option<Provider>,
) -> Element<'a, Message> {
    let Some(provider) = provider else {
        return widgets::empty("Connect Lidarr in Settings to see downloads and imports.");
    };
    let error = downloads.error.as_ref().or(state.error.as_ref());
    if downloads.items().is_none() && state.recent.is_none() {
        return match error {
            Some(error) => widgets::failed(page.id, error),
            None => widgets::loading(),
        };
    }

    let mut title =
        row![widgets::heading("Activity"), Space::new().width(Fill)].align_y(Alignment::Center);
    if let Some(url) = provider.web_url {
        title = title.push(lidarr::open_button(url));
    }
    let mut content = column![title].spacing(28);
    if let Some(error) = error {
        content = content.push(
            text(format!("Couldn't refresh: {error}"))
                .size(13)
                .color(theme::DANGER),
        );
    }

    let mut queue = column![widgets::section_title("Downloading")].spacing(8);
    match downloads.items() {
        None => queue = queue.push(text("Loading…").color(theme::MUTED)),
        Some([]) => queue = queue.push(text("Nothing is downloading.").color(theme::MUTED)),
        Some(items) => {
            for item in items {
                queue = queue.push(download_row(item, provider.manage));
            }
        }
    }
    content = content.push(queue);

    let mut recent = column![widgets::section_title("Recent")].spacing(4);
    match state.recent.as_deref() {
        None => recent = recent.push(text("Loading…").color(theme::MUTED)),
        Some([]) => {
            recent = recent.push(text("Nothing imported recently.").color(theme::MUTED));
        }
        Some(items) => {
            for item in items {
                recent = recent.push(recent_row(item));
            }
        }
    }
    content = content.push(recent);

    page_scroll(page.id, content.push(Space::new().height(24)).width(Fill))
}

fn download_row(item: &DownloadItem, manage: bool) -> Element<'_, Message> {
    let (state, color) = state_label(item);
    let mut status = row![text(state).size(12).color(color)].spacing(4);
    if let Some(left) = time_left(item) {
        status = status.push(muted_line(format!("· {left}"), 12.0));
    }
    let mut head = row![
        line(downloads::name(item), 14.0),
        text(format!("{:.0}%", item.progress * 100.0))
            .size(13)
            .color(theme::MUTED)
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if manage {
        let ask = |action| {
            Some(Message::AskDownload {
                item: Box::new(item.clone()),
                action,
            })
        };
        let mut buttons = row![];
        // Without an album there's nothing to search for.
        if !item.albums.is_empty() {
            buttons = buttons.push(widgets::icon_tip(
                Icon::Refresh,
                16.0,
                "Block this release and search again",
                ask(Action::Retry),
            ));
        }
        head = head.push(buttons.push(widgets::icon_tip(
            Icon::Close,
            16.0,
            "Remove",
            ask(Action::Remove),
        )));
    }
    let mut body = column![
        head,
        progress_bar(0.0..=1.0, item.progress).girth(6),
        status,
    ]
    .spacing(6);
    if let Some(message) = &item.message {
        let color = if color == theme::WARNING {
            color
        } else {
            theme::MUTED
        };
        body = body.push(text(message).size(12).color(color));
    }
    container(body)
        .padding(14)
        .width(Fill)
        .style(theme::card)
        .into()
}

/// What a download is doing, in plain words, and the color to say it in.
fn state_label(item: &DownloadItem) -> (String, Color) {
    let label = match &item.state {
        DownloadState::ImportBlocked => "Can't be imported",
        DownloadState::ImportPending | DownloadState::Importing if item.needs_attention() => {
            "Can't be imported"
        }
        DownloadState::Queued => "Queued",
        DownloadState::Delayed => "Held back in case a better release turns up",
        DownloadState::ClientUnavailable => "Waiting for the download client",
        DownloadState::Paused => "Paused",
        DownloadState::Downloading => "Downloading",
        DownloadState::Stalled => "Stalled",
        DownloadState::ImportPending => "Waiting to be imported",
        DownloadState::Importing => "Importing",
        DownloadState::Failed => "Failed",
        DownloadState::Other(state) => return (humanize(state), theme::MUTED),
    };
    let color = match item.state {
        _ if item.needs_attention() => theme::WARNING,
        DownloadState::Stalled | DownloadState::ClientUnavailable => theme::WARNING,
        DownloadState::Downloading | DownloadState::Importing => theme::ACCENT,
        _ => theme::MUTED,
    };
    (label.into(), color)
}

fn time_left(item: &DownloadItem) -> Option<String> {
    let left = format::clock(item.time_left.filter(|left| left.as_secs() > 0)?);
    match item.state {
        DownloadState::Downloading => Some(format!("{left} left")),
        // Until Lidarr settles for this release, not until it's downloaded.
        DownloadState::Delayed => Some(format!("starts in {left}")),
        _ => None,
    }
}

fn recent_row(item: &Finished) -> Element<'_, Message> {
    let (artist, album, date, color) = match item {
        Finished::Imported(item) => (
            &item.artist_name,
            &item.album_title,
            &item.date,
            theme::SUCCESS,
        ),
        Finished::Failed(item) => (
            &item.artist_name,
            &item.album_title,
            &item.date,
            theme::DANGER,
        ),
    };
    let title = album.as_deref().unwrap_or("Unknown album");
    let mut details: Vec<String> = artist.iter().cloned().collect();
    details.push(short_date(date));
    let mut lines = column![line(title, 14.0), muted_line(details.join(" · "), 12.0)].spacing(2);
    if let Finished::Failed(item) = item {
        let reason = match &item.message {
            _ if item.by_user => "Blocked by hand".to_owned(),
            Some(message) => message.clone(),
            None => "Download failed".to_owned(),
        };
        lines = lines.push(text(reason).size(12).color(color));
    }
    container(
        row![tinted(Icon::Album, 18.0, Some(color)), lines]
            .spacing(12)
            .align_y(Alignment::Center),
    )
    .padding([8, 12])
    .into()
}

/// `importPending` → "Import pending".
fn humanize(status: &str) -> String {
    let mut out = String::new();
    for (i, c) in status.chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// `2026-01-03T10:00:00Z` → `2026-01-03 10:00`.
fn short_date(date: &str) -> String {
    match date.get(..16) {
        Some(prefix) => prefix.replacen('T', " ", 1),
        None => date.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn labels() {
        assert_eq!(humanize("importPending"), "Import pending");
        assert_eq!(humanize("downloading"), "Downloading");
        assert_eq!(short_date("2026-01-03T10:00:00Z"), "2026-01-03 10:00");
        assert_eq!(short_date("soon"), "soon");
    }

    #[test]
    fn states_in_plain_words() {
        let mut item = DownloadItem {
            id: "1".into(),
            title: "Release".into(),
            artist_name: None,
            albums: Vec::new(),
            progress: 0.5,
            state: DownloadState::Downloading,
            time_left: Some(Duration::from_secs(90)),
            message: None,
            problem: false,
        };
        assert_eq!(state_label(&item).0, "Downloading");
        assert_eq!(time_left(&item).as_deref(), Some("1:30 left"));
        item.state = DownloadState::Delayed;
        assert_eq!(time_left(&item).as_deref(), Some("starts in 1:30"));
        item.state = DownloadState::Paused;
        assert_eq!(time_left(&item), None);

        item.state = DownloadState::ImportPending;
        assert_eq!(state_label(&item).0, "Waiting to be imported");
        item.problem = true;
        assert_eq!(
            state_label(&item),
            ("Can't be imported".into(), theme::WARNING)
        );
    }

    #[test]
    fn imports_and_failures_are_one_history() {
        let imported = |date: &str| ImportedItem {
            id: date.into(),
            artist_name: None,
            album_title: None,
            album_mbid: None,
            date: date.into(),
        };
        let failed = FailedItem {
            id: "f".into(),
            artist_name: None,
            album_title: None,
            album_mbid: None,
            date: "2026-01-02T00:00:00Z".into(),
            message: None,
            by_user: false,
        };
        let mut state = State::default();
        state.loaded(Ok((
            vec![
                imported("2026-01-03T00:00:00Z"),
                imported("2026-01-01T00:00:00Z"),
            ],
            vec![failed],
        )));
        let dates: Vec<_> = state
            .recent
            .iter()
            .flatten()
            .map(|f| &f.date()[..10])
            .collect();
        assert_eq!(dates, ["2026-01-03", "2026-01-02", "2026-01-01"]);

        // A failed reload keeps the list and is tried again.
        state.stale = false;
        state.loaded(Err("offline".into()));
        assert!(state.stale && state.recent.is_some());
    }
}
