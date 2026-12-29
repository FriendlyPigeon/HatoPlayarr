//! Every album Lidarr is looking for, and the wanted ones that aren't out yet.

use std::sync::Arc;

use iced::widget::{button, column, container, responsive, row, text};
use iced::{Alignment, Color, Element, Fill, Length, Size};
use music_core::{AlbumAcquisitionState, Mbid, Page as ResultPage, RemoteAlbum};

use crate::app::Message;
use crate::format;
use crate::icons::Icon;
use crate::images::{self, ImageKey};
use crate::menu::Target;
use crate::router::{Page, Route};
use crate::screens::lidarr::{self, Ctx};
use crate::theme;
use crate::widgets::{self, Ink, artist_line, cover, line, virtual_list_with_header};

pub const PAGE_SIZE: usize = 100;
const ROW_HEIGHT: f32 = 60.0;
/// The heights of what's above the list. Fixed, so that the list knows where its rows are.
const TITLE_HEIGHT: f32 = 112.0;
const ERROR_HEIGHT: f32 = 28.0;
const UPCOMING_HEIGHT: f32 = 316.0;
const SECTION_HEIGHT: f32 = 40.0;
/// Room for three buttons, also in rows with fewer.
const ACTIONS_WIDTH: f32 = 88.0;
/// How wide the page has to be for "Open in Lidarr" to fit next to its title.
const OPEN_FROM: f32 = 520.0;
/// Assumed until the list reports its real height.
const DEFAULT_HEIGHT: f32 = 1000.0;

/// What the provider listed: some of the wanted albums, and when that's from the start, the
/// upcoming ones too.
#[derive(Debug, Clone)]
pub struct Listed {
    pub wanted: ResultPage<RemoteAlbum>,
    pub upcoming: Option<Vec<RemoteAlbum>>,
}

/// Which wanted albums to load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    /// 0 loads everything on the page anew.
    pub offset: usize,
    pub limit: usize,
}

#[derive(Debug)]
pub struct State {
    pub wanted: Vec<Arc<RemoteAlbum>>,
    pub total: Option<u32>,
    pub upcoming: Vec<Arc<RemoteAlbum>>,
    pub error: Option<String>,
    pub viewport_height: Option<f32>,
    loaded: bool,
    loading: bool,
    exhausted: bool,
    /// Something changed since the last load, or nothing was loaded yet.
    stale: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            wanted: Vec::new(),
            total: None,
            upcoming: Vec::new(),
            error: None,
            viewport_height: None,
            loaded: false,
            loading: false,
            exhausted: false,
            stale: true,
        }
    }
}

impl State {
    /// Load everything anew when the page is next shown.
    pub fn outdated(&mut self) {
        self.stale = true;
    }

    /// What to load now, if anything, given the scroll offset. Counts as loading from then on.
    pub fn start(&mut self, scroll: f32) -> Option<Range> {
        if self.loading {
            return None;
        }
        // Whole pages, however many albums were taken off the list meanwhile.
        let pages = self.wanted.len().div_ceil(PAGE_SIZE).max(1);
        let range = if self.stale {
            Range {
                offset: 0,
                limit: pages * PAGE_SIZE,
            }
        } else if !self.wants_more(scroll) {
            return None;
        } else if self.wanted.len().is_multiple_of(PAGE_SIZE) {
            Range {
                offset: self.wanted.len(),
                limit: PAGE_SIZE,
            }
        } else {
            Range {
                offset: 0,
                limit: (pages + 1) * PAGE_SIZE,
            }
        };
        self.loading = true;
        self.stale = false;
        if !self.loaded {
            self.error = None;
        }
        Some(range)
    }

    fn wants_more(&self, scroll: f32) -> bool {
        if self.exhausted || self.error.is_some() {
            return false;
        }
        let height = self.viewport_height.unwrap_or(DEFAULT_HEIGHT);
        let bottom = (scroll + height - self.header_height()).max(0.0);
        (bottom / ROW_HEIGHT) as usize + 20 >= self.wanted.len()
    }

