//! A picture enlarged over the whole window: an artist's photo or an album's cover, opened by
//! clicking it on their page. Any click or Escape closes it.

use iced::widget::{Space, container, image, mouse_area, opaque, row, stack};
use iced::{ContentFit, Element, Fill};

use crate::app::Message;
use crate::icons::Icon;
use crate::images::{self, ImageKey, Images};
use crate::theme;
use crate::widgets;

/// Space left around the picture, so it reads as over the page.
const MARGIN: f32 = 48.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Viewer {
    /// The picture as the page shows it, already loaded: shown until the full one is.
    shown: ImageKey,
    full: ImageKey,
}

impl Viewer {
    pub fn new(shown: ImageKey) -> Self {
        let full = ImageKey {
            source: shown.source.clone(),
            size: images::FULL,
        };
        Self { shown, full }
    }

    /// The picture at full size, to load.
    pub fn full(&self) -> &ImageKey {
        &self.full
    }
}

pub fn view<'a>(viewer: &Viewer, images: &Images) -> Element<'a, Message> {
    let picture: Element<'a, Message> = match images
        .get(&viewer.full)
        .or_else(|| images.get(&viewer.shown))
    {
        Some(handle) => image(handle.clone())
            .width(Fill)
            .height(Fill)
            .content_fit(ContentFit::Contain)
            .border_radius(theme::RADIUS)
            .into(),
        None => Space::new().into(),
    };
    let close = row![
        Space::new().width(Fill),
        widgets::icon_button(Icon::Close, 20.0, Some(Message::CloseImage)),
    ]
    .padding(10);
    opaque(
        mouse_area(
            stack![
                container(picture)
                    .padding(MARGIN)
                    .center(Fill)
                    .style(theme::backdrop),
                close,
            ]
            .width(Fill)
            .height(Fill),
        )
        .on_press(Message::CloseImage),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_full_picture_comes_from_the_same_place() {
        let shown = ImageKey::url("https://example.com/a.jpg", images::LARGE);
        let viewer = Viewer::new(shown.clone());
        assert_eq!(viewer.full().source, shown.source);
        assert_eq!(viewer.full().size, images::FULL);
    }
}
