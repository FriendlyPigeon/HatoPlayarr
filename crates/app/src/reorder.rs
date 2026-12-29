//! Drag-to-reorder for the windowed song lists (the queue and playlist pages).
//!
//! [`zone`] wraps a list's scrollable from the outside, where coordinates aren't shifted by
//! scrolling, so the row under the pointer follows from the scroll offset and row height alone.
//! That works with lists that only build the rows on screen, and leaves the rows untouched: the
//! zone draws the dimmed row and the drop line itself.
//!
//! The press lives in the zone's widget state rather than the app's, so a press, drag and release
//! that arrive in one batch of events still pair up. The app hears when a drag starts, how fast to
//! auto-scroll, and where it was dropped. See [`crate::drag`] for dropping it outside the list.

use std::collections::HashSet;

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, mouse, overlay, renderer};
use iced::{
    Border, Color, Element, Length, Point, Rectangle, Renderer, Shadow, Size, Theme, Vector,
};
use music_core::SongId;

use crate::app::Message;
use crate::drag::{self, THRESHOLD};
use crate::router::PageId;
use crate::theme;

/// Bands at the top and bottom of a list that scroll it while dragging.
const EDGE: f32 = 48.0;
/// Auto-scroll speed with the pointer at the very edge, in pixels per frame.
const MAX_SPEED: f32 = 16.0;
/// Presses this close to a list's right edge are on its scrollbar, not a row.
const SCROLLBAR: f32 = 14.0;

/// Which list a drag belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListId {
    Queue,
    Page(PageId),
}

/// What's being dragged to another place in its list, checked again on drop since the list may
/// change meanwhile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moving {
    /// Queue items, by uid.
    Queue(HashSet<u64>),
    /// Songs on a playlist's page and where they are, from top to bottom.
    Songs(Vec<(usize, SongId)>),
}

#[derive(Debug, Clone)]
pub enum Event {
    /// A press on row `index` moved far enough to become a drag.
    Start {
        list: ListId,
        index: usize,
        at: Point,
    },
    /// The pointer moved during a drag: how fast to scroll the list.
    Edge { list: ListId, speed: f32 },
    /// What was dragged was let go in the list it's from: `slot` is the gap under the pointer.
    Drop { list: ListId, slot: usize },
    /// The button was let go over the queue with no row of its own held, whether or not something
    /// from elsewhere was dragged there.
    Insert { slot: usize },
}

/// How a list takes part in reordering.
#[derive(Debug, Clone)]
pub struct Options {
    pub list: ListId,
    /// Presses can start drags (false while an earlier move is still being saved).
    pub enabled: bool,
    /// The rows being dragged to another place in this list, from top to bottom.
    pub moving: Vec<usize>,
    /// Something from elsewhere is being dragged that can be dropped in this list.
    pub accepts: bool,
}

/// Where a list's rows are, as drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    /// Scroll offset of the list's content.
    pub scroll: f32,
    /// Content above the first row (a page header).
    pub header: f32,
    pub row_height: f32,
    pub count: usize,
    /// Horizontal padding around the rows.
    pub inset: f32,
}

impl Geometry {
    /// The row under `y`, measured from the top of the list's viewport.
    pub fn row_at(&self, y: f32) -> Option<usize> {
        let y = self.content_y(y);
        if y < 0.0 {
            return None;
        }
        let row = (y / self.row_height) as usize;
        (row < self.count).then_some(row)
    }

    /// The gap a drop at `y` lands in: 0 is before the first row, `count` after the last.
    /// Over the top half of a row means before it.
    pub fn slot_at(&self, y: f32) -> usize {
        let rows = self.content_y(y) / self.row_height + 0.5;
        (rows.max(0.0) as usize).min(self.count)
    }

    /// The top of row (or gap) `index`, measured from the top of the viewport.
    fn top_of(&self, index: usize) -> f32 {
        self.header + index as f32 * self.row_height - self.scroll
    }

    fn content_y(&self, y: f32) -> f32 {
        y + self.scroll - self.header
    }
}

/// How fast to auto-scroll with the pointer at `y` in a list `height` tall: faster nearer the
/// edge, negative upwards, zero outside the list.
pub fn edge_speed(y: f32, height: f32) -> f32 {
    let edge = EDGE.min(height / 4.0);
    if edge <= 0.0 || !(0.0..=height).contains(&y) {
        0.0
    } else if y < edge {
        -MAX_SPEED * (edge - y) / edge
    } else if y > height - edge {
        MAX_SPEED * (y - (height - edge)) / edge
    } else {
        0.0
    }
}

