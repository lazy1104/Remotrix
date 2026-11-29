//! Drag surface for the custom title bar.
//!
//! `mouse_area` reports finger presses through the same `on_press` callback
//! it uses for the left mouse button, but every window drag API underneath
//! (`iced::window::drag` → `winit::Window::drag_window`) is mouse-only: on
//! Windows it posts `WM_NCLBUTTONDOWN(HTCAPTION)` and lets the system modal
//! loop track the mouse, on Wayland it reuses the last pointer button serial.
//! Touch gestures therefore have to be reported separately so the app can
//! move the window itself with `window::move_to`.

use iced::advanced::layout::{Limits, Node};
use iced::advanced::widget::{tree, Operation, Tree, Widget};
use iced::advanced::{mouse, overlay, renderer, Clipboard, Layout, Shell};
use iced::{touch, Element, Event, Length, Point, Rectangle, Size, Vector};

type TouchPressFn<'a, Message> = Box<dyn Fn(touch::Finger, Point) -> Message + 'a>;
type TouchEndFn<'a, Message> = Box<dyn Fn(touch::Finger) -> Message + 'a>;

/// Wraps content with a hit area that distinguishes mouse presses from
/// touch presses and keeps tracking a finger after it leaves the bounds.
pub struct DragArea<'a, Message> {
    content: Element<'a, Message>,
    on_mouse_press: Option<Message>,
    on_touch_press: Option<TouchPressFn<'a, Message>>,
    on_touch_move: Option<TouchPressFn<'a, Message>>,
    on_touch_end: Option<TouchEndFn<'a, Message>>,
}

#[derive(Debug, Default)]
struct DragState {
    finger: Option<touch::Finger>,
}

pub fn drag_area<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
) -> DragArea<'a, Message> {
    DragArea {
        content: content.into(),
        on_mouse_press: None,
        on_touch_press: None,
        on_touch_move: None,
        on_touch_end: None,
    }
}

impl<'a, Message> DragArea<'a, Message> {
    /// Message emitted for a left button press; the platform window drag is
    /// started by the parent in response.
    pub fn on_mouse_press(mut self, message: Message) -> Self {
        self.on_mouse_press = Some(message);
        self
    }

    /// Called with the finger and its position when a touch starts inside
    /// the bounds.
    pub fn on_touch_press<F>(mut self, f: F) -> Self
    where
        F: Fn(touch::Finger, Point) -> Message + 'a,
    {
        self.on_touch_press = Some(Box::new(f));
        self
    }

    /// Called for every movement of the finger that started inside the
    /// bounds, even after it has left them.
    pub fn on_touch_move<F>(mut self, f: F) -> Self
    where
        F: Fn(touch::Finger, Point) -> Message + 'a,
    {
        self.on_touch_move = Some(Box::new(f));
        self
    }

    /// Called when the tracked finger is lifted or lost.
    pub fn on_touch_end<F>(mut self, f: F) -> Self
    where
        F: Fn(touch::Finger) -> Message + 'a,
    {
        self.on_touch_end = Some(Box::new(f));
        self
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for DragArea<'_, Message>
where
    Message: Clone,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<DragState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(DragState::default())
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.content]);
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &Limits) -> Node {
        let child = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        let size = child.size();
        Node::with_children(size, vec![child])
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let child = layout
            .children()
            .next()
            .expect("drag_area: content layout has no children");
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            child,
            cursor,
            viewport,
        );
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let child = layout
            .children()
            .next()
            .expect("drag_area: content layout has no children");
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            child,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );

        if shell.is_event_captured() {
            return;
        }

        let state = tree.state.downcast_mut::<DragState>();
        let bounds = layout.bounds();

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if cursor.is_over(bounds) =>
            {
                if let Some(message) = &self.on_mouse_press {
                    shell.publish(message.clone());
                    shell.capture_event();
                }
            }
            Event::Touch(touch::Event::FingerPressed { id, position }) => {
                if bounds.contains(*position) {
                    state.finger = Some(*id);
                    if let Some(f) = &self.on_touch_press {
                        shell.publish(f(*id, *position));
                    }
                    shell.capture_event();
                }
            }
            Event::Touch(touch::Event::FingerMoved { id, position })
                if state.finger == Some(*id) =>
            {
                if let Some(f) = &self.on_touch_move {
                    shell.publish(f(*id, *position));
                }
                shell.capture_event();
            }
            Event::Touch(
                touch::Event::FingerLifted { id, .. } | touch::Event::FingerLost { id, .. },
            ) if state.finger == Some(*id) => {
                state.finger = None;
                if let Some(f) = &self.on_touch_end {
                    shell.publish(f(*id));
                }
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let child = layout
            .children()
            .next()
            .expect("drag_area: content layout has no children");
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], child, renderer, operation);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let child = layout
            .children()
            .next()
            .expect("drag_area: content layout has no children");
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            child,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let child = layout
            .children()
            .next()
            .expect("drag_area: content layout has no children");
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            child,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message> From<DragArea<'a, Message>> for Element<'a, Message>
where
    Message: Clone + 'a,
{
    fn from(area: DragArea<'a, Message>) -> Self {
        Element::new(area)
    }
}
