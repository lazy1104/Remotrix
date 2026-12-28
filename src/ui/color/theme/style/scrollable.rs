use iced::widget::scrollable::{self, AutoScroll, Rail, Scroller};
use iced::{Border, Color, Shadow, Vector};
use std::time::Instant;

fn build(t: &iced::Theme, scroller_color: Color) -> scrollable::Style {
    let p = t.extended_palette();

    let scroller = Scroller {
        background: scroller_color.into(),
        border: Border {
            radius: super::super::RADIUS_BUTTON.into(),
            ..Default::default()
        },
    };

    let rail = Rail {
        background: None,
        border: Border::default(),
        scroller,
    };

    let auto_scroll = AutoScroll {
        background: p.background.base.color.into(),
        border: iced::border::rounded(u32::MAX)
            .width(1)
            .color(p.background.base.text.scale_alpha(0.8)),
        shadow: Shadow {
            color: iced::Color::BLACK.scale_alpha(0.7),
            offset: Vector::ZERO,
            blur_radius: 2.0,
        },
        icon: p.background.base.text.scale_alpha(0.8),
    };

    scrollable::Style {
        container: iced::widget::container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll,
    }
}

pub fn standard(t: &iced::Theme, status: scrollable::Status) -> scrollable::Style {
    let p = t.extended_palette();
    let scroller_visible = matches!(
        status,
        scrollable::Status::Hovered { .. } | scrollable::Status::Dragged { .. }
    );
    let scroller_color = if scroller_visible {
        p.primary.base.color
    } else {
        Color::TRANSPARENT
    };
    build(t, scroller_color)
}

pub fn animating(
    id: iced::widget::Id,
) -> impl Fn(&iced::Theme, scrollable::Status) -> scrollable::Style {
    move |t, status| {
        let visible = matches!(
            status,
            scrollable::Status::Hovered {
                is_vertical_scrollbar_hovered: true,
                ..
            } | scrollable::Status::Dragged {
                is_vertical_scrollbar_dragged: true,
                ..
            }
        );
        let alpha = crate::ui::scroll_anim::tick(id.clone(), visible, Instant::now());
        let color = t.extended_palette().primary.base.color.scale_alpha(alpha);
        build(t, color)
    }
}