    pub fn listed(&mut self, range: Range, result: Result<Listed, String>) {
        self.loading = false;
        let listed = match result {
            Ok(listed) => listed,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        self.error = None;
        self.loaded = true;
        self.total = listed.wanted.total;
        if range.offset == 0 {
            self.wanted.clear();
        }
        let received = listed.wanted.items.len();
        for album in listed.wanted.items {
            // The list may have moved since the last page.
            if !self.wanted.iter().any(|known| known.mbid == album.mbid) {
                self.wanted.push(Arc::new(album));
            }
        }
        self.exhausted = received < range.limit
            || self
                .total
                .is_some_and(|total| range.offset + received >= total as usize);
        if let Some(upcoming) = listed.upcoming {
            self.upcoming = upcoming.into_iter().map(Arc::new).collect();
        }
    }

    /// Take an album off the page that isn't wanted any more.
    pub fn remove(&mut self, album: &Mbid) {
        let before = self.wanted.len();
        self.wanted.retain(|wanted| wanted.mbid != *album);
        if self.wanted.len() < before {
            self.total = self.total.map(|total| total.saturating_sub(1));
        }
        self.upcoming.retain(|upcoming| upcoming.mbid != *album);
    }

    /// How many albums the provider is looking for.
    pub fn count(&self) -> usize {
        self.total
            .map_or(self.wanted.len(), |total| total as usize)
            .max(self.wanted.len())
    }

    fn header_height(&self) -> f32 {
        let mut height = TITLE_HEIGHT;
        if self.error.is_some() {
            height += ERROR_HEIGHT;
        }
        if !self.upcoming.is_empty() {
            height += UPCOMING_HEIGHT + SECTION_HEIGHT;
        }
        height
    }
}

pub fn view<'a>(
    page: &'a Page,
    state: &'a State,
    ctx: Ctx<'a>,
    web_url: Option<String>,
) -> Element<'a, Message> {
    if !ctx.connected {
        return widgets::empty("Connect Lidarr in Settings to see the albums it's looking for.");
    }
    if !state.loaded {
        return match &state.error {
            Some(error) => widgets::failed(page.id, error),
            None => widgets::loading(),
        };
    }
    let today = music_core::today();
    // One row for the explanation when there's nothing to list.
    let rows = if state.wanted.is_empty() {
        1
    } else if state.exhausted {
        state.wanted.len()
    } else {
        state.count()
    };
    virtual_list_with_header(
        page.id,
        (state.header_height(), move || {
            Some(header(state, &ctx, web_url.clone()))
        }),
        rows,
        ROW_HEIGHT,
        page.scroll,
        move |index| {
            if state.wanted.is_empty() {
                return Some(
                    text("Lidarr has every album you want that's out already.")
                        .color(theme::MUTED)
                        .into(),
                );
            }
            let album = state.wanted.get(index)?;
            Some(album_row(&ctx, album, &today))
        },
        None,
    )
}

fn header<'a>(state: &'a State, ctx: &Ctx<'a>, web_url: Option<String>) -> Element<'a, Message> {
    let title = move |size: Size| {
        let search = (!state.wanted.is_empty()).then(|| {
            widgets::pill_button(Icon::Refresh, "Search all", Some(Message::AskSearchWanted))
        });
        let open = web_url.clone().filter(|_| size.width >= OPEN_FROM);
        let title = row![
            widgets::heading("Wanted"),
            text(format::count(state.count() as u64, "album", "albums"))
                .color(theme::MUTED)
                .width(Fill),
        ]
        .push(search)
        .push(open.map(lidarr::open_button))
        .spacing(16)
        .align_y(Alignment::Center);
        let about = "Albums Lidarr keeps looking for. Artists that aren't monitored are left out.";
        column![title, widgets::muted_line(about, 13.0)]
            .spacing(8)
            .into()
    };
    let mut content = column![
        container(responsive(title))
            .padding(iced::Padding::ZERO.top(widgets::PAGE_PADDING))
            .height(TITLE_HEIGHT)
    ];
    if let Some(error) = &state.error {
        content = content.push(
            container(line(format!("Couldn't refresh: {error}"), 13.0))
                .style(|_| container::Style {
                    text_color: Some(theme::DANGER),
                    ..container::Style::default()
                })
                .height(ERROR_HEIGHT),
        );
    }
    if !state.upcoming.is_empty() {
        let cards = state
            .upcoming
            .iter()
            .map(|album| lidarr::album_card(ctx, album, true));
        content = content
            .push(
                container(
                    column![widgets::section_title("Upcoming"), widgets::carousel(cards)]
                        .spacing(12),
                )
                .height(UPCOMING_HEIGHT),
            )
            .push(
                container(widgets::section_title("Out already"))
                    .height(SECTION_HEIGHT)
                    .align_y(Alignment::Start),
            );
    }
    content.into()
}

