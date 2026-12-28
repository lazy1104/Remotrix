use iced::widget::button::{Status, Style};
use iced::Color;
use iced::{Background, Shadow};

fn scale_alpha(c: Color, factor: f32) -> Color {
    Color {
        a: c.a * factor,
        ..c
    }
}

pub fn text<'a>() -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let base_text = t.extended_palette().background.base.text;
        Style {
            background: match status {
                Status::Hovered => Some(super::hover_overlay(t, 0.08).into()),
                Status::Pressed => Some(super::hover_overlay(t, 0.14).into()),
                _ => None,
            },
            text_color: match status {
                Status::Disabled => scale_alpha(base_text, 0.5),
                _ => base_text,
            },
            border: iced::border::rounded(super::super::RADIUS_BUTTON),
            shadow: Shadow::default(),
            ..Default::default()
        }
    }
}

pub fn filter<'a>(active: bool) -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let accent = t.extended_palette().primary.base.color;
        let base_text = t.extended_palette().background.base.text;
        Style {
            background: if active {
                None
            } else {
                match status {
                    Status::Hovered | Status::Pressed => Some(super::hover_overlay(t, 0.08).into()),
                    _ => None,
                }
            },
            text_color: if active { accent } else { base_text },
            border: iced::border::rounded(super::super::RADIUS_BUTTON),
            shadow: Shadow::default(),
            ..Default::default()
        }
    }
}

pub fn copyable<'a>() -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let p = t.extended_palette();
        let border = match status {
            Status::Hovered | Status::Pressed => p.primary.base.color,
            _ => super::super::border_color(t),
        };
        Style {
            background: Some(p.background.base.color.into()),
            text_color: p.background.base.text,
            border: iced::Border {
                color: border,
                width: 1.0,
                radius: iced::border::rounded(super::super::RADIUS_BUTTON).radius,
            },
            shadow: Shadow::default(),
            ..Default::default()
        }
    }
}

pub fn trigger<'a>() -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let p = t.extended_palette();
        let border = match status {
            Status::Hovered | Status::Pressed => p.primary.base.color,
            _ => super::super::border_color(t),
        };
        Style {
            background: Some(p.background.weak.color.into()),
            text_color: p.background.base.text,
            border: iced::Border {
                color: border,
                width: 1.0,
                radius: iced::border::rounded(super::super::RADIUS_BUTTON).radius,
            },
            shadow: Shadow::default(),
            ..Default::default()
        }
    }
}

pub fn picker_item<'a>() -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let palette = t.extended_palette();
        let base_text = palette.background.base.text;
        let primary = palette.primary.base;
        Style {
            background: match status {
                Status::Hovered | Status::Pressed => Some(primary.color.into()),
                _ => None,
            },
            text_color: match status {
                Status::Hovered | Status::Pressed => primary.text,
                Status::Disabled => scale_alpha(base_text, 0.5),
                _ => base_text,
            },
            border: iced::border::rounded(super::super::RADIUS_BUTTON),
            shadow: Shadow::default(),
            ..Default::default()
        }
    }
}

pub fn chip<'a>() -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let accent = t.extended_palette().primary.base.color;
        let alpha = match status {
            Status::Hovered => 0.28,
            Status::Pressed => 0.34,
            Status::Disabled => 0.14,
            _ => 0.18,
        };
        Style {
            background: Some(Color::from_rgba(accent.r, accent.g, accent.b, alpha).into()),
            text_color: accent,
            border: iced::border::rounded(super::super::RADIUS_BUTTON),
            shadow: Shadow::default(),
            ..Default::default()
        }
    }
}

pub fn toolbar_icon<'a>(active: bool) -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let accent = t.extended_palette().primary.base.color;
        let base_text = t.extended_palette().background.base.text;
        if active {
            Style {
                background: match status {
                    Status::Disabled => None,
                    _ => Some(Color::from_rgba(accent.r, accent.g, accent.b, 0.18).into()),
                },
                text_color: match status {
                    Status::Disabled => scale_alpha(accent, 0.5),
                    _ => accent,
                },
                border: iced::border::rounded(super::super::RADIUS_PILL),
                shadow: Shadow::default(),
                ..Default::default()
            }
        } else {
            Style {
                background: match status {
                    Status::Hovered => Some(super::hover_overlay(t, 0.08).into()),
                    Status::Pressed => Some(super::hover_overlay(t, 0.14).into()),
                    _ => None,
                },
                text_color: match status {
                    Status::Disabled => scale_alpha(base_text, 0.5),
                    _ => base_text,
                },
                border: iced::border::rounded(super::super::RADIUS_PILL),
                shadow: Shadow::default(),
                ..Default::default()
            }
        }
    }
}

pub fn speed_hud<'a>() -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let p = t.extended_palette();
        let border = match status {
            Status::Hovered => p.primary.weak.color,
            _ => p.background.strong.color,
        };
        Style {
            background: Some(p.background.base.color.into()),
            text_color: p.background.base.text,
            border: iced::Border {
                color: border,
                width: 1.0,
                radius: iced::border::rounded(super::super::RADIUS_PILL).radius,
            },
            shadow: super::card_shadow(),
            ..Default::default()
        }
    }
}

fn filled(base_color: Color, strong_color: Color, text_color: Color, status: Status) -> Style {
    let actual_bg = match status {
        Status::Hovered => strong_color,
        Status::Pressed => super::darken(base_color, 0.15),
        _ => base_color,
    };
    let alpha = match status {
        Status::Disabled => 0.5,
        _ => 1.0,
    };
    let shadow = match status {
        Status::Pressed => super::button_shadow_pressed(),
        _ => super::button_shadow(),
    };
    Style {
        background: Some(Background::Color(Color {
            a: actual_bg.a * alpha,
            ..actual_bg
        })),
        text_color: Color {
            a: text_color.a * alpha,
            ..text_color
        },
        border: iced::border::rounded(super::super::RADIUS_BUTTON),
        shadow,
        ..Default::default()
    }
}

