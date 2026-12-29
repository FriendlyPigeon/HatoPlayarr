//! Colors and widget styles: a dark theme with one accent color, Feishin-like.

use iced::border::Radius;
use iced::theme::Palette;
use iced::widget::{button, container, scrollable, slider, text_input};
use iced::{Border, Color, Degrees, Font, Shadow, Theme, Vector, gradient};

pub const ACCENT: Color = Color::from_rgb(0.42, 0.55, 1.0);
/// The window background; also the ink on light buttons.
pub const BACKGROUND: Color = Color::from_rgb(0.071, 0.075, 0.086);
const SURFACE: Color = Color::from_rgb(0.102, 0.106, 0.122);
const SURFACE_RAISED: Color = Color::from_rgb(0.141, 0.149, 0.169);
pub const TEXT: Color = Color::from_rgb(0.92, 0.93, 0.95);
pub const MUTED: Color = Color::from_rgb(0.60, 0.62, 0.67);
/// For what isn't there yet.
pub const FAINT: Color = Color::from_rgb(0.42, 0.44, 0.49);
pub const DANGER: Color = Color::from_rgb(0.94, 0.37, 0.37);
pub const SUCCESS: Color = Color::from_rgb(0.35, 0.78, 0.53);
pub const WARNING: Color = Color::from_rgb(0.98, 0.72, 0.30);

pub const RADIUS: f32 = 6.0;

/// The text library's own default is Open Sans, which Windows doesn't have.
pub const FONT: Font = if cfg!(windows) {
    Font::with_name("Segoe UI")
} else {
    Font::DEFAULT
};

pub fn theme() -> Theme {
    Theme::custom(
        "HatoPlayarr",
        Palette {
            background: BACKGROUND,
            text: TEXT,
            primary: ACCENT,
            success: SUCCESS,
            warning: WARNING,
            danger: DANGER,
        },
    )
}

fn alpha(color: Color, a: f32) -> Color {
    Color { a, ..color }
}

pub fn sidebar(_theme: &Theme) -> container::Style {
    container::Style::default().background(SURFACE)
}

pub fn player_bar(_theme: &Theme) -> container::Style {
    container::Style {
        border: Border {
            color: SURFACE_RAISED,
            width: 1.0,
            radius: Radius::default(),
        },
        ..container::Style::default().background(SURFACE)
    }
}

pub fn panel(_theme: &Theme) -> container::Style {
    container::Style::default().background(SURFACE)
}

/// The bar with a panel's title, `lit` under the pointer.
pub fn panel_title(lit: bool) -> Color {
    if lit {
        Color::from_rgb(0.176, 0.184, 0.208)
    } else {
        SURFACE_RAISED
    }
}

pub fn card(_theme: &Theme) -> container::Style {
    container::Style {
        border: Border {
            radius: RADIUS.into(),
            ..Border::default()
        },
        ..container::Style::default().background(SURFACE_RAISED)
    }
}

pub fn placeholder(_theme: &Theme) -> container::Style {
    container::Style {
        border: Border {
            radius: RADIUS.into(),
            ..Border::default()
        },
        ..container::Style::default().background(SURFACE_RAISED)
    }
}

pub fn toast(error: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        border: Border {
            radius: RADIUS.into(),
            width: 1.0,
            color: if error { DANGER } else { ACCENT },
        },
        shadow: Shadow {
            color: alpha(Color::BLACK, 0.5),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 12.0,
        },
        ..container::Style::default().background(SURFACE_RAISED)
    }
}

pub fn badge(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        border: Border {
            radius: 10.0.into(),
            ..Border::default()
        },
        text_color: Some(color),
        ..container::Style::default().background(alpha(color, 0.15))
    }
}

/// Flat icon/text button that highlights on hover; `active` tints it with the accent.
pub fn flat(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let background = match status {
            button::Status::Hovered => Some(alpha(TEXT, 0.08).into()),
            button::Status::Pressed => Some(alpha(TEXT, 0.14).into()),
            _ => None,
        };
        button::Style {
            background,
            text_color: if active { ACCENT } else { TEXT },
            border: Border {
                radius: RADIUS.into(),
                ..Border::default()
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// Sidebar navigation entry.
pub fn nav(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = flat(false)(theme, status);
        if selected {
            style.background = Some(alpha(ACCENT, 0.16).into());
            style.text_color = ACCENT;
        }
        style
    }
}

/// Rows in track lists: transparent, highlighted on hover, when playing or when selected.
pub fn row(playing: bool, selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = flat(false)(theme, status);
        if playing {
            style.text_color = ACCENT;
        }
        if selected {
            let hovered = style.background.is_some();
            style.background = Some(alpha(ACCENT, if hovered { 0.34 } else { 0.26 }).into());
        } else if playing && style.background.is_none() {
            style.background = Some(alpha(ACCENT, 0.08).into());
        }
        style
    }
}

/// The same for rows that can only be selected.
pub fn waiting_row(selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: selected.then(|| alpha(ACCENT, 0.26).into()),
        border: Border {
            radius: RADIUS.into(),
            ..Border::default()
        },
        ..container::Style::default()
    }
}

