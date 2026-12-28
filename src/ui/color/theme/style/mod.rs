use iced::{Color, Shadow, Vector};

/// Container style that paints the background base colour; used as
/// the root container of every page.
pub fn base_background(t: &iced::Theme) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(t.extended_palette().background.base.color.into()),
        ..Default::default()
    }
}

/// Transparent container with a 1px hairline border — for the outer
/// window frame.
pub fn window_border(t: &iced::Theme) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: None,
        border: iced::Border {
            color: super::border_color(t),
            width: 1.0,
            radius: iced::border::radius(0),
        },
        ..Default::default()
    }
}

pub fn sidebar_background(t: &iced::Theme) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(t.extended_palette().background.strong.color.into()),
        ..Default::default()
    }
}

pub fn category_background(t: &iced::Theme) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(t.extended_palette().background.weak.color.into()),
        ..Default::default()
    }
}

pub fn card(t: &iced::Theme) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(t.extended_palette().background.weak.color.into()),
        border: iced::Border {
            color: super::border_color(t),
            width: 1.0,
            radius: iced::border::rounded(super::RADIUS_CARD).radius,
        },
        shadow: Shadow::default(),
        ..Default::default()
    }
}

pub fn task_card(hovered: bool) -> impl Fn(&iced::Theme) -> iced::widget::container::Style {
    move |t| {
        let p = t.extended_palette();
        let border_color = if hovered {
            p.primary.base.color
        } else {
            super::border_color(t)
        };
        iced::widget::container::Style {
            background: Some(p.background.weak.color.into()),
            border: iced::Border {
                color: border_color,
                width: 1.0,
                radius: iced::border::rounded(super::RADIUS_CARD).radius,
            },
            shadow: if hovered {
                card_shadow()
            } else {
                Shadow::default()
            },
            ..Default::default()
        }
    }
}

pub fn subtle(t: &iced::Theme) -> iced::widget::container::Style {
    tree_frame(t)
}

pub fn tree_frame(t: &iced::Theme) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(t.extended_palette().background.base.color.into()),
        border: iced::Border {
            color: super::border_color(t),
            width: 1.0,
            radius: iced::border::rounded(super::RADIUS_CARD).radius,
        },
        ..Default::default()
    }
}

pub fn separator(t: &iced::Theme) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(super::border_color(t).into()),
        ..Default::default()
    }
}

pub fn grouped_frame_state(
    focused: bool,
    hovered: bool,
) -> impl Fn(&iced::Theme) -> iced::widget::container::Style {
    move |t| {
        let p = t.extended_palette();
        iced::widget::container::Style {
            background: Some(p.background.base.color.into()),
            border: iced::Border {
                color: if focused || hovered {
                    p.primary.base.color
                } else {
                    super::border_color(t)
                },
                width: 1.0,
                radius: super::RADIUS_BUTTON.into(),
            },
            ..Default::default()
        }
    }
}

pub fn overlay(_t: &iced::Theme) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(super::OVERLAY.into()),
        ..Default::default()
    }
}

pub fn drop_overlay(_t: &iced::Theme) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(super::OVERLAY.into()),
        ..Default::default()
    }
}

pub fn drop_zone(active: bool) -> impl Fn(&iced::Theme) -> iced::widget::container::Style {
    move |t| {
        let accent = t.extended_palette().primary.base.color;
        let palette = t.extended_palette();
        iced::widget::container::Style {
            background: Some(if active {
                Color::from_rgba(accent.r, accent.g, accent.b, 0.18).into()
            } else {
                palette.background.weak.color.into()
            }),
            text_color: Some(if active {
                accent
            } else {
                palette.background.weak.text
            }),
            border: iced::Border::default(),
            ..Default::default()
        }
    }
}

pub fn active_filter(t: &iced::Theme) -> iced::widget::container::Style {
    let accent = t.extended_palette().primary.base.color;
    iced::widget::container::Style {
        background: Some(Color::from_rgba(accent.r, accent.g, accent.b, 0.18).into()),
        text_color: Some(accent),
        border: iced::border::rounded(super::RADIUS_BUTTON),
        ..Default::default()
    }
}

pub fn count_badge(active: bool) -> impl Fn(&iced::Theme) -> iced::widget::container::Style {
    move |t: &iced::Theme| -> iced::widget::container::Style {
        let palette = t.extended_palette();
        let accent = palette.primary.base.color;
        iced::widget::container::Style {
            background: Some(if active {
                Color::from_rgba(accent.r, accent.g, accent.b, 0.18).into()
            } else {
                palette.background.base.color.into()
            }),
            text_color: Some(if active {
                accent
            } else {
                palette.background.base.text
            }),
            border: iced::Border {
                radius: super::RADIUS_PILL.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn capsule_pill(t: &iced::Theme) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(t.extended_palette().background.base.color.into()),
        border: iced::Border {
            color: t.extended_palette().background.strong.color,
            width: 1.0,
            radius: super::RADIUS_PILL.into(),
        },
        ..Default::default()
    }
}

pub fn toolbar_capsule(t: &iced::Theme) -> iced::widget::container::Style {
    capsule_pill(t)
}

pub fn toast(t: &iced::Theme) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(t.extended_palette().background.base.color.into()),
        border: iced::Border {
            color: t.extended_palette().background.strong.color,
            width: 1.0,
            radius: super::RADIUS_BUTTON.into(),
        },
        ..Default::default()
    }
}

pub fn tooltip(t: &iced::Theme) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(t.extended_palette().background.weak.color.into()),
        text_color: Some(t.extended_palette().background.weak.text),
        border: iced::Border {
            color: super::border_color(t),
            width: 1.0,
            radius: super::RADIUS_BUTTON.into(),
        },
        shadow: card_shadow(),
        ..Default::default()
    }
}

fn lighten(c: Color, amt: f32) -> Color {
    Color {
        r: c.r + (1.0 - c.r) * amt,
        g: c.g + (1.0 - c.g) * amt,
        b: c.b + (1.0 - c.b) * amt,
        a: c.a,
    }
}

fn darken(c: Color, amt: f32) -> Color {
    Color {
        r: c.r * (1.0 - amt),
        g: c.g * (1.0 - amt),
        b: c.b * (1.0 - amt),
        a: c.a,
    }
}

fn hover_overlay(t: &iced::Theme, alpha: f32) -> Color {
    t.extended_palette().background.base.text.scale_alpha(alpha)
}

fn button_shadow() -> Shadow {
    Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.18),
        offset: Vector::new(0.0, 1.0),
        blur_radius: 2.0,
    }
}

fn button_shadow_pressed() -> Shadow {
    Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.18),
        offset: Vector::new(0.0, 0.0),
        blur_radius: 1.0,
    }
}

fn card_shadow() -> Shadow {
    Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.08),
        offset: Vector::new(0.0, 1.0),
        blur_radius: 4.0,
    }
}

pub mod button;

pub mod input;

pub mod text_editor;

pub mod pick_list;

pub mod progress;

pub mod scrollable;

pub mod text;
