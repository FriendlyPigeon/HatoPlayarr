//! The side bar's panels (queue, lyrics, suggestions), stacked on top of each other. Dragging a
//! panel's title bar moves it, clicking the title bar folds it, and dragging the line between
//! two open panels makes one taller and the other shorter. Dragging the side bar's left edge
//! changes its width.
//!
//! [`SidePanel`] is the layout as saved in the settings, and [`stack`] the widget that shows it.
//! The widget keeps its children in a fixed order whatever order they're shown in, and keeps
//! folded ones too, so a panel's scroll position survives being moved and folded.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Renderer as _, Shell, Widget, mouse, overlay, renderer};
use iced::keyboard::{self, key::Named};
use iced::{Border, Color, Element, Length, Point, Rectangle, Renderer, Shadow, Size, Theme};
use iced::{Fill, Vector};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::app::Message;
use crate::reorder;
use crate::theme;

/// The height of a panel's title bar.
pub const TITLE_HEIGHT: f32 = 36.0;
/// An open panel isn't made shorter than this, below its title bar, while there's room.
const MIN_HEIGHT: f32 = 96.0;
/// How wide the side bar is until it's changed.
const WIDTH: f32 = 360.0;
/// The side bar isn't made narrower than this.
const MIN_WIDTH: f32 = 280.0;
/// The page beside the side bar keeps at least this much room, if the window has it.
const PAGE_WIDTH: f32 = 480.0;
/// How far from the line between two panels it can be grabbed.
const GRAB: f32 = 4.0;
/// How far inside the side bar its left edge can be grabbed. Only inside: the page's scrollbar
/// is right on the other side.
const EDGE: f32 = 6.0;
/// How far the pointer moves with the button held before a press becomes a drag.
const THRESHOLD: f32 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Queue,
    Lyrics,
    Suggestions,
}

impl Panel {
    pub const ALL: [Panel; 3] = [Panel::Queue, Panel::Lyrics, Panel::Suggestions];

    /// What the settings file calls it.
    fn name(self) -> &'static str {
        match self {
            Panel::Queue => "queue",
            Panel::Lyrics => "lyrics",
            Panel::Suggestions => "suggestions",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|panel| panel.name() == name)
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// How the panels are laid out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "Saved", into = "Saved")]
pub struct SidePanel {
    /// From top to bottom.
    order: [Panel; 3],
    folded: [bool; 3],
    /// How tall the panels are compared to each other, when open.
    heights: [f64; 3],
    /// How wide the side bar is, in a window with room for that.
    width: f32,
}

impl Default for SidePanel {
    fn default() -> Self {
        Self {
            order: Panel::ALL,
            folded: Panel::ALL.map(|panel| panel == Panel::Suggestions),
            heights: [1.0; 3],
            width: WIDTH,
        }
    }
}

/// [`SidePanel`] in the settings file. Anyone can edit that, so anything may be missing, unknown
/// or there twice.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    width: f32,
    order: Vec<String>,
    folded: Vec<String>,
    heights: BTreeMap<String, f64>,
}

impl Default for Saved {
    fn default() -> Self {
        SidePanel::default().into()
    }
}

impl From<SidePanel> for Saved {
    fn from(panels: SidePanel) -> Self {
        let name = |panel: Panel| panel.name().to_owned();
        Self {
            width: panels.width,
            order: panels.order.map(name).into(),
            folded: panels
                .order
                .into_iter()
                .filter(|panel| panels.is_folded(*panel))
                .map(name)
                .collect(),
            heights: Panel::ALL
                .map(|panel| (name(panel), panels.heights[panel.index()]))
                .into(),
        }
    }
}

