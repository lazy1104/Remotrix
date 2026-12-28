use super::*;

pub(crate) fn settings_accent(
    settings: &Settings,
    cached_system_accent: Option<iced::Color>,
) -> iced::Color {
    if settings.follow_system_accent {
        if let Some(c) = cached_system_accent {
            return c;
        }
    }
    theme::accent_color(&settings.theme_color)
}

pub(crate) fn rebuild_theme(state: &mut Remotrix) {
    let dark = theme::resolve_mode(state.settings.theme_mode, None);
    let target = theme::build_iced(
        settings_accent(&state.settings, state.cached_system_accent),
        dark,
    );
    state.theme_anim.set_target(target);
    state.theme = state.theme_anim.value().clone();
}

pub(crate) fn sync_geometry_to_settings(state: &mut Remotrix) {
    state.settings.window_width = state.window.window_size.width;
    state.settings.window_height = state.window.window_size.height;
    state.settings.window_maximized = state.window.maximized;
    state.applied_settings.window_width = state.window.window_size.width;
    state.applied_settings.window_height = state.window.window_size.height;
    state.applied_settings.window_maximized = state.window.maximized;
}

pub(crate) fn mark_settings_dirty(state: &mut Remotrix) {
    state.settings_dirty = state.settings != state.applied_settings;
}

pub(crate) fn revert_apply_settings(state: &mut Remotrix) {
    state.settings = state.applied_settings.clone();
    if let Err(e) = crate::autostart::set_enabled(state.settings.autostart_enabled) {
        tracing::warn!(error = %e, "autostart sync failed on revert");
    }
    state.settings_dirty = false;
    state
        .settings_ui
        .download_picker
        .set_value(state.settings.download_dir.to_string_lossy());
    state
        .settings_ui
        .ed2k_server_list_picker
        .set_value(state.settings.aria2.ed2k_server_list.clone());
    state
        .settings_ui
        .ed2k_node_list_picker
        .set_value(state.settings.aria2.ed2k_node_list.clone());
    state
        .settings_ui
        .aria2_dir_picker
        .set_value(state.settings.last_resolved.aria2_bin_dir.to_string_lossy());
    state
        .settings_ui
        .app_data_dir_picker
        .set_value(state.settings.last_resolved.app_data_dir.to_string_lossy());
    state
        .settings_ui
        .log_dir_picker
        .set_value(state.settings.last_resolved.log_dir.to_string_lossy());
    state.ua_editor = text_editor::Content::with_text(&state.settings.aria2.user_agent);
    state.bt_tracker_editor = text_editor::Content::with_text(&crate::trackers::to_lines(
        &state.settings.aria2.bt_tracker,
    ));
    crate::logging::set_app_level(&state.settings.log.app_level);
    sync_sleep_block(state);
}

pub(crate) fn sync_sleep_block(state: &mut Remotrix) {
    let should = state.applied_settings.prevent_sleep && state.tracking.active_count > 0;
    if should == state.sleep_block_active {
        return;
    }
    crate::power::set_sleep_blocked(should);
    state.sleep_block_active = should;
}

pub(crate) fn apply_settings(state: &mut Remotrix) -> bool {
    config::save(&state.settings);
    if let Err(e) = crate::autostart::set_enabled(state.settings.autostart_enabled) {
        tracing::warn!(error = %e, "autostart sync failed");
        spawn_toast(
            state,
            ToastGroup::General,
            ToastKind::Error,
            state.fluent.get(Tr::LaunchOnStartupFailed),
            Some(Duration::from_secs(5)),
            false,
        );
    }
    crate::logging::set_app_level(&state.settings.log.app_level);
    let opts = state.settings.effective_task_options();
    tracing::info!(
        app_log_level = %state.settings.log.app_level,
        engine_log_level = %state.settings.log.engine_level,
        "ui: apply settings"
    );
    if state
        .handle
        .cmd_tx
        .send(EngineCmd::ApplyAria2Options { options: opts })
        .is_err()
    {
        tracing::warn!("ui: apply aria2 options cmd send failed");
    }
    if state
        .handle
        .cmd_tx
        .send(EngineCmd::ReloadSchedules)
        .is_err()
    {
        tracing::warn!("ui: reload schedules cmd send failed");
    }
    let restart_needed = state
        .settings
        .aria2
        .engine_restart_needed(&state.applied_settings.aria2);
    if restart_needed && state.handle.cmd_tx.send(EngineCmd::RestartEngine).is_err() {
        tracing::warn!("ui: restart engine cmd send failed");
    }
    state.restart.engine_restart_pending = restart_needed
        || state.settings.log.engine_level != state.applied_settings.log.engine_level;
    let ext_changed = state.settings.extension != state.applied_settings.extension;
    if ext_changed {
        let msg = if state.settings.extension.enabled {
            Tr::ExtensionRestarting
        } else {
            Tr::ExtensionStopped
        };
        spawn_toast(
            state,
            ToastGroup::Engine,
            ToastKind::Normal,
            state.fluent.get(msg),
            Some(Duration::from_secs(3)),
            false,
        );
        let on_dialog: Option<
            Box<dyn Fn(crate::extension_api::ExternalDownload) + Send + Sync + 'static>,
        > = Some(Box::new({
            let tx = state.extension_msg_tx.clone();
            move |download| {
                let _ = tx.send(Message::Extension(ExtensionMsg::ShowAddDialog(download)));
            }
        }));
        let tx = state.extension_msg_tx.clone();
        let on_ready: Option<Box<dyn Fn(bool) + Send + Sync + 'static>> =
            Some(Box::new(move |ok| {
                let _ = tx.send(Message::Extension(ExtensionMsg::ServerRestarted { ok }));
            }));
        crate::extension_api::spawn_server(
            state.handle.cmd_tx.clone(),
            state.stat_cache.clone(),
            on_dialog,
            on_ready,
            state.extension_msg_tx.clone(),
        );
    }
    crate::config::install::apply_url_scheme_registration(&state.settings.url_schemes);
    crate::extension_api::update_runtime_settings(&state.settings);
    state.applied_settings = state.settings.clone();
    state.settings_dirty = false;
    sync_sleep_block(state);
    restart_needed
}