fn album_row<'a>(ctx: &Ctx<'a>, album: &'a Arc<RemoteAlbum>, today: &str) -> Element<'a, Message> {
    let (status, color) = row_status(ctx, album, today);
    let mut details = vec![lidarr::release_type_label(album)];
    if let Some(year) = album.year {
        details.insert(0, year.to_string());
    }
    let about = button(
        row![
            cover(
                ctx.images,
                album
                    .cover_url
                    .as_deref()
                    .map(|url| ImageKey::url(url, images::TINY)),
                44.0
            ),
            column![
                line(&album.title, 14.0),
                artist_line(
                    lidarr::album_credits(ctx, album),
                    Some(details.join(" · ")),
                    12.0,
                    Ink::Muted
                ),
            ]
            .spacing(2)
            .width(Length::FillPortion(3)),
            container(line(status, 13.0))
                .style(move |_| container::Style {
                    text_color: Some(color),
                    ..container::Style::default()
                })
                .width(Length::FillPortion(2)),
        ]
        .spacing(12)
        .height(Fill)
        .align_y(Alignment::Center),
    )
    .height(ROW_HEIGHT - 4.0)
    .width(Fill)
    .padding([0, 8])
    .style(theme::row(false, false))
    .on_press(Message::Navigate(Route::RemoteAlbum(album.clone())));

    let actions = lidarr::album_actions(ctx, album)
        .map(|action| widgets::icon_tip(action.icon, 16.0, action.label, action.message));
    let entry = row![
        about,
        container(row(actions).spacing(2))
            .width(ACTIONS_WIDTH)
            .align_x(Alignment::End),
    ]
    .spacing(2)
    .align_y(Alignment::Center);
    widgets::with_menu(entry, Target::RemoteAlbum(album.clone()))
}

/// How it's going with an album. That it's wanted goes without saying here.
fn row_status(ctx: &Ctx<'_>, album: &RemoteAlbum, today: &str) -> (String, Color) {
    let on_its_way =
        ctx.downloads.find(&album.mbid).is_some() || ctx.queue.waiting_album(&album.mbid).is_some();
    if on_its_way || !matches!(album.state, AlbumAcquisitionState::Missing { .. }) {
        return lidarr::status(ctx, album);
    }
    let status = match album.last_search.as_deref().and_then(|time| time.get(..10)) {
        Some(day) => format!("Last searched {}", format::day(day, today)),
        None => "Not searched for yet".to_owned(),
    };
    (status, theme::MUTED)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album(id: usize) -> RemoteAlbum {
        RemoteAlbum {
            provider_id: Some(id.to_string()),
            mbid: Mbid::new(format!("rg-{id}")),
            title: format!("Album {id}"),
            artist_name: "Band".into(),
            artist_mbid: Some(Mbid::new("band")),
            year: Some(2004),
            release_date: Some("2004-01-01".into()),
            release_type: "album".into(),
            secondary_types: Vec::new(),
            cover_url: None,
            track_count: None,
            state: AlbumAcquisitionState::Missing { monitored: true },
            monitored: true,
            last_search: None,
        }
    }

    fn page(ids: std::ops::Range<usize>, total: u32) -> Result<Listed, String> {
        Ok(Listed {
            wanted: ResultPage::new(ids.map(album).collect(), Some(total)),
            upcoming: Some(vec![album(900)]),
        })
    }

    const FIRST: Range = Range {
        offset: 0,
        limit: PAGE_SIZE,
    };

    #[test]
    fn more_albums_load_while_scrolling() {
        let mut state = State::default();
        assert_eq!(state.start(0.0), Some(FIRST));
        assert_eq!(state.start(0.0), None, "one load at a time");
        state.listed(FIRST, page(0..100, 150));
        assert_eq!(state.count(), 150);
        assert_eq!(state.start(0.0), None, "nothing more is needed yet");

        let next = Range {
            offset: 100,
            limit: PAGE_SIZE,
        };
        assert_eq!(state.start(100.0 * ROW_HEIGHT), Some(next));
        state.listed(next, page(100..150, 150));
        assert_eq!(state.wanted.len(), 150);
        assert_eq!(state.start(150.0 * ROW_HEIGHT), None, "that's all");
    }

    #[test]
    fn a_change_reloads_all_that_was_loaded() {
        let mut state = State::default();
        state.start(0.0);
        state.listed(FIRST, page(0..100, 300));
        state.remove(&Mbid::new("rg-3"));
        assert_eq!((state.wanted.len(), state.count()), (99, 299));
        // The next page would skip an album now.
        assert_eq!(
            state.start(100.0 * ROW_HEIGHT),
            Some(Range {
                offset: 0,
                limit: 200
            })
        );
        // Changed again while that's loading.
        state.outdated();
        assert_eq!(state.start(0.0), None);
        let both = Range {
            offset: 0,
            limit: 200,
        };
        state.listed(both, page(0..200, 299));
        assert_eq!(state.wanted.len(), 200);
        assert_eq!(state.start(0.0), Some(both));
    }

    #[test]
    fn a_failed_refresh_keeps_the_list() {
        let mut state = State::default();
        state.start(0.0);
        state.listed(FIRST, page(0..10, 10));
        state.outdated();
        state.start(0.0);
        state.listed(FIRST, Err("offline".into()));
        assert_eq!(state.wanted.len(), 10);
        assert_eq!(state.error.as_deref(), Some("offline"));
        assert_eq!(state.start(0.0), None, "until something asks for it");

        state.outdated();
        assert_eq!(state.start(0.0), Some(FIRST));
        state.listed(FIRST, page(0..0, 0));
        assert_eq!((state.count(), state.error.as_deref()), (0, None));
        assert_eq!(state.upcoming.len(), 1);
    }
}
