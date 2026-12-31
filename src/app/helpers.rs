use super::*;

pub(crate) fn picker_mut(
    state: &mut Remotrix,
    id: PathPickerId,
) -> &mut crate::ui::components::path_picker::PathPicker {
    match id {
        PathPickerId::DownloadDir => &mut state.settings_ui.download_picker,
        PathPickerId::SaveDir => &mut state.add_dialog.save_picker,
        PathPickerId::Torrent => unreachable!("torrent upload is not a PathPicker"),
        PathPickerId::Metalink => unreachable!("metalink upload is not a PathPicker"),
        PathPickerId::Ed2kServerList => &mut state.settings_ui.ed2k_server_list_picker,
        PathPickerId::Ed2kNodeList => &mut state.settings_ui.ed2k_node_list_picker,
        PathPickerId::CustomAria2Dir => &mut state.settings_ui.aria2_dir_picker,
        PathPickerId::CustomAppDataDir => &mut state.settings_ui.app_data_dir_picker,
        PathPickerId::CustomLogDir => &mut state.settings_ui.log_dir_picker,
        PathPickerId::ExtensionAllowedDir => {
            unreachable!("extension allowed dirs are picked via a dedicated task")
        }
    }
}

pub(crate) fn apply_path(state: &mut Remotrix, id: PathPickerId, p: PathBuf) {
    let s = p.to_string_lossy().to_string();
    match id {
        PathPickerId::DownloadDir => {
            state.settings.record_path(id.history_key(), &s);
            state.applied_settings.record_path(id.history_key(), &s);
            state.settings.download_dir = p.clone();
            state
                .settings_ui
                .download_picker
                .set_value(p.to_string_lossy());
            state.settings_ui.download_picker.close_history();
            mark_settings_dirty(state);
        }
        PathPickerId::SaveDir => {
            state.settings.record_path(id.history_key(), &s);
            state.applied_settings.record_path(id.history_key(), &s);
            state.add_dialog.save_picker.set_value(p.to_string_lossy());
            state.add_dialog.save_picker.close_history();
            config::save(&state.settings);
        }
        PathPickerId::Torrent => {
            if torrent_upload::is_valid_torrent_file(&p) {
                state
                    .add_dialog
                    .set_torrent_path(p.to_string_lossy().to_string());
                config::save(&state.settings);
            } else {
                let toast = Toast::new(ToastKind::Warning, state.fluent.get(Tr::InvalidTorrent))
                    .group(ToastGroup::Task)
                    .close_after(Some(Duration::from_secs(4)));
                state.toasts.push(toast);
            }
        }
        PathPickerId::Metalink => {
            if crate::engine::is_metalink_file(&p) {
                state
                    .add_dialog
                    .set_metalink_path(p.to_string_lossy().to_string());
            } else {
                let toast = Toast::new(ToastKind::Warning, state.fluent.get(Tr::InvalidMetalink))
                    .group(ToastGroup::Task)
                    .close_after(Some(Duration::from_secs(4)));
                state.toasts.push(toast);
            }
        }
        PathPickerId::Ed2kServerList => {
            state.settings.aria2.ed2k_server_list = p.to_string_lossy().into_owned();
            state
                .settings_ui
                .ed2k_server_list_picker
                .set_value(p.to_string_lossy());
            state.settings_ui.ed2k_server_list_picker.close_history();
            mark_settings_dirty(state);
        }
        PathPickerId::Ed2kNodeList => {
            state.settings.aria2.ed2k_node_list = p.to_string_lossy().into_owned();
            state
                .settings_ui
                .ed2k_node_list_picker
                .set_value(p.to_string_lossy());
            state.settings_ui.ed2k_node_list_picker.close_history();
            mark_settings_dirty(state);
        }
        PathPickerId::CustomAria2Dir => {
            state.settings.record_path(id.history_key(), &s);
            state.settings.paths.aria2_bin_dir = Some(p.clone());
            state
                .settings_ui
                .aria2_dir_picker
                .set_value(p.to_string_lossy());
            state.settings_ui.aria2_dir_picker.close_history();
            mark_settings_dirty(state);
        }
        PathPickerId::CustomAppDataDir => {
            state.settings.record_path(id.history_key(), &s);
            state.settings.paths.app_data_dir = Some(p.clone());
            state
                .settings_ui
                .app_data_dir_picker
                .set_value(p.to_string_lossy());
            state.settings_ui.app_data_dir_picker.close_history();
            mark_settings_dirty(state);
        }
        PathPickerId::CustomLogDir => {
            state.settings.record_path(id.history_key(), &s);
            state.settings.paths.log_dir = Some(p.clone());
            state
                .settings_ui
                .log_dir_picker
                .set_value(p.to_string_lossy());
            state.settings_ui.log_dir_picker.close_history();
            mark_settings_dirty(state);
        }
        PathPickerId::ExtensionAllowedDir => {
            let dir = std::fs::canonicalize(&p).unwrap_or(p);
            if dir.is_dir() && !state.settings.extension.allowed_dirs.contains(&dir) {
                state.settings.extension.allowed_dirs.push(dir);
                mark_settings_dirty(state);
            }
        }
    }
}