impl From<Saved> for SidePanel {
    fn from(saved: Saved) -> Self {
        let mut order = Vec::new();
        let named = saved.order.iter().filter_map(|name| Panel::from_name(name));
        for panel in named.chain(Panel::ALL) {
            if !order.contains(&panel) {
                order.push(panel);
            }
        }
        let height = |panel: Panel| {
            let height = saved.heights.get(panel.name()).copied();
            height
                .filter(|height| (0.01..=100.0).contains(height))
                .unwrap_or(1.0)
        };
        Self {
            order: order.try_into().unwrap_or(Panel::ALL),
            folded: Panel::ALL.map(|panel| saved.folded.iter().any(|name| name == panel.name())),
            heights: Panel::ALL.map(height),
            width: if (MIN_WIDTH..=10_000.0).contains(&saved.width) {
                saved.width
            } else {
                WIDTH
            },
        }
    }
}

impl SidePanel {
    pub fn is_folded(&self, panel: Panel) -> bool {
        self.folded[panel.index()]
    }

    pub fn fold(&mut self, panel: Panel, folded: bool) {
        self.folded[panel.index()] = folded;
    }

    /// Put `panel` at `to`, counted from the top with it taken out.
    pub fn move_to(&mut self, panel: Panel, to: usize) {
        let mut order: Vec<_> = self.order.into();
        if let Some(from) = order.iter().position(|p| *p == panel) {
            reorder::move_item(&mut order, from, to);
        }
        self.order = order.try_into().unwrap_or(self.order);
    }

    /// Make the open panels this tall compared to each other. The folded ones keep their
    /// height compared to the open ones together.
    pub fn resize(&mut self, open: &[(Panel, f32)]) {
        let before: f64 = open.iter().map(|(p, _)| self.heights[p.index()]).sum();
        let pixels: f64 = open.iter().map(|(_, height)| f64::from(*height)).sum();
        if pixels <= 0.0 {
            return;
        }
        for (panel, height) in open {
            // Three decimals are less than a pixel, and easy on the eye in the settings file.
            let height = f64::from(*height) / pixels * before;
            self.heights[panel.index()] = (height * 1000.0).round() / 1000.0;
        }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width.max(MIN_WIDTH);
    }

    /// Where everything goes in a side bar `height` tall.
    fn arrange(&self, height: f32) -> Arrangement {
        let open = self.order.into_iter().filter(|p| !self.is_folded(*p));
        let shares: Vec<f32> = open
            .map(|panel| self.heights[panel.index()] as f32)
            .collect();
        let room = (height - TITLE_HEIGHT * self.order.len() as f32).max(0.0);
        let mut heights = share_out(room, &shares).into_iter();
        let mut top = 0.0;
        Arrangement(self.order.map(|panel| {
            let body = if self.is_folded(panel) {
                None
            } else {
                heights.next()
            };
            let placed = Placed { panel, top, body };
            top += placed.height();
            placed
        }))
    }
}

/// Split `room` into heights in proportion to `shares`, none below [`MIN_HEIGHT`] if possible,
/// on whole pixels.
fn share_out(room: f32, shares: &[f32]) -> Vec<f32> {
    let count = shares.len() as f32;
    if room <= MIN_HEIGHT * count {
        return vec![room / count; shares.len()];
    }
    // Whoever would come out too short gets the minimum, and the others share the rest.
    let mut short = vec![false; shares.len()];
    let heights = loop {
        let fixed = short.iter().filter(|short| **short).count() as f32 * MIN_HEIGHT;
        let shared: f32 = shares
            .iter()
            .zip(&short)
            .filter_map(|(share, short)| (!short).then_some(share))
            .sum();
        let heights: Vec<f32> = shares
            .iter()
            .zip(&short)
            .map(|(share, short)| {
                if *short {
                    MIN_HEIGHT
                } else {
                    (room - fixed) * share / shared
                }
            })
            .collect();
        let shorter: Vec<bool> = heights.iter().map(|height| *height <= MIN_HEIGHT).collect();
        if shorter == short || shorter.iter().all(|short| *short) {
            break heights;
        }
        short = shorter;
    };
    let mut end = 0.0_f32;
    heights
        .iter()
        .map(|height| {
            let start = end.round();
            end += height;
            end.round() - start
        })
        .collect()
}

