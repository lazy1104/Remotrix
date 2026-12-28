use iced::{Background, Color};

pub fn task(bar_color: Color) -> impl Fn(&iced::Theme) -> iced::widget::progress_bar::Style {
    move |t: &iced::Theme| iced::widget::progress_bar::Style {
        background: Background::Color(t.extended_palette().background.base.color),
        bar: Background::Color(bar_color),
        border: iced::border::rounded(super::super::RADIUS_PROGRESS),
    }
}
