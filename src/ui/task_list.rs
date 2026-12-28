//! Main task list view: toolbar, sort header, scrollable list of task
//! rows, and the empty-state placeholder when the list is empty.
//!
//! All interactive state (sort key/order, selected row, etc.) lives in
//! the app; this module only renders.

use std::collections::HashMap;

use crate::ui::components::drop_down;
use iced::widget::{button, column, container, mouse_area, progress_bar, row, text, tooltip};
use iced::{mouse, Alignment, Element, Length};

use crate::i18n::{Fluent, Tr};
use crate::message::{
    AddMsg, ConfirmAction, CtxTarget, DialogMsg, Message, SortField, SortMsg, SortOrder,
    TaskFilter, TaskMsg,
};
use crate::task::{format_duration, format_size, format_speed, DownloadTask, TaskStatus};
use crate::ui::animation::{animation, Animated};
use crate::ui::components::ctx_input;
use crate::ui::components::ctx_menu::CtxMirrors;
use crate::ui::components::expand::expand;
use crate::ui::components::slim_scrollable::slim_scrollable;
use crate::ui::components::tooltip as tip;
use crate::ui::components::truncated_text::truncated_text;
use crate::ui::dims::*;
use crate::ui::icon;
use crate::ui::theme;

/// Stable scrollable id for the task list body so the fade-in/out
/// animation registry keeps state across frames.
pub const TASK_LIST_BODY_ID: &str = "task_list_body";

/// Fixed card height (single-line title) and the row slot height (card +
/// the original bottom gap) used by the virtualized list so scroll offsets
/// can be mapped to row indices without laying out every card. Keeping the
/// gap separate preserves the original card spacing.
const TASK_CARD_HEIGHT: f32 = 103.0;
const TASK_ROW_SLOT_H: f32 = TASK_CARD_HEIGHT + SPACE_XL;
const TASK_LIST_OVERSCAN: f32 = TASK_ROW_SLOT_H * 2.0;

fn row_height(gid: &str, card_anim: &HashMap<String, Animated<f32>>) -> f32 {
    let progress = card_anim
        .get(gid)
        .map(|a| *a.value())
        .unwrap_or(1.0)
        .clamp(0.0, 1.0);
    TASK_ROW_SLOT_H * progress
}

struct TaskRowWindow {
    first: usize,
    last: usize,
    top_height: f32,
    bottom_height: f32,
}

fn compute_task_row_window(
    visible_gids: &[String],
    card_anim: &HashMap<String, Animated<f32>>,
    scroll_offset: f32,
    viewport_height: f32,
) -> TaskRowWindow {
    let total_height: f32 = visible_gids
        .iter()
        .map(|gid| row_height(gid, card_anim))
        .sum();
    let list_scroll = (scroll_offset - SPACE_LG).max(0.0);
    let max_scroll = (total_height - viewport_height.max(0.0)).max(0.0);
    let effective = list_scroll.min(max_scroll);
    let window_top = (effective - TASK_LIST_OVERSCAN).max(0.0);
    let window_bottom = effective + viewport_height.max(0.0) + TASK_LIST_OVERSCAN;

    let mut cursor = 0.0f32;
    let mut first = usize::MAX;
    let mut last = 0usize;
    let mut top_height = 0.0f32;
    let mut rows_height = 0.0f32;
    for (i, gid) in visible_gids.iter().enumerate() {
        let h = row_height(gid, card_anim);
        let row_end = cursor + h;
        if h > 0.0 && row_end >= window_top && cursor <= window_bottom {
            if first == usize::MAX {
                first = i;
            }
            last = i + 1;
            rows_height += h;
        } else if first == usize::MAX {
            top_height += h;
        }
        cursor = row_end;
    }
    if first == usize::MAX {
        first = 0;
        last = 0;
        top_height = 0.0;
        rows_height = 0.0;
    }
    let bottom_height = (total_height - top_height - rows_height).max(0.0);
    TaskRowWindow {
        first,
        last,
        top_height,
        bottom_height,
    }
}