/// The big round play button.
pub fn primary_round(_theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => Color::from_rgb(0.52, 0.64, 1.0),
        button::Status::Pressed => Color::from_rgb(0.36, 0.48, 0.92),
        _ => ACCENT,
    };
    button::Style {
        background: Some(background.into()),
        text_color: BACKGROUND,
        border: Border {
            radius: 100.0.into(),
            ..Border::default()
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// A clickable line of synced lyrics: bright while it's sung, dim otherwise (Feishin dims
/// inactive lines the same way), brighter under the pointer.
pub fn lyric_line(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| button::Style {
        background: None,
        text_color: match (active, status) {
            (true, _) => TEXT,
            (false, button::Status::Hovered | button::Status::Pressed) => alpha(TEXT, 0.55),
            (false, _) => alpha(TEXT, 0.35),
        },
        border: Border::default(),
        shadow: Shadow::default(),
        snap: true,
    }
}

/// The smaller light round buttons beside a card's play button.
pub fn light_round(_theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => Color::WHITE,
        button::Status::Pressed => alpha(TEXT, 0.75),
        button::Status::Disabled => alpha(TEXT, 0.4),
        button::Status::Active => alpha(TEXT, 0.9),
    };
    button::Style {
        background: Some(background.into()),
        text_color: BACKGROUND,
        border: Border {
            radius: 100.0.into(),
            ..Border::default()
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// Dims cover art while its hover controls are showing.
pub fn art_overlay(radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        border: Border {
            radius: radius.into(),
            ..Border::default()
        },
        ..container::Style::default().background(alpha(Color::BLACK, 0.55))
    }
}

pub fn tooltip(_theme: &Theme) -> container::Style {
    container::Style {
        border: Border {
            radius: RADIUS.into(),
            ..Border::default()
        },
        shadow: Shadow {
            color: alpha(Color::BLACK, 0.5),
            offset: Vector::new(0.0, 2.0),
            blur_radius: 8.0,
        },
        text_color: Some(TEXT),
        ..container::Style::default().background(SURFACE_RAISED)
    }
}

pub fn pill(_theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => alpha(TEXT, 0.16),
        button::Status::Pressed => alpha(TEXT, 0.22),
        button::Status::Disabled => alpha(TEXT, 0.04),
        button::Status::Active => alpha(TEXT, 0.10),
    };
    button::Style {
        background: Some(background.into()),
        text_color: if status == button::Status::Disabled {
            MUTED
        } else {
            TEXT
        },
        border: Border {
            radius: 100.0.into(),
            ..Border::default()
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let mut style = text_input::default(theme, status);
    style.background = SURFACE_RAISED.into();
    style.border = Border {
        radius: RADIUS.into(),
        width: 1.0,
        color: match status {
            text_input::Status::Focused { .. } => ACCENT,
            _ => alpha(TEXT, 0.08),
        },
    };
    style
}

pub fn seek_slider(theme: &Theme, status: slider::Status) -> slider::Style {
    let mut style = slider::default(theme, status);
    style.rail.backgrounds = (ACCENT.into(), alpha(TEXT, 0.15).into());
    style.rail.width = 4.0;
    style.handle.shape = slider::HandleShape::Circle {
        radius: if status == slider::Status::Active {
            0.0
        } else {
            6.0
        },
    };
    style.handle.background = TEXT.into();
    style
}

pub fn scrollbar(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let mut style = scrollable::default(theme, status);
    for rail in [&mut style.vertical_rail, &mut style.horizontal_rail] {
        rail.background = None;
        rail.border = Border::default();
        rail.scroller.border = Border {
            radius: 4.0.into(),
            ..Border::default()
        };
    }
    style
}

/// A [`card`] that opens something.
pub fn tile(theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        background: Some(match status {
            button::Status::Hovered => alpha(TEXT, 0.12).into(),
            button::Status::Pressed => alpha(TEXT, 0.16).into(),
            _ => SURFACE_RAISED.into(),
        }),
        ..list_item(theme, status)
    }
}

/// A quiet [`badge`] that opens something.
pub fn badge_link(theme: &Theme, status: button::Status) -> button::Style {
    let active = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(alpha(MUTED, if active { 0.28 } else { 0.15 }).into()),
        text_color: if active { TEXT } else { MUTED },
        border: Border {
            radius: 10.0.into(),
            ..Border::default()
        },
        ..list_item(theme, status)
    }
}

/// Text that behaves like a hyperlink: plain until hovered.
pub fn link(_theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        background: None,
        text_color: match status {
            button::Status::Hovered | button::Status::Pressed => ACCENT,
            _ => TEXT,
        },
        border: Border::default(),
        shadow: Shadow::default(),
        snap: true,
    }
}

/// A [`link`] that stands out, as what's chosen among others.
pub fn accent_link(theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        text_color: ACCENT,
        ..link(theme, status)
    }
}