/// A panel's place in the side bar.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Placed {
    panel: Panel,
    top: f32,
    /// How tall it is below the title bar; `None` when it's folded.
    body: Option<f32>,
}

impl Placed {
    fn height(&self) -> f32 {
        TITLE_HEIGHT + self.body.unwrap_or(0.0)
    }
}

/// The panels from top to bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Arrangement([Placed; 3]);

/// What's under the pointer, other than a panel's content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spot {
    Title(Panel),
    /// The line above panel number `below` that moves when dragged.
    Line {
        below: usize,
    },
    /// The side bar's left edge.
    Edge,
}

impl Arrangement {
    fn position_of(&self, panel: Panel) -> usize {
        self.0.iter().position(|p| p.panel == panel).unwrap_or(0)
    }

    /// The open panels directly above and below the line over panel number `below`, which are
    /// the ones that change when it's dragged.
    fn around(&self, below: usize) -> Option<(usize, usize)> {
        let open = |i: &usize| self.0[*i].body.is_some();
        Some((
            (0..below).rev().find(open)?,
            (below..self.0.len()).find(open)?,
        ))
    }

    fn spot(&self, y: f32) -> Option<Spot> {
        let line = (1..self.0.len())
            .find(|i| (y - self.0[*i].top).abs() <= GRAB && self.around(*i).is_some());
        if let Some(below) = line {
            return Some(Spot::Line { below });
        }
        self.0
            .iter()
            .find(|placed| (placed.top..placed.top + TITLE_HEIGHT).contains(&y))
            .map(|placed| Spot::Title(placed.panel))
    }

    /// The gap a panel dropped at `y` lands in: over the top half of a panel means above it.
    fn gap_at(&self, y: f32) -> usize {
        self.0
            .iter()
            .filter(|placed| placed.top + placed.height() / 2.0 <= y)
            .count()
    }

    fn top_of(&self, gap: usize) -> f32 {
        self.0.get(gap).map_or_else(
            || self.0[self.0.len() - 1].top + self.0[self.0.len() - 1].height(),
            |placed| placed.top,
        )
    }

    /// Where a panel ends up when dropped at `y`, counted with it taken out. `None` when it
    /// wouldn't move.
    fn destination(&self, panel: Panel, y: f32) -> Option<usize> {
        let moves = reorder::moves(&[self.position_of(panel)], self.gap_at(y));
        moves.first().map(|(_, to)| *to)
    }

    /// The open panels' heights with the line above panel number `below` moved by `dy`.
    fn with_line_moved(&self, below: usize, dy: f32) -> Vec<(Panel, f32)> {
        let mut heights = self.0.map(|placed| placed.body);
        if let Some((above, below)) = self.around(below)
            && let (Some(upper), Some(lower)) = (heights[above], heights[below])
        {
            let both = upper + lower;
            let least = MIN_HEIGHT.min(both / 2.0);
            let upper = (upper + dy).clamp(least, both - least);
            heights[above] = Some(upper);
            heights[below] = Some(both - upper);
        }
        self.0
            .iter()
            .zip(heights)
            .filter_map(|(placed, height)| Some((placed.panel, height?)))
            .collect()
    }
}

#[derive(Debug, Clone)]
pub enum Event {
    /// A title bar was clicked.
    Toggle(Panel),
    /// A panel was dropped at `to`, counted from the top with it taken out.
    Move { panel: Panel, to: usize },
    /// The open panels' new heights, while the line between two is dragged.
    Resize(Vec<(Panel, f32)>),
    /// The side bar's new width, while its left edge is dragged.
    Widen(f32),
    /// The line or the edge was let go.
    Resized,
}

