//! Custom window title bar.
//!
//! Three segments: a left drag-area covering the sidebar width, a
//! centred drag-area with the app name, and a right cluster holding
//! minimise / maximise / close buttons. Only used when the OS decoration
//! is suppressed.

use iced::widget::{button, container, row, text};
use iced::{Alignment, Element, Length};

use crate::message::{Message, WindowCmd, WindowMsg};
use crate::ui::components::drag_area::drag_area;
use crate::ui::dims::*;
use crate::ui::dims::{CATEGORY_W, SIDEBAR_W};
use crate::ui::icon;
use crate::ui::theme;

/// Logical height of the title bar in pixels; consumed by the outer page
/// container to leave room for the bar at the top.
pub const BAR_HEIGHT: f32 = 38.0;

/// Default drag region: mouse presses start the native window drag, touch
/// presses are tracked by the app because `window::drag` only follows a
/// mouse.
fn drag_region<'a>() -> Element<'a, Message> {
    drag_area(
        container(text("").size(FONT_HIDDEN))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_mouse_press(Message::Window(WindowMsg::DragWindow))
    .on_touch_press(|finger, position| Message::Window(WindowMsg::TouchDragStart(finger, position)))
    .on_touch_move(|finger, position| Message::Window(WindowMsg::TouchDragMove(finger, position)))
    .on_touch_end(|finger| Message::Window(WindowMsg::TouchDragEnd(finger)))
    .into()
}

/// Build the title-bar element. `maximized` controls which icon the
/// maximise/restore button shows.
pub fn view<'a>(_theme: &iced::Theme, maximized: bool) -> Element<'a, Message> {
    let left_seg = container(drag_region())
        .width(Length::Fixed(SIDEBAR_W))
        .height(Length::Fill)
        .style(theme::style::sidebar_background);

    let mid_seg = container(drag_region())
        .width(Length::Fixed(CATEGORY_W))
        .height(Length::Fill)
        .style(theme::style::category_background);

    let min_btn = button(
        container(icon::minus().size(FONT_ICON).line_height(1.0))
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(Message::Window(WindowMsg::WindowAction(
        WindowCmd::Minimize,
    )))
    .padding(PADDING_NONE)
    .width(Length::Fixed(46.0))
    .height(Length::Fill)
    .style(theme::style::button::window_control(false));

    let max_icon = if maximized {
        icon::copy()
    } else {
        icon::square()
    };
    let max_btn = button(
        container(max_icon.size(FONT_ICON).line_height(1.0))
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(Message::Window(WindowMsg::WindowAction(
        WindowCmd::ToggleMaximize,
    )))
    .padding(PADDING_NONE)
    .width(Length::Fixed(46.0))
    .height(Length::Fill)
    .style(theme::style::button::window_control(false));

    let close_btn = button(
        container(icon::x().size(FONT_ICON).line_height(1.0))
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(Message::Window(WindowMsg::CloseRequested))
    .padding(PADDING_NONE)
    .width(Length::Fixed(46.0))
    .height(Length::Fill)
    .style(theme::style::button::window_control(true));

    let right_seg = container(
        row![]
            .push(
                container(drag_region())
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .push(min_btn)
            .push(max_btn)
            .push(close_btn)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::style::base_background);

    container(
        row![]
            .push(left_seg)
            .push(mid_seg)
            .push(right_seg)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(BAR_HEIGHT))
    .into()
}