pub(crate) fn details_files_tree(
    details: Option<&crate::task::TaskDetails>,
    save_dir: Option<&std::path::Path>,
) -> Vec<FileTreeNode> {
    let Some(details) = details else {
        return Vec::new();
    };
    let tuples: Vec<(u64, String, u64)> = details
        .files
        .iter()
        .map(|f| {
            let rel = std::path::Path::new(&f.path)
                .strip_prefix(save_dir.unwrap_or(std::path::Path::new("")))
                .map(|p| p.to_string_lossy().into_owned())
                .ok()
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| {
                    std::path::Path::new(&f.path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&f.path)
                        .to_string()
                });
            (f.index, rel, f.length)
        })
        .collect();
    crate::ui::components::file_tree::build_tree(&tuples)
}

pub(crate) fn selected_details_indices(state: &Remotrix) -> Vec<u64> {
    state
        .details
        .details
        .as_ref()
        .map(|d| {
            d.files
                .iter()
                .filter(|f| f.selected)
                .map(|f| f.index)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn schedule_details_select_flush(state: &mut Remotrix) -> Task<Message> {
    let Some(gid) = state.details.gid.clone() else {
        return Task::none();
    };
    let selected = selected_details_indices(state);
    if selected.is_empty() {
        return Task::none();
    }
    state.details.pending_select = Some((gid, selected));
    state.details.select_gen += 1;
    let gen = state.details.select_gen;
    Task::perform(
        async move {
            tokio::time::sleep(Duration::from_millis(350)).await;
            gen
        },
        |n| Message::Task(TaskMsg::DetailsFilesFlush(n)),
    )
}

pub(crate) fn spawn_toast(
    state: &mut Remotrix,
    group: ToastGroup,
    kind: ToastKind,
    message: String,
    close_after: Option<Duration>,
    show_close: bool,
) -> u64 {
    state
        .toasts
        .spawn(group, kind, message, close_after, show_close)
}

pub(crate) fn copy_to_clipboard(state: &mut Remotrix, content: String) -> Task<Message> {
    if content.is_empty() {
        return Task::none();
    }
    spawn_toast(
        state,
        ToastGroup::General,
        ToastKind::Success,
        state.fluent.get(Tr::Copied),
        Some(Duration::from_secs(2)),
        false,
    );
    iced::clipboard::write::<Message>(content)
}

pub(crate) fn dismiss_toast(state: &mut Remotrix, id: u64) {
    state.toasts.dismiss(id);
}

pub(crate) const SHUTDOWN_CONFIRM_SECS: u32 = 30;
pub(crate) const SPEED_LIMIT_DEBOUNCE_MS: u64 = 250;

pub(crate) fn schedule_speed_limit_deadline(state: &mut Remotrix, key: SettingKey) {
    state.speed_limit_pending_deadlines.insert(
        key,
        Instant::now() + Duration::from_millis(SPEED_LIMIT_DEBOUNCE_MS),
    );
}

pub(crate) fn flush_speed_limit_debounce(state: &mut Remotrix) {
    if state.speed_limit_pending_deadlines.is_empty() {
        return;
    }
    state.speed_limit_pending_deadlines.clear();
    let opts = state.settings.effective_task_options();
    if state
        .handle
        .cmd_tx
        .send(EngineCmd::ApplyAria2Options { options: opts })
        .is_err()
    {
        tracing::warn!("ui: speed limit flush cmd send failed");
    }
}

pub(crate) fn handle_speed_limit_debounce_tick(state: &mut Remotrix) {
    if state.speed_limit_pending_deadlines.is_empty() {
        return;
    }
    let now = Instant::now();
    let mut ready = false;
    state.speed_limit_pending_deadlines.retain(|_, deadline| {
        if now >= *deadline {
            ready = true;
            false
        } else {
            true
        }
    });
    if !ready {
        return;
    }
    let opts = state.settings.effective_task_options();
    if state
        .handle
        .cmd_tx
        .send(EngineCmd::ApplyAria2Options { options: opts })
        .is_err()
    {
        tracing::warn!("ui: speed limit debounce tick cmd send failed");
    }
}

pub(crate) fn reset_shutdown_card(state: &mut Remotrix) {
    let minutes = state.shutdown.timer_minutes.max(1);
    state.shutdown = crate::shutdown::ShutdownControl {
        timer_minutes: minutes,
        ..Default::default()
    };
}

pub(crate) fn trigger_shutdown_confirm(state: &mut Remotrix) {
    if matches!(state.confirm, Some(ConfirmAction::Shutdown { .. })) {
        return;
    }
    state.confirm = Some(ConfirmAction::Shutdown {
        seconds_left: SHUTDOWN_CONFIRM_SECS,
    });
    state.confirm_anim.open();
}

pub(crate) fn handle_shutdown(
    state: &mut Remotrix,
    msg: crate::message::ShutdownMsg,
) -> Task<Message> {
    use crate::message::ShutdownMsg;
    match msg {
        ShutdownMsg::ToggleCard => {
            state.shutdown.card_open = !state.shutdown.card_open;
        }
        ShutdownMsg::CloseCard => {
            state.shutdown.card_open = false;
        }
        ShutdownMsg::SetAfterComplete(v) => {
            state.shutdown.after_complete = v;
        }
        ShutdownMsg::SetTimerEnabled(v) => {
            state.shutdown.timer_enabled = v;
            if v {
                state.shutdown.timer_deadline = Some(
                    Instant::now() + Duration::from_secs(state.shutdown.timer_minutes as u64 * 60),
                );
            } else {
                state.shutdown.timer_deadline = None;
            }
        }
        ShutdownMsg::SetTimerMinutes(n) => {
            state.shutdown.timer_minutes = n.max(1);
            if state.shutdown.timer_enabled {
                state.shutdown.timer_deadline = Some(
                    Instant::now() + Duration::from_secs(state.shutdown.timer_minutes as u64 * 60),
                );
            }
        }
        ShutdownMsg::ShutdownTick => {
            if state.confirm_anim.is_dismissing() {
                return Task::none();
            }
            if let Some(ConfirmAction::Shutdown { seconds_left }) = state.confirm {
                if seconds_left <= 1 {
                    state.confirm = None;
                    state.confirm_anim.begin_exit();
                    reset_shutdown_card(state);
                    return Task::done(Message::Shutdown(ShutdownMsg::ShutdownNow));
                } else {
                    state.confirm = Some(ConfirmAction::Shutdown {
                        seconds_left: seconds_left - 1,
                    });
                }
            } else if state.shutdown.timer_enabled && state.confirm.is_none() {
                let expired = state
                    .shutdown
                    .timer_deadline
                    .map(|d| Instant::now() >= d)
                    .unwrap_or(false);
                if expired {
                    reset_shutdown_card(state);
                    trigger_shutdown_confirm(state);
                }
            }
        }
        ShutdownMsg::ShutdownNow => {
            return Task::perform(
                async move { crate::shutdown::shutdown_system_blocking() },
                |res| {
                    Message::Shutdown(ShutdownMsg::ShutdownExecuted {
                        ok: res.is_ok(),
                        error: res.err(),
                    })
                },
            );
        }
        ShutdownMsg::ShutdownExecuted { ok, error } => {
            state.confirm = None;
            if ok {
                tracing::info!("system shutdown requested");
            } else if let Some(err) = error {
                let mut args = std::collections::HashMap::new();
                args.insert(
                    std::borrow::Cow::from("error"),
                    std::borrow::Cow::from(err).into(),
                );
                spawn_toast(
                    state,
                    ToastGroup::General,
                    ToastKind::Error,
                    state.fluent.get_args(Tr::ShutdownFailed, &args),
                    Some(Duration::from_secs(6)),
                    true,
                );
            }
        }
    }
    Task::none()
}

pub(crate) fn send_system_notification(
    state: &mut Remotrix,
    title: String,
    body: String,
    buttons: Vec<(String, crate::notify::NotifyAction)>,
    default_action: crate::notify::NotifyAction,
) {
    #[cfg(target_os = "linux")]
    {
        if let Some((handle, actions)) =
            crate::notify::show(&state.notifiers, &title, &body, &buttons)
        {
            let _ = state.notify_tx.send(crate::notify::NotifyEvent {
                handle,
                actions,
                default_action,
            });
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(event) =
            crate::notify::show(&state.notifiers, &title, &body, &buttons, default_action)
        {
            let _ = state.notify_tx.send(event);
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = default_action;
        crate::notify::show(&state.notifiers, &title, &body, &buttons);
    }
}