/// Like [`link`] but muted until hovered (secondary lines).
pub fn muted_link(_theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        text_color: match status {
            button::Status::Hovered | button::Status::Pressed => TEXT,
            _ => MUTED,
        },
        ..link(_theme, status)
    }
}

/// Like [`muted_link`], on a line about something that isn't there yet.
pub fn faint_link(_theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        text_color: match status {
            button::Status::Hovered | button::Status::Pressed => TEXT,
            _ => FAINT,
        },
        ..link(_theme, status)
    }
}

pub fn rounded_placeholder(radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        border: Border {
            radius: radius.into(),
            ..Border::default()
        },
        ..container::Style::default().background(SURFACE_RAISED)
    }
}

/// Dims everything behind a dialog.
pub fn backdrop(_theme: &Theme) -> container::Style {
    container::Style::default().background(alpha(Color::BLACK, 0.55))
}

/// Behind the large view of what's playing: a shade of its cover, fading out downwards.
pub fn now_playing(tint: Option<Color>) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        let top = tint.unwrap_or(SURFACE);
        let fade = gradient::Linear::new(Degrees(180.0))
            .add_stop(0.0, top)
            .add_stop(1.0, BACKGROUND);
        container::Style::default().background(fade)
    }
}

/// A dialog's card: a raised surface floating over the backdrop.
pub fn dialog(_theme: &Theme) -> container::Style {
    container::Style {
        border: Border {
            radius: (RADIUS * 2.0).into(),
            width: 1.0,
            color: alpha(TEXT, 0.08),
        },
        shadow: Shadow {
            color: alpha(Color::BLACK, 0.6),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        },
        text_color: Some(TEXT),
        ..container::Style::default().background(SURFACE_RAISED)
    }
}

/// A pill for an action that destroys something (delete).
pub fn danger_pill(theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => alpha(DANGER, 0.85),
        button::Status::Pressed => alpha(DANGER, 0.7),
        button::Status::Disabled => alpha(DANGER, 0.25),
        button::Status::Active => DANGER,
    };
    button::Style {
        background: Some(background.into()),
        text_color: BACKGROUND,
        ..pill(theme, status)
    }
}

/// One choice in a list inside a dialog or menu.
pub fn list_item(_theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        background: match status {
            button::Status::Hovered => Some(alpha(TEXT, 0.08).into()),
            button::Status::Pressed => Some(alpha(TEXT, 0.12).into()),
            _ => None,
        },
        text_color: if status == button::Status::Disabled {
            MUTED
        } else {
            TEXT
        },
        border: Border {
            radius: RADIUS.into(),
            ..Border::default()
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

/// A pill in Lidarr's color: something it keeps an eye on.
pub fn lidarr_pill(theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => alpha(SUCCESS, 0.26),
        button::Status::Pressed => alpha(SUCCESS, 0.34),
        button::Status::Disabled => alpha(SUCCESS, 0.08),
        button::Status::Active => alpha(SUCCESS, 0.18),
    };
    button::Style {
        background: Some(background.into()),
        text_color: SUCCESS,
        ..pill(theme, status)
    }
}

/// A pill for the main action in a dialog (Create).
pub fn primary_pill(theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => alpha(ACCENT, 0.85),
        button::Status::Pressed => alpha(ACCENT, 0.7),
        button::Status::Disabled => alpha(ACCENT, 0.25),
        button::Status::Active => ACCENT,
    };
    button::Style {
        background: Some(background.into()),
        text_color: BACKGROUND,
        ..pill(theme, status)
    }
}

/// A right-click menu's card.
pub fn menu(_theme: &Theme) -> container::Style {
    container::Style {
        border: Border {
            radius: RADIUS.into(),
            width: 1.0,
            color: alpha(TEXT, 0.08),
        },
        shadow: Shadow {
            color: alpha(Color::BLACK, 0.55),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 18.0,
        },
        text_color: Some(TEXT),
        ..container::Style::default().background(SURFACE_RAISED)
    }
}

/// An entry in a right-click menu; red when it destroys something.
pub fn menu_item(danger: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = list_item(theme, status);
        if danger {
            style.text_color = DANGER;
            if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                style.background = Some(alpha(DANGER, 0.14).into());
            }
        }
        style
    }
}

/// A thin line between groups of menu entries.
pub fn separator(_theme: &Theme) -> container::Style {
    container::Style::default().background(alpha(TEXT, 0.08))
}
