use iced::Task;

#[cfg(target_os = "windows")]
use crate::app::RESIZE_QUIET_MS;
use crate::app::{
    begin_close, finalize_close, flush_dirty, hide_to_tray, open_close_dialog, read_clipboard,
    refresh_tray, spawn_restart_if_pending, spawn_toast, sync_geometry_to_settings, Remotrix,
    TouchDrag,
};
use crate::engine::EngineCmd;
use crate::i18n::Tr;
use crate::message::{CloseDialogChoice, ConfirmAction, Message, WindowCmd, WindowMsg};
use crate::ui::components::toast::{ToastGroup, ToastKind};
use std::time::Duration;
#[cfg(target_os = "windows")]
use std::time::Instant;

/// Advance the committed window origin by the finger movement since the last
/// accepted event. Sub-pixel deltas are dropped — and not consumed, so they
/// accumulate — because a stationary finger must never spawn `move_to` calls.
fn advance_origin(
    origin: iced::Point,
    last: &mut iced::Point,
    current: iced::Point,
) -> Option<iced::Point> {
    let delta = current - *last;
    if delta.x.abs() < 0.5 && delta.y.abs() < 0.5 {
        return None;
    }
    *last = current;
    Some(origin + delta)
}

pub(crate) fn handle(state: &mut Remotrix, msg: WindowMsg) -> Task<Message> {
    match msg {
        WindowMsg::DroppedFileParsed(payload) => {
            if state.window.show_close_dialog
                || state.about_dialog_visible
                || state.confirm.is_some()
                || state.update_dialog.is_some()
            {
                return Task::none();
            }
            let Some(payload) = payload else {
                spawn_toast(
                    state,
                    ToastGroup::Task,
                    ToastKind::Warning,
                    state.fluent.get(Tr::NoDownloadableContent),
                    Some(Duration::from_secs(4)),
                    false,
                );
                return Task::none();
            };
            if let crate::clipboard_watch::ClipboardPayload::Torrent(ref path) = payload {
                if !crate::ui::components::torrent_upload::is_valid_torrent_file(path) {
                    spawn_toast(
                        state,
                        ToastGroup::Task,
                        ToastKind::Warning,
                        state.fluent.get(Tr::InvalidTorrent),
                        Some(Duration::from_secs(4)),
                        false,
                    );
                    return Task::none();
                }
            }
            if state.add_dialog.is_visible() {
                state.add_dialog.apply_payload(payload);
                return Task::none();
            }
            state.add_dialog.open_with(
                state.settings.download_dir.clone(),
                state.settings.split,
                payload,
            );
            state.add_dialog_anim.open();
            spawn_toast(
                state,
                ToastGroup::Task,
                ToastKind::Normal,
                state.fluent.get(Tr::DropDetected),
                Some(Duration::from_secs(3)),
                false,
            );
            Task::none()
        }
        WindowMsg::WindowResized(size) => {
            state.window.last_resize = Some(size);
            #[cfg(target_os = "windows")]
            {
                state.window.resizing = true;
                state.window.resize_quiet =
                    Some(Instant::now() + Duration::from_millis(RESIZE_QUIET_MS));
            }
            #[cfg(not(target_os = "windows"))]
            {
                state.window.geometry_dirty = true;
            }
            Task::none()
        }
        WindowMsg::WindowOpened(id) => {
            if state.window.window_id.is_none() {
                state.window.window_id = Some(id);
                if state.window.hidden_to_tray && !state.tray.enabled() {
                    state.window.hidden_to_tray = false;
                    refresh_tray(state);
                    return iced::window::set_mode::<Message>(id, iced::window::Mode::Windowed)
                        .chain(read_clipboard(state));
                }
                return read_clipboard(state);
            }
            Task::none()
        }
        WindowMsg::WindowFocused(id) => {
            if state.window.hidden_to_tray {
                state.window.hidden_to_tray = false;
                refresh_tray(state);
            }
            if state.window.window_id.is_none() || state.window.window_id == Some(id) {
                return read_clipboard(state);
            }
            Task::none()
        }
        WindowMsg::ClipboardRead(content) => {
            let Some(text) = content else {
                return Task::none();
            };
            let trimmed = text.trim().to_string();
            let hash = crate::clipboard_watch::text_hash(&trimmed);
            if hash == state.settings.last_clipboard_hash {
                return Task::none();
            }
            let prefs = state.settings.clipboard_types;
            let filter_mode = state.settings.webpage_filter;
            let proxy = state.settings.aria2.all_proxy_value();
            let user_agent = state.settings.aria2.user_agent.clone();
            Task::perform(
                async move {
                    let payload = crate::clipboard_watch::parse_clipboard(&trimmed, prefs);
                    let payload = crate::clipboard_watch::apply_webpage_filter(
                        payload,
                        filter_mode,
                        proxy.as_deref(),
                        &user_agent,
                    )
                    .await;
                    (payload, hash)
                },
                |(payload, hash)| Message::Window(WindowMsg::ClipboardParsed(payload, hash)),
            )
        }
        WindowMsg::ClipboardParsed(payload, hash) => {
            if hash == state.settings.last_clipboard_hash {
                return Task::none();
            }
            state.settings.last_clipboard_hash = hash.clone();
            state.applied_settings.last_clipboard_hash = hash;
            crate::config::save(&state.settings);
            let Some(payload) = payload else {
                return Task::none();
            };
            if state.add_dialog.is_visible() {
                return Task::none();
            }
            state.add_dialog.open_with(
                state.settings.download_dir.clone(),
                state.settings.split,
                payload,
            );
            state.add_dialog_anim.open();
            spawn_toast(
                state,
                ToastGroup::Task,
                ToastKind::Normal,
                state.fluent.get(Tr::ClipboardDetected),
                Some(Duration::from_secs(3)),
                false,
            );
            Task::none()
        }
        WindowMsg::DragWindow => {
            if let Some(id) = state.window.window_id {
                return iced::window::drag::<Message>(id);
            }
            Task::none()
        }
        WindowMsg::TouchDragStart(finger, position) => {
            if state.window.wayland || state.window.touch_drag.is_some() {
                return Task::none();
            }
            let Some(id) = state.window.window_id else {
                return Task::none();
            };
            if state.window.maximized {
                return iced::window::size(id).then(move |max_size| {
                    iced::window::position(id).map(move |max_position| {
                        Message::Window(WindowMsg::TouchDragRestore {
                            finger,
                            press: position,
                            max_position,
                            max_size,
                        })
                    })
                });
            }
            state.window.touch_drag = Some(TouchDrag {
                finger,
                origin: iced::Point::ORIGIN,
                last: position,
                ready: false,
            });
            iced::window::position(id)
                .map(move |origin| Message::Window(WindowMsg::TouchDragOrigin(finger, origin)))
        }
        WindowMsg::TouchDragOrigin(finger, origin) => {
            let Some(drag) = state.window.touch_drag.as_mut() else {
                return Task::none();
            };
            if drag.finger != finger {
                return Task::none();
            }
            let Some(origin) = origin else {
                return Task::none();
            };
            drag.origin = origin;
            drag.ready = true;
            Task::none()
        }
        WindowMsg::TouchDragMove(finger, position) => {
            let Some(drag) = state.window.touch_drag.as_mut() else {
                return Task::none();
            };
            if drag.finger != finger || !drag.ready {
                return Task::none();
            }
            let Some(target) = advance_origin(drag.origin, &mut drag.last, position) else {
                return Task::none();
            };
            let Some(id) = state.window.window_id else {
                return Task::none();
            };
            drag.origin = target;
            iced::window::move_to::<Message>(id, target)
        }
        WindowMsg::TouchDragEnd(finger) => {
            if state
                .window
                .touch_drag
                .as_ref()
                .is_some_and(|drag| drag.finger == finger)
            {
                state.window.touch_drag = None;
            }
            Task::none()
        }
        WindowMsg::TouchDragRestore {
            finger,
            press,
            max_position,
            max_size,
        } => {
            let Some(id) = state.window.window_id else {
                return Task::none();
            };
            let Some(max_position) = max_position else {
                return Task::none();
            };
            if !state.window.maximized {
                state.window.touch_drag = Some(TouchDrag {
                    finger,
                    origin: max_position,
                    last: press,
                    ready: true,
                });
                return Task::none();
            }
            let restored = state.window.window_size;
            let ratio = (press.x / max_size.width.max(1.0)).clamp(0.0, 1.0);
            let origin = iced::Point::new(
                max_position.x + press.x - ratio * restored.width,
                max_position.y,
            );
            state.window.maximized = false;
            state.window.touch_drag = Some(TouchDrag {
                finger,
                origin,
                last: press,
                ready: true,
            });
            iced::window::toggle_maximize::<Message>(id)
                .chain(iced::window::move_to::<Message>(id, origin))
        }
        WindowMsg::ResizeWindow(direction) => {
            if let Some(id) = state.window.window_id {
                return iced::window::drag_resize::<Message>(id, direction);
            }
            Task::none()
        }
        WindowMsg::WindowAction(cmd) => {
            if let Some(id) = state.window.window_id {
                return match cmd {
                    WindowCmd::Minimize => iced::window::minimize::<Message>(id, true),
                    WindowCmd::ToggleMaximize => {
                        state.window.maximized = !state.window.maximized;
                        iced::window::toggle_maximize::<Message>(id)
                    }
                };
            }
            Task::none()
        }
        WindowMsg::CloseRequested => {
            if state.window.closing {
                return Task::none();
            }
            if state.settings_dirty {
                state.confirm = Some(ConfirmAction::UnsavedOnClose);
                state.confirm_anim.open();
                return Task::none();
            }
            if state.settings.close_to_tray && state.tray.enabled() {
                return hide_to_tray(state);
            }
            state.window.show_close_dialog = true;
            open_close_dialog(state);
            Task::none()
        }
        WindowMsg::HideToTray => {
            if state.window.closing {
                return Task::none();
            }
            hide_to_tray(state)
        }
        WindowMsg::CloseDialog(choice) => match choice {
            CloseDialogChoice::Close => {
                state.window.show_close_dialog = false;
                state.window.close_dialog_anim = None;
                state.window.close_dialog_dismissing = false;
                begin_close(state)
            }
            CloseDialogChoice::Cancel => {
                if let Some(anim) = &mut state.window.close_dialog_anim {
                    anim.set_target(0.0);
                    state.window.close_dialog_dismissing = true;
                }
                Task::none()
            }
        },
        WindowMsg::CloseDialogTrayPrefChanged(b) => {
            state.settings.close_to_tray = b;
            state.applied_settings.close_to_tray = b;
            crate::config::save(&state.settings);
            Task::none()
        }
        WindowMsg::ShutdownRequested => begin_close(state),
        WindowMsg::ShutdownTimeout => {
            if state.window.closing {
                tracing::warn!("engine did not stop in time, closing anyway");
                if state.handle.cmd_tx.send(EngineCmd::ForceKill).is_err() {
                    tracing::warn!("force-kill cmd send failed");
                }
            }
            finalize_close(state)
        }
        WindowMsg::PersistWindowGeometry => {
            if state.window.geometry_dirty {
                if let Some(id) = state.window.window_id {
                    return iced::window::is_maximized(id)
                        .then(|max| Task::done(Message::Window(WindowMsg::WindowMaximized(max))));
                }
            }
            Task::none()
        }
        WindowMsg::WindowMaximized(max) => {
            state.window.maximized = max;
            if let Some(s) = state.window.last_resize {
                if !max {
                    state.window.window_size = s;
                }
                state.window.last_resize = None;
            }
            sync_geometry_to_settings(state);
            crate::config::save(&state.settings);
            state.window.geometry_dirty = false;
            if state.window.pending_close {
                state.window.pending_close = false;
                spawn_restart_if_pending(state);
                if let Some(id) = state.window.window_id {
                    return iced::window::close::<Message>(id);
                }
            }
            Task::none()
        }
        WindowMsg::FlushDirty => {
            flush_dirty(state);
            Task::none()
        }
        #[cfg(target_os = "windows")]
        WindowMsg::ResizeTick => {
            if !state.window.resizing {
                return Task::none();
            }
            let settled = state
                .window
                .resize_quiet
                .map(|d| Instant::now() >= d)
                .unwrap_or(false);
            if let Some(s) = state.window.last_resize {
                state.window.window_size = s;
            }
            if settled {
                state.window.resizing = false;
                state.window.resize_quiet = None;
                state.window.geometry_dirty = true;
            }
            Task::none()
        }
        #[cfg(not(target_os = "windows"))]
        WindowMsg::ResizeTick => Task::none(),
    }
}

