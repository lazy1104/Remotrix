use iced::Task;

use crate::app::Remotrix;
use crate::message::Message;

pub(crate) mod add;
pub(crate) mod engine;
pub(crate) mod misc;
pub(crate) mod settings;
pub(crate) mod task;
pub(crate) mod window;

pub(crate) fn dispatch(state: &mut Remotrix, message: Message) -> Task<Message> {
    let task = match message {
        Message::Nav(msg) => misc::handle_nav(state, msg),
        Message::Add(msg) => add::handle(state, msg),
        Message::Task(msg) => task::handle(state, msg),
        Message::Settings(msg) => settings::handle(state, msg),
        Message::Engine(msg) => engine::handle(state, msg),
        Message::Window(msg) => window::handle(state, msg),
        Message::Sort(msg) => misc::handle_sort(state, msg),
        Message::Dialog(msg) => misc::handle_dialog(state, msg),
        Message::Toast(msg) => misc::handle_toast(state, msg),
        Message::Tray(msg) => misc::handle_tray(state, msg),
        Message::Extension(msg) => misc::handle_extension(state, msg),
        Message::Shutdown(msg) => misc::handle_shutdown(state, msg),
        Message::CopyText(s) => crate::app::copy_to_clipboard(state, s),
        Message::CtxOpen(target) => {
            let position = crate::app::cursor_position();
            state.ctx_open = Some((target, position));
            iced::clipboard::read().map(Message::CtxClipboardRead)
        }
        Message::CtxClipboardRead(text) => {
            if let Some((target, position)) = state.ctx_open.take() {
                state.ctx_menu = Some(crate::app::CtxMenuState {
                    target,
                    position,
                    clipboard: text,
                });
            }
            Task::none()
        }
        Message::CtxClose => {
            state.ctx_menu = None;
            state.ctx_open = None;
            Task::none()
        }
        Message::CtxCopy(selected) => {
            state.ctx_menu = None;
            state.ctx_open = None;
            crate::app::copy_to_clipboard(state, selected)
        }
        Message::CtxPaste(target, text) => {
            state.ctx_menu = None;
            state.ctx_open = None;
            Task::done(crate::app::ctx_paste_message(state, target, text))
        }
        Message::OpenLink(url) => {
            let scheme = url.split(':').next().unwrap_or_default();
            if !matches!(scheme, "http" | "https") {
                Task::none()
            } else {
                Task::perform(
                    async move {
                        let _ = open::that(&url);
                    },
                    |_| Message::Noop,
                )
            }
        }
        Message::OpenFile(path) => Task::perform(
            async move {
                let _ = open::that(&path);
            },
            |_| Message::Noop,
        ),
        Message::RevealDir(path) => crate::app::open_path_in_manager(path),
        Message::ShowRequested => misc::handle_show_requested(state),
        Message::ActivateWindow => misc::handle_activate_window(state),
        Message::ProgressAnim(gid, event) => {
            if let Some(anim) = state.progress_anim.get_mut(&gid) {
                anim.update(event);
            }
            Task::none()
        }
        Message::CardAnim(gid, event) => {
            let done = if let Some(anim) = state.card_anim.get_mut(&gid) {
                anim.update(event);
                !anim.is_animating()
            } else {
                true
            };
            if done && state.pending_removals.contains(&gid) {
                crate::app::finalize_task_removal(state, &gid);
            }
            Task::none()
        }
        Message::HudAnim(event) => {
            state.hud_anim.update(event);
            Task::none()
        }
        Message::BorderAnim(event) => {
            state.border_anim.update(event);
            Task::none()
        }
        Message::ThemeTick(now) => {
            state.theme_anim.tick(now);
            state.theme = state.theme_anim.value().clone();
            Task::none()
        }
        Message::PillAnim(event) => {
            state.filter_pill.update(event);
            Task::none()
        }
        Message::AddDialogAnim(event) => {
            state.add_dialog_anim.update(event);
            if state.add_dialog_anim.completed_dismiss() {
                state.add_dialog.close();
            }
            Task::none()
        }
        Message::AboutDialogAnim(event) => {
            state.about_dialog_anim.update(event);
            if state.about_dialog_anim.completed_dismiss() {
                state.about_dialog_visible = false;
            }
            Task::none()
        }
        Message::DetailsAnim(event) => {
            state.details_anim.update(event);
            if state.details_anim.completed_dismiss() {
                state.details.close();
            }
            Task::none()
        }
        Message::ConfirmAnim(event) => {
            state.confirm_anim.update(event);
            if state.confirm_anim.completed_dismiss() {
                state.confirm = None;
            }
            Task::none()
        }
        Message::UpdateDialogAnim(event) => {
            state.update_dialog_anim.update(event);
            if state.update_dialog_anim.completed_dismiss() {
                state.update_dialog = None;
            }
            Task::none()
        }
        Message::CloseDialogAnim(event) => {
            if let Some(anim) = &mut state.window.close_dialog_anim {
                anim.update(event);
                if state.window.close_dialog_dismissing && !anim.is_animating() {
                    state.window.show_close_dialog = false;
                    state.window.close_dialog_anim = None;
                    state.window.close_dialog_dismissing = false;
                }
            }
            Task::none()
        }
        Message::ScrollAnimTick => Task::none(),
        Message::BorderAnimTick => Task::none(),
        Message::SpeedLimitDebounceTick => {
            crate::app::handle_speed_limit_debounce_tick(state);
            Task::none()
        }
        Message::ScrollableScrolled(id) => {
            crate::ui::scroll_anim::note_scroll(id, std::time::Instant::now());
            Task::none()
        }
        Message::TaskListScrolled {
            offset_y,
            viewport_height,
        } => {
            state.task_list_scroll_offset = offset_y;
            state.task_list_viewport_height = viewport_height;
            crate::ui::scroll_anim::note_scroll(
                iced::widget::Id::new(crate::ui::task_list::TASK_LIST_BODY_ID),
                std::time::Instant::now(),
            );
            Task::none()
        }
        Message::Noop => Task::none(),
        Message::TaskRowEntered(gid) => {
            state.hovered_task_gid = Some(gid);
            Task::none()
        }
        Message::TaskRowLeft(gid) => {
            if state.hovered_task_gid.as_deref() == Some(gid.as_str()) {
                state.hovered_task_gid = None;
            }
            Task::none()
        }
    };
    state
        .hud_anim
        .set_target(if state.tracking.active_count > 0 {
            1.0
        } else {
            0.0
        });
    state
        .border_anim
        .set_target(if crate::app::is_background_busy(state) {
            1.0
        } else {
            0.0
        });
    state.refresh_task_list_cache();
    task
}