/// The panels, laid out as `side` says: as wide as that, and as tall as there's room. `panels`
/// gives each one's title and content. With `still`, something else is being dragged, so title bars don't light
/// up under the pointer.
pub fn stack<'a>(
    side: &'a SidePanel,
    still: bool,
    panels: impl Fn(Panel) -> (Element<'a, Message>, Element<'a, Message>),
) -> Element<'a, Message> {
    Element::new(Stack {
        side,
        still,
        children: Panel::ALL
            .into_iter()
            .flat_map(|panel| <[_; 2]>::from(panels(panel)))
            .collect(),
    })
}

struct Stack<'a> {
    side: &'a SidePanel,
    still: bool,
    /// Every panel's title and content, in the order of [`Panel::ALL`].
    children: Vec<Element<'a, Message>>,
}

fn title(panel: Panel) -> usize {
    panel.index() * 2
}

fn content(panel: Panel) -> usize {
    panel.index() * 2 + 1
}

/// Whether a child is laid out at all: a folded panel's content isn't.
fn shown(side: &SidePanel, child: usize) -> bool {
    Panel::ALL
        .into_iter()
        .all(|panel| child != content(panel) || !side.is_folded(panel))
}

#[derive(Debug, Default)]
struct State {
    action: Option<Action>,
    hovered: Option<Spot>,
    /// How wide the side bar can be in this window.
    widest: f32,
}

#[derive(Debug, Clone)]
enum Action {
    /// A title bar is pressed: a click unless the pointer moves.
    Press {
        panel: Panel,
        origin: Point,
    },
    Drag {
        panel: Panel,
        origin: Point,
    },
    Resize {
        below: usize,
        origin: Point,
        /// How it was before, which the pointer's movement is added to.
        before: Arrangement,
    },
    Widen {
        origin: Point,
        /// How wide it was on screen, which the pointer's movement is added to.
        from: f32,
        /// How wide it was meant to be, which is more when the window is too small for it.
        before: f32,
    },
}

/// How wide the side bar can be with `room` for it and the page together.
fn widest(room: f32) -> f32 {
    (room - PAGE_WIDTH).max(MIN_WIDTH)
}

impl Stack<'_> {
    fn arrange(&self, bounds: Rectangle) -> Arrangement {
        self.side.arrange(bounds.height)
    }

    /// What of ours is under the pointer.
    fn spot(&self, bounds: Rectangle, cursor: mouse::Cursor) -> Option<Spot> {
        let at = cursor.position_over(bounds).filter(|_| !self.still)?;
        if at.x - bounds.x < EDGE {
            return Some(Spot::Edge);
        }
        self.arrange(bounds).spot(at.y - bounds.y)
    }

    fn publish(shell: &mut Shell<'_, Message>, event: Event) {
        shell.publish(Message::Panels(event));
    }
}

