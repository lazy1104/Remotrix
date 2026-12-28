use iced::widget::text_input;

pub fn grouped(t: &iced::Theme, _status: text_input::Status) -> text_input::Style {
    let p = t.extended_palette();
    text_input::Style {
        background: iced::Background::Color(iced::Color::TRANSPARENT),
        border: iced::Border::default(),
        icon: p.background.weak.text,
        placeholder: p.secondary.base.color,
        value: p.background.base.text,
        selection: p.primary.weak.color,
    }
}

pub fn standard(t: &iced::Theme, status: text_input::Status) -> text_input::Style {
    let mut s = text_input::default(t, status);
    s.border.radius = super::super::RADIUS_BUTTON.into();
    if matches!(status, text_input::Status::Hovered) {
        s.border.color = t.extended_palette().primary.strong.color;
    }
    s
}

pub fn error(t: &iced::Theme, status: text_input::Status) -> text_input::Style {
    let mut s = text_input::default(t, status);
    s.border.radius = super::super::RADIUS_BUTTON.into();
    s.border.color = super::super::danger(t);
    if matches!(status, text_input::Status::Hovered) {
        s.border.width = 2.0;
    }
    s
}
