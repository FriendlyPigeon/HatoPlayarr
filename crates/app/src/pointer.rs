//! Where a click happened, in window coordinates, for opening a menu there.
//!
//! Inside a scrollable, iced shifts the cursor by the scroll offset, so a row deep in a page
//! can't tell where on screen it was clicked. This wraps the whole window instead: on a
//! press it reports the position *before* passing the press on, so the report arrives ahead of
//! whatever the press opens (iced handles messages in the order they're published).
//!
//! It also reports where the pointer is during a drag, for the label that follows it, and the end of
//! every drag, once everything in the window had its chance to take what was dragged.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, mouse, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector};

use crate::drag::THRESHOLD;

/// Wrap `content`; every left or right press anywhere in it publishes `on_press(position)` first.
/// With `on_move`, so does every move. A left press that moved publishes `on_dropped` when it's let
/// go, after `content` has seen the release.
pub fn track<'a, Message, Theme, Renderer>(
    content: impl Into<Element<'a, Message, Theme, Renderer>>,
    on_press: fn(Point) -> Message,
    on_move: Option<fn(Point) -> Message>,
    on_dropped: Message,
) -> Element<'a, Message, Theme, Renderer>
where
    Message: Clone + 'a,
    Theme: 'a,
    Renderer: renderer::Renderer + 'a,
{
    Element::new(Tracker {
        content: content.into(),
        on_press,
        on_move,
        on_dropped,
    })
}

struct Tracker<'a, Message, Theme, Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    on_press: fn(Point) -> Message,
    on_move: Option<fn(Point) -> Message>,
    on_dropped: Message,
}

/// The left button, while it's held.
#[derive(Debug, Default)]
struct State {
    pressed: Option<Point>,
    moved: bool,
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Tracker<'_, Message, Theme, Renderer>
where
    Message: Clone,
    Renderer: renderer::Renderer,
{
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
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let mut dropped = false;
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(
                button @ (mouse::Button::Left | mouse::Button::Right),
            )) => {
                if *button == mouse::Button::Left {
                    state.pressed = cursor.land().position();
                    state.moved = false;
                }
                if let Some(position) = cursor.position() {
                    shell.publish((self.on_press)(position));
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(position) = cursor.land().position() {
                    state.moved |= state
                        .pressed
                        .is_some_and(|from| from.distance(position) > THRESHOLD);
                    if let Some(on_move) = self.on_move {
                        shell.publish(on_move(position));
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                dropped = state.pressed.take().is_some() && state.moved;
            }
            _ => {}
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if dropped {
            shell.publish(self.on_dropped.clone());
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