pub(crate) fn matches_filter(status: TaskStatus, filter: TaskFilter) -> bool {
    match filter {
        TaskFilter::All => true,
        TaskFilter::Downloading => matches!(
            status,
            TaskStatus::Active | TaskStatus::Waiting | TaskStatus::Paused
        ),
        TaskFilter::Completed => matches!(status, TaskStatus::Completed),
        TaskFilter::Failed => matches!(status, TaskStatus::Error),
    }
}

/// Cached derived view-model for the task list: sidebar counts and the
/// filtered/sorted gid order. Rebuilt only when task data or the active
/// filter/sort/search changes, not on every re-render.
pub(crate) struct TaskListCache {
    dirty: bool,
    pub(crate) counts: crate::ui::category_bar::Counts,
    pub(crate) visible: Vec<String>,
}

impl TaskListCache {
    pub(crate) fn new() -> Self {
        Self {
            dirty: true,
            counts: crate::ui::category_bar::Counts::default(),
            visible: Vec::new(),
        }
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn refresh(
        &mut self,
        tasks: &HashMap<String, DownloadTask>,
        task_order: &[String],
        filter: TaskFilter,
        sort_field: SortField,
        sort_order: SortOrder,
        query: &str,
    ) {
        if !self.dirty {
            return;
        }
        let mut counts = crate::ui::category_bar::Counts {
            all: tasks.len(),
            ..Default::default()
        };
        for t in tasks.values() {
            if matches_filter(t.status, TaskFilter::Downloading) {
                counts.downloading += 1;
            } else if matches_filter(t.status, TaskFilter::Completed) {
                counts.completed += 1;
            } else if matches_filter(t.status, TaskFilter::Failed) {
                counts.failed += 1;
            }
        }
        self.counts = counts;

        let needle = query.trim().to_lowercase();
        let filtered: Vec<&DownloadTask> = task_order
            .iter()
            .filter_map(|gid| tasks.get(gid))
            .filter(|t| matches_filter(t.status, filter))
            .filter(|t| {
                needle.is_empty()
                    || t.name.to_lowercase().contains(&needle)
                    || t.url.to_lowercase().contains(&needle)
            })
            .collect();
        let sorted = crate::ui::sort::sort_tasks(&filtered, sort_field, sort_order);
        self.visible = sorted.into_iter().map(|t| t.gid.clone()).collect();
        self.dirty = false;
    }
}

/// Build the main task list element.
#[allow(clippy::too_many_arguments)]
pub fn view<'a>(
    fluent: &'a Fluent,
    theme: &iced::Theme,
    visible_gids: &[String],
    tasks: &HashMap<String, DownloadTask>,
    task_filter: TaskFilter,
    sort_field: SortField,
    sort_order: SortOrder,
    sort_menu_open: bool,
    search_query: &str,
    progress_anim: &'a HashMap<String, Animated<f32>>,
    card_anim: &'a HashMap<String, Animated<f32>>,
    ctx_mirrors: &CtxMirrors,
    hovered_gid: Option<&str>,
    scroll_offset: f32,
    viewport_height: f32,
) -> Element<'a, Message> {
    let has_any_tasks = !tasks.is_empty();
    let toolbar_btn = |glyph: iced::widget::Text<'a>,
                       tip: String,
                       msg: Message,
                       active: bool|
     -> Element<'a, Message> {
        let glyph = if active {
            glyph.color(theme::accent(theme))
        } else {
            glyph
        };
        let btn = button(glyph)
            .on_press(msg)
            .padding(PADDING_BUTTON_XS)
            .style(theme::style::button::toolbar_icon(active));
        tip::standard(btn, text(tip).size(FONT_SMALL), tooltip::Position::Bottom)
    };

    let sort_active = sort_menu_open || sort_field != SortField::AddedTime;

    let sort_underlay = {
        let glyph = icon::arrow_up_down().size(FONT_ICON);
        let glyph = if sort_active {
            glyph.color(theme::accent(theme))
        } else {
            glyph
        };
        button(glyph)
            .on_press(Message::Sort(SortMsg::ToggleSortMenu))
            .padding(PADDING_BUTTON_XS)
            .style(theme::style::button::toolbar_icon(sort_active))
    };

    let sort_overlay: Element<'a, Message> = {
        let asc_desc_label = fluent.get(if sort_order == SortOrder::Desc {
            Tr::SortDesc
        } else {
            Tr::SortAsc
        });
        let asc_desc_btn = button(text(asc_desc_label).size(FONT_MEDIUM))
            .on_press(Message::Sort(SortMsg::ToggleSortOrder))
            .width(Length::Fill)
            .padding(PADDING_BUTTON_XS)
            .style(theme::style::button::text());

        let mut col = column![asc_desc_btn].spacing(SPACE_XS).width(Length::Fill);
        col = col.push(iced::widget::rule::horizontal(1));

        let fields = [
            (SortField::AddedTime, Tr::SortByAdded),
            (SortField::Name, Tr::SortByName),
            (SortField::Size, Tr::SortBySize),
            (SortField::Progress, Tr::SortByProgress),
            (SortField::Status, Tr::SortByStatus),
        ];

        for (field, tr) in fields {
            let selected = field == sort_field;
            let btn = button(text(fluent.get(tr)).size(FONT_MEDIUM))
                .on_press(Message::Sort(SortMsg::SortSelected(field)))
                .width(Length::Fill)
                .padding(PADDING_BUTTON_XS)
                .style(theme::style::button::sidebar_icon(selected));
            col = col.push(btn);
        }

        container(col)
            .padding(PADDING_DROPDOWN)
            .style(theme::style::card)
            .into()
    };

    let sort_field_label = match sort_field {
        SortField::AddedTime => Tr::SortByAdded,
        SortField::Name => Tr::SortByName,
        SortField::Size => Tr::SortBySize,
        SortField::Progress => Tr::SortByProgress,
        SortField::Status => Tr::SortByStatus,
    };
    let sort_order_label = match sort_order {
        SortOrder::Asc => Tr::SortAsc,
        SortOrder::Desc => Tr::SortDesc,
    };
    let sort_tip = format!(
        "{}: {} · {}",
        fluent.get(Tr::Sort),
        fluent.get(sort_field_label),
        fluent.get(sort_order_label)
    );

    let sort_dropdown = drop_down::DropDown::new(
        tip::standard(
            sort_underlay,
            text(sort_tip).size(FONT_SMALL),
            tooltip::Position::Bottom,
        ),
        sort_overlay,
        sort_menu_open,
    )
    .on_dismiss(Message::Sort(SortMsg::CloseSortMenu))
    .width(Length::Fixed(170.0));

    let new_btn: Element<'a, Message> = {
        let btn = button(icon::plus().size(FONT_ICON))
            .on_press(Message::Add(AddMsg::OpenAddDialog))
            .padding(PADDING_BUTTON_XS)
            .style(theme::style::button::toolbar_icon(true));
        tip::standard(
            btn,
            text(fluent.get(Tr::NewDownload)).size(FONT_SMALL),
            tooltip::Position::Bottom,
        )
    };

    let has_query = !search_query.trim().is_empty();

    let search_input = mouse_area(
        ctx_input::CtxInput::new(
            &fluent.get(Tr::Search),
            search_query,
            ctx_mirrors
                .get(&CtxTarget::Search)
                .cloned()
                .unwrap_or_default(),
        )
        .on_input(|s| Message::Sort(SortMsg::SearchChanged(s)))
        .padding(theme::INPUT_PADDING)
        .size(FONT_MEDIUM)
        .width(Length::Fixed(220.0))
        .style(theme::style::input::standard),
    )
    .on_right_press(Message::CtxOpen(CtxTarget::Search));

    let mut search_group = row![search_input]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center);
    if has_query {
        search_group = search_group.push(
            button(icon::x().size(FONT_ICON))
                .on_press(Message::Sort(SortMsg::SearchChanged(String::new())))
                .padding(PADDING_BUTTON_XS)
                .style(theme::style::button::toolbar_icon(false)),
        );
    }

    let refresh_btn = toolbar_btn(
        icon::refresh().size(FONT_ICON),
        fluent.get(Tr::Refresh),
        Message::Task(TaskMsg::Refresh),
        false,
    );
    let start_all_btn = toolbar_btn(
        icon::play().size(FONT_ICON),
        fluent.get(Tr::StartAll),
        Message::Task(TaskMsg::StartAll),
        false,
    );
    let pause_all_btn = toolbar_btn(
        icon::pause().size(FONT_ICON),
        fluent.get(Tr::PauseAll),
        Message::Task(TaskMsg::PauseAll),
        false,
    );
    let delete_all_btn = toolbar_btn(
        icon::trash().size(FONT_ICON),
        fluent.get(Tr::DeleteAll),
        Message::Dialog(DialogMsg::RequestConfirm(ConfirmAction::DeleteAll)),
        false,
    );
    let clear_list_btn = toolbar_btn(
        icon::eraser().size(FONT_ICON),
        fluent.get(Tr::ClearList),
        Message::Dialog(DialogMsg::RequestConfirm(ConfirmAction::ClearCompleted)),
        false,
    );

    let mut right_group = row![]
        .push(refresh_btn)
        .push(sort_dropdown)
        .align_y(Alignment::Center)
        .spacing(SPACE_SM);
    match task_filter {
        TaskFilter::Completed | TaskFilter::Failed => {
            right_group = right_group.push(clear_list_btn);
        }
        TaskFilter::All | TaskFilter::Downloading => {
            right_group = right_group
                .push(start_all_btn)
                .push(pause_all_btn)
                .push(delete_all_btn)
                .push(clear_list_btn);
        }
    }

    let toolbar = row![]
        .push(search_group)
        .push(iced::widget::Space::new().width(Length::Fill))
        .push(new_btn)
        .push(right_group)
        .align_y(Alignment::Center)
        .spacing(SPACE_SM)
        .width(Length::Fill)
        .padding(PADDING_BOTTOM_TOOLBAR);

    if visible_gids.is_empty() {
        if !has_any_tasks {
            let mut empty_col = column![].spacing(SPACE_LG).push(
                text(fluent.get(if has_query {
                    Tr::NoResults
                } else {
                    Tr::NoTasks
                }))
                .size(FONT_HERO)
                .style(theme::style::text::tertiary),
            );
            if !has_query {
                empty_col = empty_col.push(
                    text(fluent.get(Tr::NoTasksHint))
                        .size(FONT_MEDIUM)
                        .style(theme::style::text::tertiary),
                );
            }
            let empty = container(empty_col)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .height(Length::Fill)
                .width(Length::Fill)
                .padding(PADDING_EMPTY_STATE);

            return container(
                column![]
                    .push(toolbar)
                    .push(iced::widget::rule::horizontal(1))
                    .push(empty),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(PADDING_PAGE)
            .into();
        }

        return container(
            column![]
                .push(toolbar)
                .push(iced::widget::rule::horizontal(1)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(PADDING_PAGE)
        .into();
    }

    let plan = compute_task_row_window(visible_gids, card_anim, scroll_offset, viewport_height);
    let mut list = column![].spacing(0.0);
    if plan.top_height > 0.0 {
        list = list.push(iced::widget::Space::new().height(Length::Fixed(plan.top_height)));
    }
    for gid in &visible_gids[plan.first..plan.last] {
        let Some(t) = tasks.get(gid) else {
            continue;
        };
        let hovered = hovered_gid == Some(gid.as_str());
        let card = container(task_card(fluent, theme, t, progress_anim))
            .width(Length::Fill)
            .height(Length::Fixed(TASK_CARD_HEIGHT))
            .align_y(iced::alignment::Vertical::Center)
            .style(theme::style::task_card(hovered));
        let wrapped = mouse_area(card)
            .on_enter(Message::TaskRowEntered(gid.clone()))
            .on_exit(Message::TaskRowLeft(gid.clone()));
        let slot = container(wrapped)
            .width(Length::Fill)
            .padding(iced::padding::bottom(SPACE_XL));
        let card_el: Element<'a, Message> = if let Some(anim) = card_anim.get(gid) {
            let anim_gid = gid.clone();
            animation(anim, expand(slot, *anim.value()))
                .on_update(move |e| Message::CardAnim(anim_gid.clone(), e))
                .into()
        } else {
            slot.into()
        };
        list = list.push(card_el);
    }
    if plan.bottom_height > 0.0 {
        list = list.push(iced::widget::Space::new().height(Length::Fixed(plan.bottom_height)));
    }
    let body = slim_scrollable(
        column![]
            .push(crate::ui::components::scroll_top_gap::view())
            .push(list)
            .push(iced::widget::Space::new().height(Length::Fixed(36.0))),
        iced::widget::Id::new(TASK_LIST_BODY_ID),
        |v| Message::TaskListScrolled {
            offset_y: v.absolute_offset().y,
            viewport_height: v.bounds().height,
        },
    )
    .height(Length::Fill);

    container(
        column![]
            .push(toolbar)
            .push(iced::widget::rule::horizontal(1))
            .push(body),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(PADDING_PAGE)
    .into()
}

fn task_card<'a>(
    fluent: &'a Fluent,
    theme: &iced::Theme,
    t: &DownloadTask,
    progress_anim: &'a HashMap<String, Animated<f32>>,
) -> Element<'a, Message> {
    let text_secondary = theme::text_secondary(theme);
    let text_weak = theme::text_weak(theme);
    let pct = progress_anim
        .get(&t.gid)
        .map(|p| *p.value())
        .unwrap_or_else(|| t.progress_pct());
    let complete = t.is_download_complete();
    let name = mouse_area(tip::standard(
        truncated_text(t.name.clone())
            .size(FONT_ICON)
            .max_lines(1)
            .wrapping(text::Wrapping::Glyph),
        text(t.name.clone()).size(FONT_SMALL),
        tooltip::Position::Bottom,
    ));
    let name = if complete {
        name.on_double_click(Message::Task(TaskMsg::OpenTaskFile(t.gid.clone())))
            .interaction(mouse::Interaction::Pointer)
    } else {
        name.interaction(mouse::Interaction::None)
    };

    let toolbar_icon = |glyph: iced::widget::Text<'a>,
                        msg: Option<Message>,
                        tip_label: String|
     -> Element<'a, Message> {
        let btn = match msg {
            Some(m) => button(glyph)
                .on_press(m)
                .padding(PADDING_ICON_BTN)
                .style(theme::style::button::toolbar_icon(false)),
            None => button(glyph)
                .padding(PADDING_ICON_BTN)
                .style(theme::style::button::toolbar_icon(false)),
        };
        tip::standard(
            btn,
            text(tip_label).size(FONT_SMALL),
            tooltip::Position::Bottom,
        )
    };

    let open_btn: Element<'a, Message> = {
        let glyph = icon::external_link().size(FONT_ICON).color(text_secondary);
        tip::standard(
            button(glyph)
                .on_press(Message::Task(TaskMsg::OpenTaskFile(t.gid.clone())))
                .padding(PADDING_ICON_BTN)
                .style(theme::style::button::toolbar_icon(false)),
            text(fluent.get(Tr::Open)).size(FONT_SMALL),
            tooltip::Position::Bottom,
        )
    };

    let redownload_btn: Element<'a, Message> = {
        let can_redownload = !t.url.is_empty() || t.info_hash.is_some();
        let glyph_color = if can_redownload {
            text_secondary
        } else {
            text_weak
        };
        let btn = button(icon::refresh().size(FONT_ICON).color(glyph_color))
            .padding(PADDING_ICON_BTN)
            .style(theme::style::button::toolbar_icon(false));
        let btn = if can_redownload {
            btn.on_press(Message::Task(TaskMsg::RedownloadTask(t.gid.clone())))
        } else {
            btn
        };
        tip::standard(
            btn,
            text(fluent.get(Tr::ReDownload)).size(FONT_SMALL),
            tooltip::Position::Bottom,
        )
    };

    let pause_resume_btn: Element<'a, Message> = match t.status {
        TaskStatus::Active | TaskStatus::Waiting => toolbar_icon(
            icon::pause().size(FONT_ICON).color(text_secondary),
            Some(Message::Task(TaskMsg::PauseTask(t.gid.clone()))),
            fluent.get(Tr::Pause),
        ),
        TaskStatus::Paused => toolbar_icon(
            icon::play().size(FONT_ICON).color(text_secondary),
            Some(Message::Task(TaskMsg::ResumeTask(t.gid.clone()))),
            fluent.get(Tr::Resume),
        ),
        TaskStatus::Completed | TaskStatus::Error | TaskStatus::Removed => redownload_btn,
    };

    let show_in_folder_btn: Element<'a, Message> = if !t.save_dir.as_os_str().is_empty() {
        let glyph = icon::folder_open().size(FONT_ICON).color(text_secondary);
        tip::standard(
            button(glyph)
                .on_press(Message::Task(TaskMsg::OpenTaskFolder(t.gid.clone())))
                .padding(PADDING_ICON_BTN)
                .style(theme::style::button::toolbar_icon(false)),
            text(fluent.get(Tr::ShowInFolder)).size(FONT_SMALL),
            tooltip::Position::Bottom,
        )
    } else {
        let glyph = icon::folder_open().size(FONT_ICON).color(text_weak);
        tip::standard(
            button(glyph)
                .padding(PADDING_ICON_BTN)
                .style(theme::style::button::toolbar_icon(false)),
            text(fluent.get(Tr::ShowInFolder)).size(FONT_SMALL),
            tooltip::Position::Bottom,
        )
    };

    let copy_link_btn: Element<'a, Message> = if !t.url.is_empty() || t.info_hash.is_some() {
        let glyph = icon::link().size(FONT_ICON).color(text_secondary);
        tip::standard(
            button(glyph)
                .on_press(Message::Task(TaskMsg::CopyTaskLink(t.gid.clone())))
                .padding(PADDING_ICON_BTN)
                .style(theme::style::button::toolbar_icon(false)),
            text(fluent.get(Tr::CopyLink)).size(FONT_SMALL),
            tooltip::Position::Bottom,
        )
    } else {
        let glyph = icon::link().size(FONT_ICON).color(text_weak);
        tip::standard(
            button(glyph)
                .padding(PADDING_ICON_BTN)
                .style(theme::style::button::toolbar_icon(false)),
            text(fluent.get(Tr::CopyLink)).size(FONT_SMALL),
            tooltip::Position::Bottom,
        )
    };

    let details_btn: Element<'a, Message> = {
        let glyph = icon::circle_alert().size(FONT_ICON).color(text_secondary);
        tip::standard(
            button(glyph)
                .on_press(Message::Task(TaskMsg::OpenTaskDetails(t.gid.clone())))
                .padding(PADDING_ICON_BTN)
                .style(theme::style::button::toolbar_icon(false)),
            text(fluent.get(Tr::Details)).size(FONT_SMALL),
            tooltip::Position::Bottom,
        )
    };

    let delete_btn: Element<'a, Message> = {
        let glyph = icon::trash().size(FONT_ICON).color(text_secondary);
        tip::standard(
            button(glyph)
                .on_press(Message::Dialog(DialogMsg::RequestConfirm(
                    ConfirmAction::DeleteTask(t.gid.clone()),
                )))
                .padding(PADDING_ICON_BTN)
                .style(theme::style::button::toolbar_icon(false)),
            text(fluent.get(Tr::Delete)).size(FONT_SMALL),
            tooltip::Position::Bottom,
        )
    };

    let mut icons = row![].align_y(Alignment::Center).spacing(SPACE_SM);
    if complete {
        icons = icons.push(open_btn);
    }
    let toolbar = container(
        icons
            .push(pause_resume_btn)
            .push(show_in_folder_btn)
            .push(copy_link_btn)
            .push(details_btn)
            .push(delete_btn),
    )
    .padding(PADDING_TOOLBAR_CAPSULE)
    .style(theme::style::toolbar_capsule);

    let bar_color = theme::task_bar_color(theme, t.status, t.is_seeding);
    let base_bar = progress_bar(0.0..=100.0, pct)
        .girth(Length::Fixed(8.0))
        .style(theme::style::progress::task(bar_color));
    let bar: Element<'a, Message> = if let Some(anim) = progress_anim.get(&t.gid) {
        let gid = t.gid.clone();
        animation(anim, base_bar)
            .on_update(move |e| Message::ProgressAnim(gid.clone(), e))
            .into()
    } else {
        base_bar.into()
    };

    let downloaded_text = format!(
        "{} / {}",
        format_size(t.downloaded),
        if t.total == 0 {
            "—".to_string()
        } else {
            format_size(t.total)
        }
    );

    let speed_text = if t.is_download_active() || t.speed > 0 {
        format_speed(t.speed)
    } else {
        "—".to_string()
    };
    let eta_text = match t.eta_secs() {
        Some(s) => format_duration(s),
        None => "—".to_string(),
    };
    let conn_text = if t.is_download_active() || t.status == TaskStatus::Completed {
        t.connections.to_string()
    } else {
        "0".to_string()
    };

    let sep = || {
        text("  ·  ")
            .size(FONT_SMALL)
            .style(theme::style::text::secondary)
    };

    let show_upload =
        t.info_hash.is_some() && matches!(t.status, TaskStatus::Active | TaskStatus::Waiting);

    let mut row3 = row![]
        .push(
            text(downloaded_text)
                .size(FONT_SMALL)
                .style(theme::style::text::secondary),
        )
        .push(iced::widget::Space::new().width(Length::Fill))
        .push(
            text(eta_text)
                .size(FONT_SMALL)
                .style(theme::style::text::secondary),
        )
        .push(sep())
        .push(
            text(speed_text)
                .size(FONT_SMALL)
                .color(theme::primary(theme)),
        )
        .push(sep())
        .push(icon::connections().size(FONT_SMALL).color(text_secondary))
        .push(text(conn_text).size(FONT_SMALL));
    if show_upload {
        let up_color = theme::primary_weak(theme);
        row3 = row3
            .push(sep())
            .push(icon::arrow_up().size(FONT_SMALL).color(up_color))
            .push(
                text(format_speed(t.upload_speed))
                    .size(FONT_SMALL)
                    .color(up_color),
            );
    }
    row3 = row3.align_y(Alignment::Center).width(Length::Fill);

    let name_marker: Element<'a, Message> = if t.is_seeding {
        row![
            tip::standard(
                icon::arrow_up().size(FONT_ICON).color(text_secondary),
                text(fluent.get(Tr::Seeding)).size(FONT_SMALL),
                tooltip::Position::Bottom,
            ),
            name,
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center)
        .into()
    } else {
        match t.status {
            TaskStatus::Completed => row![
                icon::circle_check()
                    .size(FONT_ICON)
                    .color(theme::success(theme)),
                name,
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center)
            .into(),
            TaskStatus::Waiting => row![
                tip::standard(
                    icon::hourglass().size(FONT_ICON).color(text_secondary),
                    text(fluent.get(Tr::Waiting)).size(FONT_SMALL),
                    tooltip::Position::Bottom,
                ),
                name,
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center)
            .into(),
            _ => name.into(),
        }
    };

    let content = column![]
        .spacing(SPACE_LG)
        .push(
            row![name_marker, toolbar]
                .align_y(iced::alignment::Vertical::Center)
                .spacing(SPACE_2XL),
        )
        .push(bar)
        .push(row3)
        .width(Length::Fill);

    container(content)
        .width(Length::Fill)
        .padding(PADDING_CARD)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{SortField, SortOrder, TaskFilter};
    use crate::task::TaskStatus;
    use std::path::PathBuf;

    fn task(gid: &str, name: &str, status: TaskStatus) -> DownloadTask {
        DownloadTask {
            gid: gid.to_string(),
            name: name.to_string(),
            url: String::new(),
            save_dir: PathBuf::new(),
            downloaded: 0,
            total: 0,
            speed: 0,
            upload_speed: 0,
            status,
            connections: 0,
            added_at: 0,
            info_hash: None,
            metadata_probe_size: None,
            is_seeding: false,
            metadata_only: false,
            advanced: None,
        }
    }

    #[test]
    fn cache_filters_sorts_and_counts_once_until_dirty() {
        let mut tasks = HashMap::new();
        tasks.insert("a".to_string(), task("a", "Banana", TaskStatus::Active));
        tasks.insert("b".to_string(), task("b", "apple", TaskStatus::Completed));
        tasks.insert("c".to_string(), task("c", "Cherry", TaskStatus::Error));
        let order = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let mut cache = TaskListCache::new();
        cache.refresh(
            &tasks,
            &order,
            TaskFilter::All,
            SortField::Name,
            SortOrder::Asc,
            "",
        );
        assert_eq!(cache.counts.all, 3);
        assert_eq!(cache.counts.downloading, 1);
        assert_eq!(cache.counts.completed, 1);
        assert_eq!(cache.counts.failed, 1);
        assert_eq!(cache.visible, vec!["b", "a", "c"]);

        tasks.get_mut("a").unwrap().status = TaskStatus::Completed;
        cache.refresh(
            &tasks,
            &order,
            TaskFilter::All,
            SortField::Name,
            SortOrder::Asc,
            "",
        );
        assert_eq!(cache.visible, vec!["b", "a", "c"]);

        cache.mark_dirty();
        cache.refresh(
            &tasks,
            &order,
            TaskFilter::Completed,
            SortField::Name,
            SortOrder::Desc,
            "",
        );
        assert_eq!(cache.visible, vec!["a", "b"]);

        cache.mark_dirty();
        cache.refresh(
            &tasks,
            &order,
            TaskFilter::All,
            SortField::Name,
            SortOrder::Asc,
            "ban",
        );
        assert_eq!(cache.visible, vec!["a"]);
    }

    #[test]
    fn virtual_window_tracks_scroll_and_preserves_total_height() {
        let gids: Vec<String> = (0..100).map(|i| i.to_string()).collect();
        let anims = HashMap::new();
        let plan = compute_task_row_window(&gids, &anims, SPACE_LG + 10.0 * TASK_ROW_SLOT_H, 300.0);
        assert_eq!(plan.first, 7);
        assert_eq!(plan.last, 15);
        let rows = (plan.last - plan.first) as f32 * TASK_ROW_SLOT_H;
        assert!(
            (plan.top_height + rows + plan.bottom_height - 100.0 * TASK_ROW_SLOT_H).abs() < 0.01
        );

        let plan = compute_task_row_window(&gids, &anims, 999_999.0, 300.0);
        assert_eq!(plan.last, 100);
        assert!(plan.first >= 95);
        assert_eq!(plan.bottom_height, 0.0);
        let rows = (plan.last - plan.first) as f32 * TASK_ROW_SLOT_H;
        assert!((plan.top_height + rows - 100.0 * TASK_ROW_SLOT_H).abs() < 0.01);
    }
}
