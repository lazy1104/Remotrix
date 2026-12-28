pub fn secondary(t: &iced::Theme) -> iced::widget::text::Style {
    iced::widget::text::Style {
        color: Some(super::super::text_secondary(t)),
    }
}

pub fn tertiary(t: &iced::Theme) -> iced::widget::text::Style {
    iced::widget::text::Style {
        color: Some(super::super::text_weak(t)),
    }
}

pub fn error(t: &iced::Theme) -> iced::widget::text::Style {
    iced::widget::text::Style {
        color: Some(super::super::danger(t)),
    }
}
