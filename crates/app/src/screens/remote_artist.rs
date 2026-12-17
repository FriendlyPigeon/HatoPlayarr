//! An artist that isn't in the library, as the acquisition provider knows it: overview,
//! "Add to Lidarr", its discography with request actions, and similar artists.

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Fill};
use music_core::{Mbid, SimilarArtist};

use crate::app::{Message, PageMessage};
use crate::icons::{Icon, icon};
use crate::images::{self, ImageKey};
use crate::router::Page;
use crate::screens::lidarr::{self, Ctx, RemoteData, Section};
use crate::theme;
use crate::widgets::{self, page_scroll, portrait};

const PORTRAIT_SIZE: f32 = 180.0;
const OVERVIEW_PREVIEW_CHARS: usize = 480;

#[derive(Debug)]
pub struct State {
    pub mbid: Mbid,
    pub remote: Section,
    pub similar: Option<Vec<SimilarArtist>>,
    pub overview_expanded: bool,
}

impl State {
    pub fn new(mbid: Mbid) -> Self {
        Self {
            mbid,
            remote: Section::Idle,
            similar: None,
            overview_expanded: false,
        }
    }
}

pub fn view<'a>(
    page: &'a Page,
    state: &'a State,
    ctx: &Ctx<'a>,
    web_url: Option<String>,
) -> Element<'a, Message> {
    let id = page.id;
    let similar = state.similar.as_deref().and_then(|similar| {
        lidarr::similar_section(ctx, "Similar artists you don't have", similar, 12)
    });

    let data = match &state.remote {
        Section::Loaded(data) => data,
        Section::Failed(error) => return widgets::failed(id, error),
        Section::Idle if !ctx.connected => {
            let mut content = column![
                widgets::heading("Not in your library"),
                text("Connect Lidarr in Settings to see this artist's albums and add them.")
                    .color(theme::MUTED),
            ]
            .spacing(12);
            if let Some(similar) = similar {
                content = content.push(Space::new().height(16)).push(similar);
            }
            return page_scroll(id, content.width(Fill));
        }
        Section::Idle | Section::Loading => return widgets::loading(),
    };
    let RemoteData {
        artist: Some(artist),
        discography,
    } = data
    else {
        return widgets::empty("Lidarr doesn't know this artist.");
    };

    let mut actions = row![].spacing(12).align_y(Alignment::Center);
    if artist.tracked.is_none() {
        actions = actions.push(lidarr::add_artist_button(ctx, &artist.mbid, &artist.name));
    } else if let Some(url) = web_url {
        actions = actions.push(widgets::pill_button(
            Icon::Open,
            "Open in Lidarr",
            Some(Message::OpenUrl(url)),
        ));
    }

    let mut subtitle = vec!["Not in your library".to_owned()];
    if let Some(disambiguation) = &artist.disambiguation {
        subtitle.push(disambiguation.clone());
    }
    let header = row![
        portrait(
            ctx.images,
            artist
                .image_url
                .as_deref()
                .map(|url| ImageKey::url(url, images::LARGE)),
            PORTRAIT_SIZE
        ),
        column![
            text("ARTIST").size(12).color(theme::MUTED),
            text(&artist.name).size(38).font(widgets::bold()),
            text(subtitle.join("  ·  ")).size(15).color(theme::MUTED),
            Space::new().height(8),
            actions,
        ]
        .spacing(6),
    ]
    .spacing(28)
    .align_y(Alignment::Center);

    let mut content = column![container(header).padding([24, 0])].spacing(32);

    if let Some(overview) = artist.overview.as_deref().filter(|o| !o.trim().is_empty()) {
        let long = overview.chars().count() > OVERVIEW_PREVIEW_CHARS;
        let shown: String = if long && !state.overview_expanded {
            let cut: String = overview.chars().take(OVERVIEW_PREVIEW_CHARS).collect();
            format!("{}…", cut.trim_end())
        } else {
            overview.to_owned()
        };
        let mut about = column![
            widgets::section_title("About"),
            text(shown).size(14).color(theme::MUTED)
        ]
        .spacing(10)
        .max_width(860);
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
        content = content.push(about);
    }

    if artist.tracked.is_some() {
        let albums: Element<'a, Message> = if discography.is_empty() {
            text("Lidarr is still fetching this artist's albums…")
                .size(13)
                .color(theme::MUTED)
                .into()
        } else {
            lidarr::album_groups(ctx, discography)
        };
        content = content.push(
            column![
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
            .spacing(14),
        );
    }

    if let Some(similar) = similar {
        content = content.push(similar);
    }

    page_scroll(id, content.push(Space::new().height(24)).width(Fill))
}