#[cfg(test)]
mod tests {
    use super::advance_origin;
    use iced::Point;

    #[test]
    fn advance_origin_moves_by_finger_delta() {
        let mut last = Point::new(100.0, 40.0);
        let target = advance_origin(Point::new(320.0, 210.0), &mut last, Point::new(110.0, 45.0));

        assert_eq!(target, Some(Point::new(330.0, 215.0)));
        assert_eq!(last, Point::new(110.0, 45.0));
    }

    #[test]
    fn advance_origin_ignores_subpixel_jitter_without_consuming_it() {
        let mut last = Point::new(10.0, 10.0);

        assert_eq!(
            advance_origin(Point::new(0.0, 0.0), &mut last, Point::new(10.2, 10.1)),
            None
        );
        assert_eq!(last, Point::new(10.0, 10.0));

        assert_eq!(
            advance_origin(Point::new(0.0, 0.0), &mut last, Point::new(11.0, 10.0)),
            Some(Point::new(1.0, 0.0))
        );
    }

    #[test]
    fn advance_origin_handles_negative_window_positions() {
        let mut last = Point::new(50.0, 50.0);
        let target = advance_origin(Point::new(-120.0, -30.0), &mut last, Point::new(40.0, 60.0));

        assert_eq!(target, Some(Point::new(-130.0, -20.0)));
    }
}