/// How to put `rows` (from top to bottom) together into gap `slot`, moving one after the other:
/// from where to where, counted with that one taken out (as Navidrome counts too). Nothing if
/// they're there already.
pub fn moves(rows: &[usize], slot: usize) -> Vec<(usize, usize)> {
    let (above, below) = rows.split_at(rows.partition_point(|row| *row < slot));
    // Starting next to the gap, so the others are still where they were when it's their turn.
    let down = above.iter().rev().enumerate();
    let up = below.iter().enumerate();
    down.map(|(done, from)| (*from, slot - 1 - done))
        .chain(up.map(|(done, from)| (*from, slot + done)))
        .filter(|(from, to)| from != to)
        .collect()
}

/// Move `items[from]` to `to`, counted with it taken out.
pub fn move_item<T>(items: &mut Vec<T>, from: usize, to: usize) {
    if from < items.len() {
        let item = items.remove(from);
        items.insert(to.min(items.len()), item);
    }
}

/// Make the rows of `list` (a scrollable laid out as `geometry` says) draggable.
pub fn zone<'a>(
    list: impl Into<Element<'a, Message>>,
    options: Options,
    geometry: Geometry,
) -> Element<'a, Message> {
    Element::new(Zone {
        content: list.into(),
        options,
        geometry,
    })
}

struct Zone<'a> {
    content: Element<'a, Message>,
    options: Options,
    geometry: Geometry,
}

#[derive(Debug, Default)]
struct State {
    press: Option<Press>,
}

#[derive(Debug, Clone, Copy)]
struct Press {
    origin: Point,
    index: usize,
    /// Moved past the threshold: this is a drag, not a click.
    active: bool,
}

impl Zone<'_> {
    fn publish(&self, shell: &mut Shell<'_, Message>, event: Event) {
        shell.publish(Message::Reorder(event));
    }

    /// The gap under the pointer, if it's over the list.
    fn slot_under(&self, cursor: mouse::Cursor, bounds: Rectangle) -> Option<usize> {
        let at = cursor.land().position().filter(|at| bounds.contains(*at))?;
        Some(self.geometry.slot_at(at.y - bounds.y))
    }
}

