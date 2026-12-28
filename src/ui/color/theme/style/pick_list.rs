use iced::widget::overlay::menu;
use iced::widget::pick_list;

pub fn standard(t: &iced::Theme, status: pick_list::Status) -> pick_list::Style {
    let mut s = pick_list::default(t, status);
    s.border.radius = super::super::RADIUS_BUTTON.into();
    s
}

pub fn menu(t: &iced::Theme) -> menu::Style {
    let mut s = menu::default(t);
    s.border.radius = super::super::RADIUS_BUTTON.into();
    s
}