pub fn primary<'a>() -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let p = t.extended_palette().primary;
        filled(p.base.color, p.strong.color, p.base.text, status)
    }
}

pub fn secondary<'a>() -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let base_text = t.extended_palette().background.base.text;
        Style {
            background: match status {
                Status::Hovered => Some(super::hover_overlay(t, 0.08).into()),
                Status::Pressed => Some(super::hover_overlay(t, 0.14).into()),
                _ => None,
            },
            text_color: match status {
                Status::Disabled => scale_alpha(base_text, 0.5),
                _ => base_text,
            },
            border: iced::Border {
                color: super::super::border_color(t),
                width: 1.0,
                radius: iced::border::rounded(super::super::RADIUS_BUTTON).radius,
            },
            shadow: Shadow::default(),
            ..Default::default()
        }
    }
}

pub fn danger<'a>() -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let p = t.extended_palette().danger;
        filled(p.base.color, p.strong.color, p.base.text, status)
    }
}

pub fn swatch<'a>(color: Color, selected: bool) -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let radius = crate::ui::dims::SWATCH_SIZE / 2.0;
        let actual_bg = match status {
            Status::Hovered => super::lighten(color, 0.12),
            Status::Pressed => super::darken(color, 0.15),
            _ => color,
        };
        let border = if selected {
            iced::Border {
                color: t.extended_palette().background.base.text,
                width: 2.0,
                radius: iced::border::rounded(radius).radius,
            }
        } else {
            iced::Border {
                color: Color::from_rgba(0.5, 0.5, 0.5, 0.6),
                width: 1.0,
                radius: iced::border::rounded(radius).radius,
            }
        };
        let luminance = 0.299 * color.r + 0.587 * color.g + 0.114 * color.b;
        let mark = if selected {
            if luminance > 0.55 {
                Color::from_rgb8(0x11, 0x11, 0x11)
            } else {
                Color::WHITE
            }
        } else {
            Color::TRANSPARENT
        };
        Style {
            background: Some(Background::Color(actual_bg)),
            text_color: mark,
            border,
            shadow: Shadow::default(),
            ..Default::default()
        }
    }
}

pub fn sidebar_icon<'a>(active: bool) -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let accent = t.extended_palette().primary.base.color;
        if active {
            Style {
                background: Some(Color::from_rgba(accent.r, accent.g, accent.b, 0.25).into()),
                text_color: accent,
                border: iced::border::rounded(super::super::RADIUS_BUTTON),
                ..Default::default()
            }
        } else {
            let text = t.extended_palette().background.base.text;
            Style {
                background: match status {
                    Status::Hovered | Status::Pressed => Some(super::hover_overlay(t, 0.08).into()),
                    _ => None,
                },
                text_color: text,
                border: iced::border::rounded(super::super::RADIUS_BUTTON),
                ..Default::default()
            }
        }
    }
}

pub fn sidebar_nav<'a>(active: bool) -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let accent = t.extended_palette().primary.base.color;
        if active {
            Style {
                background: Some(Color::from_rgba(accent.r, accent.g, accent.b, 0.25).into()),
                text_color: accent,
                border: iced::border::rounded(super::super::RADIUS_NAV),
                ..Default::default()
            }
        } else {
            let text = t.extended_palette().background.base.text;
            Style {
                background: match status {
                    Status::Hovered | Status::Pressed => Some(super::hover_overlay(t, 0.08).into()),
                    _ => None,
                },
                text_color: text,
                border: iced::border::rounded(super::super::RADIUS_NAV),
                ..Default::default()
            }
        }
    }
}

pub fn window_control<'a>(is_close: bool) -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t: &iced::Theme, status: Status| -> Style {
        let hover = if is_close {
            Color::from_rgba(0.961, 0.263, 0.212, 0.85)
        } else {
            super::hover_overlay(t, 0.12)
        };
        Style {
            background: match status {
                Status::Hovered | Status::Pressed => Some(hover.into()),
                _ => None,
            },
            text_color: t.extended_palette().background.base.text,
            border: iced::border::rounded(0),
            ..Default::default()
        }
    }
}

pub fn grouped_icon<'a>(
    trailing: bool,
    on_field: bool,
    disabled: bool,
) -> impl Fn(&iced::Theme, Status) -> Style + 'a {
    move |t, status| {
        let base_text = t.extended_palette().background.base.text;
        let base_bg = if on_field {
            t.extended_palette().background.base.color
        } else {
            t.extended_palette().background.weak.color
        };
        let radius = if trailing {
            iced::border::Radius::default().right(super::super::RADIUS_BUTTON)
        } else {
            iced::border::Radius::default()
        };
        if disabled {
            Style {
                background: Some(base_bg.into()),
                text_color: base_text.scale_alpha(0.35),
                border: iced::Border {
                    radius,
                    ..Default::default()
                },
                shadow: Shadow::default(),
                ..Default::default()
            }
        } else {
            Style {
                background: match status {
                    Status::Hovered => Some(super::lighten(base_bg, 0.08).into()),
                    Status::Pressed => Some(super::lighten(base_bg, 0.14).into()),
                    _ => Some(base_bg.into()),
                },
                text_color: base_text,
                border: iced::Border {
                    radius,
                    ..Default::default()
                },
                shadow: Shadow::default(),
                ..Default::default()
            }
        }
    }
}