impl Widget<Message, Theme, Renderer> for Stack<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.side.width), Fill)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let room = limits.max();
        let widest = widest(room.width);
        tree.state.downcast_mut::<State>().widest = widest;
        let size = Size::new(self.side.width.min(widest).min(room.width), room.height);
        let mut nodes = vec![layout::Node::default(); self.children.len()];
        for placed in self.side.arrange(size.height).0 {
            let mut place = |child: usize, y: f32, height: f32| {
                let limits = layout::Limits::new(Size::ZERO, Size::new(size.width, height));
                nodes[child] = self.children[child]
                    .as_widget_mut()
                    .layout(&mut tree.children[child], renderer, &limits)
                    .move_to(Point::new(0.0, y));
            };
            place(title(placed.panel), placed.top, TITLE_HEIGHT);
            if let Some(height) = placed.body {
                place(content(placed.panel), placed.top + TITLE_HEIGHT, height);
            }
        }
        layout::Node::with_children(size, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for (i, layout) in layout.children().enumerate() {
                if shown(self.side, i) {
                    self.children[i].as_widget_mut().operate(
                        &mut tree.children[i],
                        layout,
                        renderer,
                        operation,
                    );
                }
            }
        });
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
        let arrangement = self.arrange(bounds);
        let state = tree.state.downcast_mut::<State>();
        let spot = self.spot(bounds, cursor);

        match event {
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let (Some(spot), Some(origin)) = (spot, cursor.position()) {
                    state.action = Some(match spot {
                        Spot::Title(panel) => Action::Press { panel, origin },
                        Spot::Line { below } => Action::Resize {
                            below,
                            origin,
                            before: arrangement,
                        },
                        Spot::Edge => Action::Widen {
                            origin,
                            from: bounds.width,
                            before: self.side.width,
                        },
                    });
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
            }
            // Follow the pointer anywhere in the window, even over other layers.
            iced::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let at = cursor.land().position();
                match (&state.action, at) {
                    (Some(Action::Press { panel, origin }), Some(at))
                        if at.distance(*origin) > THRESHOLD =>
                    {
                        state.action = Some(Action::Drag {
                            panel: *panel,
                            origin: *origin,
                        });
                        shell.request_redraw();
                    }
                    (Some(Action::Drag { .. }), _) => shell.request_redraw(),
                    (
                        Some(Action::Resize {
                            below,
                            origin,
                            before,
                        }),
                        Some(at),
                    ) => {
                        let heights = before.with_line_moved(*below, at.y - origin.y);
                        Self::publish(shell, Event::Resize(heights));
                    }
                    (Some(Action::Widen { origin, from, .. }), Some(at)) => {
                        let width = (from + origin.x - at.x).round();
                        let width = width.min(state.widest).max(MIN_WIDTH);
                        if width != self.side.width {
                            Self::publish(shell, Event::Widen(width));
                        }
                    }
                    _ => {}
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if let Some(action) = state.action.take() {
                    match action {
                        Action::Press { panel, .. } => {
                            if spot == Some(Spot::Title(panel)) {
                                Self::publish(shell, Event::Toggle(panel));
                            }
                        }
                        Action::Drag { panel, .. } => {
                            let to = cursor
                                .land()
                                .position()
                                .filter(|at| bounds.contains(*at))
                                .and_then(|at| arrangement.destination(panel, at.y - bounds.y));
                            if let Some(to) = to {
                                Self::publish(shell, Event::Move { panel, to });
                            }
                        }
                        Action::Resize { .. } | Action::Widen { .. } => {
                            Self::publish(shell, Event::Resized);
                        }
                    }
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
            }
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(Named::Escape),
                ..
            }) => {
                if let Some(action) = state.action.take() {
                    match action {
                        Action::Resize { below, before, .. } => {
                            let heights = before.with_line_moved(below, 0.0);
                            Self::publish(shell, Event::Resize(heights));
                        }
                        Action::Widen { before, .. } => {
                            Self::publish(shell, Event::Widen(before));
                        }
                        Action::Press { .. } | Action::Drag { .. } => {}
                    }
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
            }
            _ => {}
        }
        if state.hovered != spot {
            state.hovered = spot;
            shell.request_redraw();
        }

        // Nothing in a panel lights up while something is dragged over it.
        let cursor = match state.action {
            Some(_) => mouse::Cursor::Unavailable,
            None => cursor,
        };
        for (i, layout) in layout.children().enumerate() {
            if shown(self.side, i) {
                self.children[i].as_widget_mut().update(
                    &mut tree.children[i],
                    event,
                    layout,
                    cursor,
                    renderer,
                    clipboard,
                    shell,
                    viewport,
                );
            }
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
        match state.action {
            Some(Action::Drag { .. }) => return mouse::Interaction::Grabbing,
            Some(Action::Resize { .. }) => return mouse::Interaction::ResizingVertically,
            Some(Action::Widen { .. }) => return mouse::Interaction::ResizingHorizontally,
            Some(Action::Press { .. }) | None => {}
        }
        match self.spot(layout.bounds(), cursor) {
            Some(Spot::Title(_)) => mouse::Interaction::Pointer,
            Some(Spot::Line { .. }) => mouse::Interaction::ResizingVertically,
            Some(Spot::Edge) => mouse::Interaction::ResizingHorizontally,
            None => layout
                .children()
                .enumerate()
                .filter(|(i, _)| shown(self.side, *i))
                .map(|(i, layout)| {
                    self.children[i].as_widget().mouse_interaction(
                        &tree.children[i],
                        layout,
                        cursor,
                        viewport,
                        renderer,
                    )
                })
                .max()
                .unwrap_or_default(),
        }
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
        let bounds = layout.bounds();
        let arrangement = self.arrange(bounds);
        let state = tree.state.downcast_ref::<State>();
        let layouts: Vec<_> = layout.children().collect();
        let across = |top: f32, height: f32| Rectangle {
            y: bounds.y + top,
            height,
            ..bounds
        };
        let inner_cursor = match state.action {
            Some(_) => mouse::Cursor::Unavailable,
            None => cursor,
        };

        for placed in arrangement.0 {
            let lit = match &state.action {
                Some(Action::Press { panel, .. }) => *panel == placed.panel,
                Some(_) => false,
                None => !self.still && state.hovered == Some(Spot::Title(placed.panel)),
            };
            let bar = across(placed.top, TITLE_HEIGHT);
            fill(renderer, bar, theme::panel_title(lit));
            if placed.top > 0.0 {
                // Tells the title bars of folded panels apart.
                fill(renderer, across(placed.top, 1.0), theme::BACKGROUND);
            }
            let i = title(placed.panel);
            self.children[i].as_widget().draw(
                &tree.children[i],
                renderer,
                theme,
                style,
                layouts[i],
                inner_cursor,
                viewport,
            );
            if let Some(height) = placed.body {
                let i = content(placed.panel);
                let area = across(placed.top + TITLE_HEIGHT, height);
                renderer.with_layer(area, |renderer| {
                    self.children[i].as_widget().draw(
                        &tree.children[i],
                        renderer,
                        theme,
                        style,
                        layouts[i],
                        inner_cursor,
                        &area,
                    );
                });
            }
        }

        // The line or edge that would move, or is moving.
        let line = match (&state.action, state.hovered) {
            (Some(Action::Resize { below, .. }), _) => Some(Spot::Line { below: *below }),
            (Some(Action::Widen { .. }), _) => Some(Spot::Edge),
            (None, hovered) if !self.still => hovered,
            _ => None,
        };
        let line = match line {
            Some(Spot::Line { below }) => Some(across(arrangement.0[below].top - 1.0, 2.0)),
            Some(Spot::Edge) => Some(Rectangle {
                width: 2.0,
                ..bounds
            }),
            Some(Spot::Title(_)) | None => None,
        };
        if let Some(line) = line {
            renderer.with_layer(bounds, |renderer| fill(renderer, line, theme::ACCENT));
        }

        let Some(Action::Drag { panel, origin }) = &state.action else {
            return;
        };
        let placed = arrangement.0[arrangement.position_of(*panel)];
        renderer.with_layer(bounds, |renderer| {
            let dim = Color {
                a: 0.6,
                ..theme::BACKGROUND
            };
            fill(renderer, across(placed.top, placed.height()), dim);
        });
        // The title bar follows the pointer.
        let Some(at) = cursor.land().position() else {
            return;
        };
        renderer.with_layer(bounds, |renderer| {
            renderer.with_translation(Vector::new(0.0, at.y - origin.y), |renderer| {
                let bar = across(placed.top, TITLE_HEIGHT);
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: bar,
                        border: Border {
                            radius: theme::RADIUS.into(),
                            ..Border::default()
                        },
                        shadow: Shadow {
                            color: Color {
                                a: 0.5,
                                ..Color::BLACK
                            },
                            offset: Vector::new(0.0, 4.0),
                            blur_radius: 12.0,
                        },
                        snap: true,
                    },
                    theme::panel_title(true),
                );
                let i = title(*panel);
                self.children[i].as_widget().draw(
                    &tree.children[i],
                    renderer,
                    theme,
                    style,
                    layouts[i],
                    mouse::Cursor::Unavailable,
                    &bar,
                );
            });
        });
        // Mark the gap it would land in, whole even at the very top and bottom.
        let y = at.y - bounds.y;
        if bounds.contains(at) && arrangement.destination(*panel, y).is_some() {
            let top = arrangement.top_of(arrangement.gap_at(y)) - 1.0;
            let line = across(top.clamp(0.0, bounds.height - 2.0), 2.0);
            renderer.with_layer(bounds, |renderer| fill(renderer, line, theme::ACCENT));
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
        let side = self.side;
        let overlays: Vec<_> = self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
            .enumerate()
            .filter(|(i, _)| shown(side, *i))
            .filter_map(|(_, ((child, tree), layout))| {
                child
                    .as_widget_mut()
                    .overlay(tree, layout, renderer, viewport, translation)
            })
            .collect();
        (!overlays.is_empty()).then(|| overlay::Group::with_children(overlays).overlay())
    }
}

