//! Dragging songs, albums and artists onto a playlist's name in the sidebar, or into the queue.
//!
//! [`handle`] makes something draggable, [`playlist`] is where it can be dropped, and [`edges`]
//! scrolls the playlists when the pointer nears their top or bottom. [`crate::reorder`] takes care
//! of drops into the queue, and of putting songs elsewhere in the queue or on a playlist's page;
//! such a drag starts there, and can end on a playlist just the same.
//!
//! [`pickable`] is for clicks with a key held, which select a row and would otherwise play its
//! song.
//!
//! As there, the press lives in the handle's widget state, so a press, drag and release that
//! arrive in one batch of events still pair up. Where something can be dropped reports every
//! release over it, and [`crate::pointer`] ends the drag after all of them.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, mouse, overlay, renderer};
use iced::widget::{container, pin, responsive, text};
use iced::{
    Border, Color, Element, Length, Point, Rectangle, Renderer, Shadow, Size, Theme, Vector,
};
use music_core::PlaylistId;

use crate::app::Message;
use crate::menu::Target;
use crate::pointer::Held;
use crate::reorder::{self, ListId, Moving};
use crate::selection::Reach;
use crate::source::SongSource;
use crate::theme;

/// How far the pointer moves with the button held before a press becomes a drag, so clicks
/// still play songs and open pages.
pub const THRESHOLD: f32 = 5.0;
const LABEL_WIDTH: f32 = 260.0;

/// What's being dragged.
#[derive(Debug, Clone)]
pub struct Drag {
    /// Its name, shown next to the pointer.
    pub label: String,
    /// What it adds to a playlist or the queue; nothing for an album that isn't here yet.
    pub songs: Option<SongSource>,
    /// The list it can be put elsewhere in, and what moves there.
    pub place: Option<(ListId, Moving)>,
    /// The pointer, in window coordinates.
    pub at: Point,
    pub speeds: Speeds,
}

/// How fast to scroll what the pointer is near the top or bottom of, in pixels per frame (negative
/// is up).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Speeds {
    pub playlists: f32,
    pub queue: f32,
    pub page: f32,
}

impl Drag {
    /// Whether it comes from `list` and can be put elsewhere in it.
    pub fn is_in(&self, list: ListId) -> bool {
        self.place.as_ref().is_some_and(|(from, _)| *from == list)
    }

    pub fn scrolls(&self) -> bool {
        self.speeds != Speeds::default()
    }
}

#[derive(Debug, Clone)]
pub enum Event {
    /// A press on a [`handle`] moved far enough to become a drag.
    Start(Box<Target>),
    /// The button was let go over a playlist, whether or not something was dragged there.
    Drop(PlaylistId),
    /// The pointer moved: how fast to scroll the playlists.
    Playlists { speed: f32 },
}

/// `content` can be dragged; it stands for `target`.
pub fn handle<'a>(
    content: impl Into<Element<'a, Message>>,
    target: Target,
) -> Element<'a, Message> {
    let target = Box::new(target);
    let click = None;
    area(content, Role::Handle { target, click })
}

/// A [`handle`] that does something when it's clicked. (A `mouse_area` in it can't do that, as it
/// would also hear of a drag from elsewhere that ends on it.)
pub fn clickable<'a>(
    content: impl Into<Element<'a, Message>>,
    target: Target,
    click: Message,
) -> Element<'a, Message> {
    let target = Box::new(target);
    let click = Some(Box::new(click));
    area(content, Role::Handle { target, click })
}

/// A song's row that a click with Ctrl or Shift held selects. That goes for all of it, links and
/// buttons included.
pub fn pickable<'a>(
    content: impl Into<Element<'a, Message>>,
    target: Target,
    held: Held,
) -> Element<'a, Message> {
    let target = Box::new(target);
    area(content, Role::Row { target, held })
}

/// A playlist's name, to drop things on. With `lit`, it lights up under the pointer.
pub fn playlist<'a>(
    content: impl Into<Element<'a, Message>>,
    id: PlaylistId,
    lit: bool,
) -> Element<'a, Message> {
    area(content, Role::Playlist { id, lit })
}

/// The scrollable with the playlists. While `active`, it scrolls when the pointer is near its
/// top or bottom.
pub fn edges<'a>(content: impl Into<Element<'a, Message>>, active: bool) -> Element<'a, Message> {
    area(content, Role::Edges { active })
}