impl Widget<Message, Theme, Renderer> for Zone<'_> {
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
        let list = self.options.list;
        let state = tree.state.downcast_mut::<State>();
        let mut content_cursor = cursor;
        match event {
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                state.press = cursor
                    .position_over(bounds)
                    .filter(|at| self.options.enabled && at.x < bounds.x + bounds.width - SCROLLBAR)
                    .and_then(|at| {
                        let index = self.geometry.row_at(at.y - bounds.y)?;
                        Some(Press {
                            origin: at,
                            index,
                            active: false,
                        })
                    });
            }
            iced::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                // Track the pointer anywhere in the window, even over other layers.
                if let Some(at) = cursor.land().position() {
                    if let Some(press) = &mut state.press
                        && !press.active
                        && at.distance(press.origin) > THRESHOLD
                    {
                        press.active = true;
                        let index = press.index;
                        self.publish(shell, Event::Start { list, index, at });
                    }
                    if self.options.accepts || state.press.is_some_and(|press| press.active) {
                        let speed = if (bounds.x..=bounds.x + bounds.width).contains(&at.x) {
                            edge_speed(at.y - bounds.y, bounds.height)
                        } else {
                            0.0
                        };
                        self.publish(shell, Event::Edge { list, speed });
                    }
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let held = state.press.take().filter(|press| press.active);
                let slot = self.slot_under(cursor, bounds);
                match (held, slot) {
                    (Some(_), Some(slot)) => self.publish(shell, Event::Drop { list, slot }),
                    (None, Some(slot)) if list == ListId::Queue => {
                        self.publish(shell, Event::Insert { slot });
                    }
                    _ => {}
                }
                if held.is_some() {
                    // The row that was pressed must not take this release as a click.
                    content_cursor = mouse::Cursor::Unavailable;
                }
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

        let state = tree.state.downcast_ref::<State>();
        // The rows being moved, if they're from this list.
        let moving: &[usize] = match state.press {
            Some(press) if press.active => &self.options.moving,
            _ => &[],
        };
        if moving.is_empty() && !self.options.accepts {
            return;
        }
        let bounds = layout.bounds();
        let geometry = &self.geometry;
        let slot = self.slot_under(cursor, bounds);
        if geometry.count == 0 {
            if slot.is_some() {
                drag::highlight(renderer, bounds);
            }
            return;
        }
        let left = bounds.x + geometry.inset;
        let width = (bounds.width - 2.0 * geometry.inset).max(0.0);
        renderer.with_layer(bounds, |renderer| {
            // Dim the rows being moved, those of them that are on screen.
            for row in moving {
                let row = Rectangle {
                    x: left,
                    y: bounds.y + geometry.top_of(*row),
                    width,
                    height: geometry.row_height,
                };
                if row.intersects(&bounds) {
                    let dim = Color {
                        a: 0.6,
                        ..theme::BACKGROUND
                    };
                    fill(renderer, row, dim, theme::RADIUS);
                }
            }
            // Mark the gap they would land in.
            let Some(slot) = slot else {
                return;
            };
            if moving.is_empty() || !moves(moving, slot).is_empty() {
                // Centred on the gap, but kept whole at the list's very top and bottom.
                let y = (bounds.y + geometry.top_of(slot) - 1.0)
                    .clamp(bounds.y, bounds.y + bounds.height - 2.0);
                let line = Rectangle {
                    x: left,
                    y,
                    width,
                    height: 2.0,
                };
                fill(renderer, line, theme::ACCENT, 1.0);
            }
        });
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

fn fill(renderer: &mut Renderer, bounds: Rectangle, color: Color, radius: f32) {
    renderer.fill_quad(
        renderer::Quad {
            bounds,
            border: Border {
                radius: radius.into(),
                ..Border::default()
            },
            shadow: Shadow::default(),
            snap: true,
        },
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A playlist page: 248px header, 56px rows, scrolled 100px down.
    const PAGE: Geometry = Geometry {
        scroll: 100.0,
        header: 248.0,
        row_height: 56.0,
        count: 10,
        inset: 0.0,
    };

    #[test]
    fn rows_follow_the_header_and_scroll() {
        // The header ends 148px down the viewport.
        assert_eq!(PAGE.row_at(100.0), None, "over the header");
        assert_eq!(PAGE.row_at(148.0), Some(0));
        assert_eq!(PAGE.row_at(148.0 + 56.0 * 3.5), Some(3));
        assert_eq!(PAGE.row_at(148.0 + 56.0 * 10.0), None, "past the last row");
    }

    #[test]
    fn slots_split_rows_in_half() {
        let row_top = |i: f32| 148.0 + 56.0 * i;
        assert_eq!(
            PAGE.slot_at(row_top(2.0) + 10.0),
            2,
            "top half: before row 2"
        );
        assert_eq!(
            PAGE.slot_at(row_top(2.0) + 40.0),
            3,
            "bottom half: after it"
        );
        assert_eq!(PAGE.slot_at(0.0), 0, "over the header");
        assert_eq!(PAGE.slot_at(row_top(30.0)), 10, "past the end");
    }

    #[test]
    fn auto_scroll_only_near_the_edges() {
        assert_eq!(edge_speed(300.0, 600.0), 0.0);
        assert_eq!(edge_speed(0.0, 600.0), -MAX_SPEED);
        assert_eq!(edge_speed(600.0, 600.0), MAX_SPEED);
        let near = edge_speed(600.0 - 12.0, 600.0);
        assert!(near > 0.0 && near < MAX_SPEED, "{near}");
        assert_eq!(edge_speed(-5.0, 600.0), 0.0, "outside the list");
        assert_eq!(edge_speed(700.0, 600.0), 0.0, "outside the list");
    }

    #[test]
    fn moves_count_without_the_moved_item() {
        assert_eq!(moves(&[2], 2), [], "dropped where it was");
        assert_eq!(moves(&[2], 3), [], "dropped just after itself");
        assert_eq!(moves(&[2], 0), [(2, 0)]);
        assert_eq!(moves(&[0], 3), [(0, 2)], "before the old row 3");
        assert_eq!(moves(&[0], 4), [(0, 3)], "at the end of four");
        assert_eq!(moves(&[1, 2, 3], 2), [], "into their own middle");
        assert_eq!(moves(&[], 2), []);
    }

    #[test]
    fn several_moves_end_up_together_in_order() {
        let dropped = |rows: &[usize], slot: usize| -> String {
            let mut items: Vec<char> = "abcdefgh".chars().collect();
            for (from, to) in moves(rows, slot) {
                move_item(&mut items, from, to);
            }
            items.into_iter().collect()
        };
        assert_eq!(dropped(&[1, 3], 6), "acefbdgh");
        assert_eq!(dropped(&[4, 6, 7], 1), "aeghbcdf");
        assert_eq!(dropped(&[0, 2, 5, 7], 4), "bdacfheg");
        assert_eq!(dropped(&[2, 3, 6], 3), "abcdgefh", "next to one of them");
        assert_eq!(dropped(&[0, 1, 2], 8), "defghabc");
        assert_eq!(dropped(&[0, 1, 2, 3, 4, 5, 6, 7], 5), "abcdefgh");
    }
}
