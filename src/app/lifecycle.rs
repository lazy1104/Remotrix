use super::*;

pub(crate) fn begin_close(state: &mut Remotrix) -> Task<Message> {
    if state.window.closing {
        return Task::none();
    }
    state.window.closing = true;
    state.window.show_close_dialog = false;
    state.details.select_gen += 1;
    if let Some((gid, files)) = state.details.pending_select.take() {
        let _ = state
            .handle
            .cmd_tx
            .send(EngineCmd::SelectFiles { gid, files });
    }
    if state.settings.cleanup_completed_on_close {
        let completed: Vec<String> = state
            .tasks
            .iter()
            .filter(|(_, t)| matches!(t.status, TaskStatus::Completed | TaskStatus::Removed))
            .map(|(gid, _)| gid.clone())
            .collect();
        clear_completed_local(state, &completed);
    }
    tracing::info!("ui: shutdown requested");
    crate::power::release();
    state.sleep_block_active = false;
    state.tray.quit();
    if state.handle.cmd_tx.send(EngineCmd::Shutdown).is_err() {
        tracing::warn!("ui: shutdown cmd send failed");
    }
    let hide = state
        .window
        .window_id
        .map(|id| iced::window::set_mode::<Message>(id, iced::window::Mode::Hidden))
        .unwrap_or_else(Task::none);
    hide.chain(shutdown_timeout_task())
}

pub(crate) fn shutdown_timeout_task() -> Task<Message> {
    Task::perform(
        async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
        },
        |_| Message::Window(WindowMsg::ShutdownTimeout),
    )
}

pub(crate) fn engine_restart_safety_timeout_task() -> Task<Message> {
    Task::perform(
        async move {
            tokio::time::sleep(Duration::from_secs(10)).await;
        },
        |_| Message::Engine(EngineMsg::EngineRestartSafetyTimeout),
    )
}

pub(crate) fn engine_restart_cooldown_task() -> Task<Message> {
    Task::perform(
        async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
        },
        |_| Message::Engine(EngineMsg::EngineRestartCooldownFinished),
    )
}

pub(crate) fn finalize_close(state: &mut Remotrix) -> Task<Message> {
    if !state.window.closing {
        return Task::none();
    }
    state.window.closing = false;
    flush_dirty(state);
    if state.window.geometry_dirty {
        state.window.pending_close = true;
        if let Some(id) = state.window.window_id {
            return iced::window::is_maximized(id)
                .then(|max| Task::done(Message::Window(WindowMsg::WindowMaximized(max))));
        }
    }
    sync_geometry_to_settings(state);
    let mut save = state.applied_settings.clone();
    save.window_width = state.settings.window_width;
    save.window_height = state.settings.window_height;
    save.window_maximized = state.settings.window_maximized;
    save.path_history = state.settings.path_history.clone();
    save.last_clipboard_hash = state.settings.last_clipboard_hash.clone();
    save.update = state.settings.update.clone();
    config::save(&save);
    spawn_restart_if_pending(state);
    if let Some(id) = state.window.window_id {
        iced::window::close::<Message>(id)
    } else {
        Task::none()
    }
}

pub(crate) fn spawn_restart_if_pending(state: &mut Remotrix) {
    if state.restart_pending {
        state.restart_pending = false;
        crate::app_updater::relaunch_after_update();
    }
}

pub(crate) fn read_clipboard(state: &Remotrix) -> Task<Message> {
    if !state.settings.detect_clipboard_on_start {
        return Task::none();
    }
    iced::clipboard::read().map(|content| Message::Window(WindowMsg::ClipboardRead(content)))
}