/// The name that follows the pointer during a drag (a layer over the whole window).
pub fn label(drag: &Drag) -> Element<'_, Message> {
    let at = drag.at;
    responsive(move |size: Size| {
        let x = (at.x + 16.0).min(size.width - LABEL_WIDTH - 8.0).max(0.0);
        let y = (at.y + 12.0).min(size.height - 40.0).max(0.0);
        // As narrow as the name, to hide little of what it can be dropped on.
        let name = text(&drag.label).size(13).wrapping(text::Wrapping::None);
        pin(container(name)
            .padding([6, 10])
            .max_width(LABEL_WIDTH)
            .clip(true)
            .style(theme::menu))
        .x(x)
        .y(y)
        .into()
    })
    .into()
}

/// Shows that what's being dragged can be dropped here.
pub fn highlight(renderer: &mut Renderer, bounds: Rectangle) {
    renderer.fill_quad(
        renderer::Quad {
            bounds,
            border: Border {
                radius: theme::RADIUS.into(),
                width: 1.5,
                color: theme::ACCENT,
            },
            shadow: Shadow::default(),
            snap: true,
        },
        Color {
            a: 0.2,
            ..theme::ACCENT
        },
    );
}

fn area<'a>(content: impl Into<Element<'a, Message>>, role: Role) -> Element<'a, Message> {
    Element::new(Area {
        content: content.into(),
        role,
    })
}

enum Role {
    Handle {
        /// What it stands for.
        target: Box<Target>,
        click: Option<Box<Message>>,
    },
    Row {
        target: Box<Target>,
        held: Held,
    },
    Playlist {
        id: PlaylistId,
        lit: bool,
    },
    Edges {
        active: bool,
    },
}

struct Area<'a> {
    content: Element<'a, Message>,
    role: Role,
}

#[derive(Debug, Default)]
struct State {
    /// Only used by handles.
    press: Option<Press>,
    /// A row was pressed with a key held, and this is what that selects once it's let go.
    pick: Option<Reach>,
}

#[derive(Debug, Clone, Copy)]
struct Press {
    origin: Point,
    /// Moved past the threshold: this is a drag, not a click.
    active: bool,
}

impl Widget<Message, Theme, Renderer> for Area<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        let mut content_cursor = cursor;
        let mut picking = false;
        match (&self.role, event) {
            (
                Role::Handle { .. },
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            ) => {
                state.press = cursor.position_over(bounds).map(|origin| Press {
                    origin,
                    active: false,
                });
            }
            (Role::Handle { target, .. }, iced::Event::Mouse(mouse::Event::CursorMoved { .. })) => {
                if let Some(press) = &mut state.press
                    && !press.active
                    && let Some(at) = cursor.land().position()
                    && at.distance(press.origin) > THRESHOLD
                {
                    press.active = true;
                    shell.publish(Message::Drag(Event::Start(target.clone())));
                }
            }
            (
                Role::Handle { click, .. },
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ) => match state.press.take() {
                Some(press) if press.active => {
                    // What was pressed must not take this release as a click.
                    content_cursor = mouse::Cursor::Unavailable;
                }
                Some(_) if cursor.is_over(bounds) => {
                    if let Some(click) = click {
                        shell.publish(click.as_ref().clone());
                    }
                }
                _ => {}
            },
            (
                Role::Row { held, .. },
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            ) => {
                state.pick = held.reach().filter(|_| cursor.is_over(bounds));
                if state.pick.is_some() {
                    content_cursor = mouse::Cursor::Unavailable;
                    picking = true;
                }
            }
            (
                Role::Row { target, .. },
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ) => {
                // After a drag, what's around this row hides the pointer from it.
                if let Some(reach) = state.pick.take()
                    && cursor.is_over(bounds)
                {
                    shell.publish(Message::Pick(target.as_ref().clone(), reach));
                }
            }
            (
                Role::Playlist { id, .. },
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ) if cursor.is_over(bounds) => {
                shell.publish(Message::Drag(Event::Drop(id.clone())));
            }
            (
                Role::Edges { active: true },
                iced::Event::Mouse(mouse::Event::CursorMoved { .. }),
            ) => {
                let speed = cursor.land().position_over(bounds).map_or(0.0, |at| {
                    reorder::edge_speed(at.y - bounds.y, bounds.height)
                });
                shell.publish(Message::Drag(Event::Playlists { speed }));
            }
            _ => {}
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            content_cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if picking {
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        if state.press.is_some_and(|press| press.active) {
            return mouse::Interaction::Grabbing;
        }
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        if matches!(self.role, Role::Playlist { lit: true, .. }) && cursor.is_over(layout.bounds())
        {
            highlight(renderer, layout.bounds());
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