fn fill(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
    renderer.fill_quad(
        renderer::Quad {
            bounds,
            snap: true,
            ..renderer::Quad::default()
        },
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use Panel::{Lyrics, Queue, Suggestions};

    fn heights(side: &SidePanel, height: f32) -> [Option<f32>; 3] {
        side.arrange(height).0.map(|placed| placed.body)
    }

    fn order(side: &SidePanel) -> [Panel; 3] {
        side.arrange(1000.0).0.map(|placed| placed.panel)
    }

    fn all_open() -> SidePanel {
        SidePanel {
            folded: [false; 3],
            ..SidePanel::default()
        }
    }

    #[test]
    fn open_panels_share_the_room() {
        let mut side = SidePanel::default();
        // 772 is what's above the player bar at the app's first window size.
        assert_eq!(heights(&side, 772.0), [Some(332.0), Some(332.0), None]);
        side.fold(Lyrics, true);
        assert_eq!(heights(&side, 772.0), [Some(664.0), None, None]);
        side.fold(Queue, true);
        assert_eq!(heights(&side, 772.0), [None, None, None]);

        // Whole pixels that still add up.
        let thirds = heights(&all_open(), 1000.0).map(Option::unwrap);
        assert_eq!(thirds.iter().sum::<f32>(), 892.0);
        assert!(thirds.iter().all(|height| height.fract() == 0.0));
        // Not even room for the titles.
        assert_eq!(heights(&all_open(), 50.0), [Some(0.0); 3]);
    }

    #[test]
    fn short_panels_keep_a_minimum() {
        let mut side = all_open();
        side.heights = [10.0, 0.1, 10.0];
        assert_eq!(
            heights(&side, 1008.0),
            [Some(402.0), Some(MIN_HEIGHT), Some(402.0)]
        );
        // Too little room for that: everyone gets the same.
        assert_eq!(heights(&side, 258.0), [Some(50.0); 3]);
    }

    #[test]
    fn dropping_a_panel() {
        // Queue 0..368, lyrics 368..736, suggestions 736..772.
        let mut side = SidePanel::default();
        let at = side.arrange(772.0);
        assert_eq!(at.destination(Queue, 100.0), None);
        assert_eq!(at.destination(Queue, 500.0), None, "still above the lyrics");
        assert_eq!(at.destination(Queue, 600.0), Some(1));
        assert_eq!(at.destination(Queue, 770.0), Some(2));
        assert_eq!(at.destination(Suggestions, 10.0), Some(0));
        assert_eq!(at.top_of(at.gap_at(600.0)), 736.0);
        assert_eq!(at.top_of(at.gap_at(770.0)), 772.0);

        side.move_to(Queue, 1);
        assert_eq!(order(&side), [Lyrics, Queue, Suggestions]);
        side.move_to(Suggestions, 0);
        assert_eq!(order(&side), [Suggestions, Lyrics, Queue]);
        side.move_to(Suggestions, 2);
        assert_eq!(order(&side), [Lyrics, Queue, Suggestions]);
    }

    #[test]
    fn whats_under_the_pointer() {
        let mut side = SidePanel::default();
        let at = side.arrange(772.0);
        assert_eq!(at.spot(2.0), Some(Spot::Title(Queue)));
        assert_eq!(at.spot(200.0), None);
        // A few pixels either side of the line between two open panels.
        assert_eq!(at.spot(365.0), Some(Spot::Line { below: 1 }));
        assert_eq!(at.spot(371.0), Some(Spot::Line { below: 1 }));
        assert_eq!(at.spot(380.0), Some(Spot::Title(Lyrics)));
        // Nothing open below that line.
        assert_eq!(at.spot(737.0), Some(Spot::Title(Suggestions)));

        // With a folded panel between two open ones, both its edges resize those two.
        side.move_to(Suggestions, 1);
        let at = side.arrange(772.0);
        assert_eq!(at.around(1), Some((0, 2)));
        assert_eq!(at.around(2), Some((0, 2)));
    }

    #[test]
    fn moving_the_line_between_panels() {
        let mut side = all_open();
        let before = side.arrange(1008.0);
        let moved = before.with_line_moved(1, 50.0);
        assert_eq!(
            moved,
            [(Queue, 350.0), (Lyrics, 250.0), (Suggestions, 300.0)]
        );
        side.resize(&moved);
        assert_eq!(
            heights(&side, 1008.0),
            [Some(350.0), Some(250.0), Some(300.0)],
            "the third one doesn't change"
        );
        // As far as it goes.
        let far = before.with_line_moved(1, 9000.0);
        assert_eq!(far[..2], [(Queue, 504.0), (Lyrics, MIN_HEIGHT)]);
        let up = before.with_line_moved(2, -9000.0);
        assert_eq!(up[1..], [(Lyrics, MIN_HEIGHT), (Suggestions, 504.0)]);

        // Folding and unfolding brings the same heights back.
        side.fold(Suggestions, true);
        side.fold(Suggestions, false);
        assert_eq!(heights(&side, 1008.0)[2], Some(300.0));
    }

    #[test]
    fn the_layout_survives_the_settings_file() {
        let mut side = SidePanel::default();
        side.move_to(Lyrics, 0);
        side.fold(Suggestions, false);
        side.fold(Queue, true);
        side.resize(&[(Lyrics, 200.0), (Suggestions, 431.0)]);
        side.set_width(451.0);
        let text = toml::to_string_pretty(&side).unwrap();
        assert_eq!(toml::from_str::<SidePanel>(&text).unwrap(), side, "{text}");
    }

    #[test]
    fn a_damaged_layout_is_repaired() {
        let read = |text: &str| toml::from_str::<SidePanel>(text).unwrap();
        assert_eq!(read(""), SidePanel::default());

        let side = read(
            "width = 3\norder = [\"lyrics\", \"visualizer\", \"lyrics\"]\nfolded = []\n\
             [heights]\nqueue = -3\nlyrics = nan\nsuggestions = 2.5\nother = 1",
        );
        assert_eq!(order(&side), [Lyrics, Queue, Suggestions]);
        assert_eq!(side.folded, [false; 3]);
        assert_eq!(side.heights, [1.0, 1.0, 2.5]);
        assert_eq!(side.width, WIDTH);
        assert_eq!(read("width = nan").width, WIDTH);
        assert_eq!(read("width = 500").width, 500.0);
    }

    #[test]
    fn the_page_keeps_some_room() {
        // Beside the navigation in the app's first window size.
        assert_eq!(widest(1100.0), 620.0);
        // Too small for both: the side bar stays usable.
        assert_eq!(widest(600.0), MIN_WIDTH);

        let mut side = SidePanel::default();
        side.set_width(10.0);
        assert_eq!(side.width, MIN_WIDTH);
    }
}
