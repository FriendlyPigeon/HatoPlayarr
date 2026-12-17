//! Acquisition activity: what's downloading and what was imported recently.

use iced::widget::{Space, column, container, progress_bar, row, text};
use iced::{Alignment, Element, Fill};
use music_core::{DownloadItem, ImportedItem};

use crate::app::Message;
use crate::format;
use crate::icons::{Icon, tinted};
use crate::router::Page;
use crate::theme;
use crate::widgets::{self, line, muted_line, page_scroll};

/// How often the page refreshes while open.
pub const REFRESH: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, Default)]
pub struct State {
    pub downloads: Option<Vec<DownloadItem>>,
    pub imports: Option<Vec<ImportedItem>>,
    pub error: Option<String>,
    /// A refresh is in flight.
    pub loading: bool,
}

pub fn view<'a>(page: &'a Page, state: &'a State, connected: bool) -> Element<'a, Message> {
    if !connected {
        return widgets::empty("Connect Lidarr in Settings to see downloads and imports.");
    }
    let (Some(downloads), Some(imports)) = (&state.downloads, &state.imports) else {
        return match &state.error {
            Some(error) => widgets::failed(page.id, error),
            None => widgets::loading(),
        };
    };

    let mut content = column![widgets::heading("Activity")].spacing(28);
    if let Some(error) = &state.error {
        content = content.push(
            text(format!("Couldn't refresh: {error}"))
                .size(13)
                .color(theme::DANGER),
        );
    }

    let mut queue = column![widgets::section_title("Downloading")].spacing(8);
    if downloads.is_empty() {
        queue = queue.push(text("Nothing is downloading.").color(theme::MUTED));
    }
    for item in downloads {
        queue = queue.push(download_row(item));
    }
    content = content.push(queue);

    let mut recent = column![widgets::section_title("Recently imported")].spacing(4);
    if imports.is_empty() {
        recent = recent.push(text("Nothing imported recently.").color(theme::MUTED));
    }
    for item in imports.iter().take(30) {
        recent = recent.push(import_row(item));
    }
    content = content.push(recent);

    page_scroll(page.id, content.push(Space::new().height(24)).width(Fill))
}

fn download_row(item: &DownloadItem) -> Element<'_, Message> {
    let title = match (&item.artist_name, &item.album_title) {
        (Some(artist), Some(album)) => format!("{album} — {artist}"),
        (None, Some(album)) => album.clone(),
        _ => item.title.clone(),
    };
    let mut status = vec![humanize(&item.status)];
    if let Some(left) = item.time_left.filter(|left| !left.is_zero()) {
        status.push(format!("{} left", format::clock(left)));
    }
    let mut body = column![
        row![
            line(title, 14.0),
            text(format!("{:.0}%", item.progress * 100.0))
                .size(13)
                .color(theme::MUTED)
        ]
        .spacing(12)
        .align_y(Alignment::Center),
        progress_bar(0.0..=1.0, item.progress).girth(6),
        muted_line(status.join(" · "), 12.0),
    ]
    .spacing(6);
    if let Some(error) = &item.error {
        body = body.push(text(error).size(12).color(theme::WARNING));
    }
    container(body)
        .padding(14)
        .width(Fill)
        .style(theme::card)
        .into()
}

fn import_row(item: &ImportedItem) -> Element<'_, Message> {
    let title = item
        .album_title
        .clone()
        .unwrap_or_else(|| "Unknown album".into());
    let subtitle = match &item.artist_name {
        Some(artist) => format!("{artist} · {}", short_date(&item.date)),
        None => short_date(&item.date),
    };
    container(
        row![
            tinted(Icon::Album, 18.0, Some(theme::SUCCESS)),
            column![line(title, 14.0), muted_line(subtitle, 12.0)].spacing(2),
        ]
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

    #[test]
    fn labels() {
        assert_eq!(humanize("importPending"), "Import pending");
        assert_eq!(humanize("downloading"), "Downloading");
        assert_eq!(short_date("2026-01-03T10:00:00Z"), "2026-01-03 10:00");
        assert_eq!(short_date("soon"), "soon");
    }
}
