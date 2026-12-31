use super::*;

pub(crate) fn pick_path(window_id: Option<Id>, id: PathPickerId) -> Task<Message> {
    pub(crate) fn configure(id: PathPickerId) -> rfd::AsyncFileDialog {
        let dialog = rfd::AsyncFileDialog::new();
        match id {
            PathPickerId::DownloadDir => dialog.set_title("Select folder"),
            PathPickerId::SaveDir => dialog.set_title("Select folder"),
            PathPickerId::Torrent => dialog
                .set_title("Select torrent file")
                .add_filter("Torrent", &["torrent"]),
            PathPickerId::Metalink => dialog
                .set_title("Select metalink file")
                .add_filter("Metalink", &["metalink", "meta4"]),
            PathPickerId::Ed2kServerList => dialog
                .set_title("Select server.met")
                .add_filter("ED2K server list", &["met"])
                .add_filter("All files", &["*"]),
            PathPickerId::Ed2kNodeList => dialog
                .set_title("Select nodes.dat")
                .add_filter("Kad nodes", &["dat"])
                .add_filter("All files", &["*"]),
            PathPickerId::CustomAria2Dir
            | PathPickerId::CustomAppDataDir
            | PathPickerId::CustomLogDir
            | PathPickerId::ExtensionAllowedDir => dialog.set_title("Select folder"),
        }
    }

    pub(crate) fn run(id: PathPickerId, dialog: rfd::AsyncFileDialog) -> Task<Message> {
        Task::perform(
            async move {
                let handle = match id {
                    PathPickerId::DownloadDir
                    | PathPickerId::SaveDir
                    | PathPickerId::CustomAria2Dir
                    | PathPickerId::CustomAppDataDir
                    | PathPickerId::CustomLogDir
                    | PathPickerId::ExtensionAllowedDir => dialog.pick_folder().await,
                    PathPickerId::Torrent
                    | PathPickerId::Metalink
                    | PathPickerId::Ed2kServerList
                    | PathPickerId::Ed2kNodeList => dialog.pick_file().await,
                };
                handle.map(|h| h.path().to_path_buf())
            },
            move |picked| Message::Add(AddMsg::PathPicked(id, picked)),
        )
    }

    if let Some(window_id) = window_id {
        iced::window::run(window_id, move |handle| {
            run(id, configure(id).set_parent(handle))
        })
        .then(|inner| inner)
    } else {
        run(id, configure(id))
    }
}

pub(crate) fn open_path_in_manager(p: PathBuf) -> Task<Message> {
    if p.as_os_str().is_empty() {
        return Task::none();
    }
    let target = if p.is_dir() {
        p
    } else {
        p.parent()
            .filter(|q| !q.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or(p)
    };
    Task::perform(
        async move {
            let _ = open::that(&target);
        },
        |_| Message::Noop,
    )
}

pub(crate) fn continue_close_flow(state: &mut Remotrix) -> Task<Message> {
    if state.settings.close_to_tray && state.tray.enabled() {
        return hide_to_tray(state);
    }
    state.window.show_close_dialog = true;
    open_close_dialog(state);
    Task::none()
}

pub(crate) fn open_close_dialog(state: &mut Remotrix) {
    state.window.close_dialog_anim = Some(
        crate::ui::animation::Animated::transition(
            0.0,
            crate::ui::animation::ease_out_cubic(crate::ui::animation::ANIM_HEAVY_ENTER_MS),
        )
        .to(1.0),
    );
    state.window.close_dialog_dismissing = false;
}

pub(crate) fn hide_to_tray(state: &mut Remotrix) -> Task<Message> {
    state.window.show_close_dialog = false;
    state.window.close_dialog_anim = None;
    state.window.close_dialog_dismissing = false;
    state.window.hidden_to_tray = true;
    flush_dirty(state);
    clear_background_caches(state);
    refresh_tray(state);
    tracing::info!(
        wayland = state.window.wayland,
        window_id = state.window.window_id.is_some(),
        "hide to tray"
    );
    let Some(id) = state.window.window_id else {
        return Task::none();
    };
    if state.window.wayland {
        iced::window::minimize::<Message>(id, true)
    } else {
        iced::window::set_mode::<Message>(id, iced::window::Mode::Hidden)
    }
}

fn clear_background_caches(state: &mut Remotrix) {
    let pending: Vec<String> = state.pending_removals.iter().cloned().collect();
    for gid in pending {
        crate::app::finalize_task_removal(state, &gid);
    }
    state.progress_anim.clear();
    state.card_anim.clear();
    state.hovered_task_gid = None;
    state.ctx_menu = None;
    state.ctx_open = None;
    state.sort_menu_open = false;
    state.toasts.clear_transient();
    state.fluent.clear_cache();
}

pub(crate) fn restore_window_from_tray_wayland(state: &mut Remotrix) -> Task<Message> {
    let task = restore_window_from_tray(state);
    if state.window.wayland {
        let title = state.fluent.get(Tr::TrayWaylandFocusTitle);
        let body = state.fluent.get(Tr::TrayWaylandFocusBody);
        send_system_notification(
            state,
            title,
            body,
            vec![],
            crate::notify::NotifyAction::ActivateWindow,
        );
    }
    task
}

pub(crate) fn restore_window_from_tray(state: &mut Remotrix) -> Task<Message> {
    if state.window.hidden_to_tray {
        state.window.hidden_to_tray = false;
        refresh_tray(state);
    }
    let mut task = Task::none();
    if let Some(id) = state.window.window_id {
        task = iced::window::set_mode::<Message>(id, iced::window::Mode::Windowed)
            .chain(iced::window::gain_focus(id));
    }
    task
}

pub(crate) fn open_add_dialog(state: &mut Remotrix) {
    state.add_dialog.save_picker.close_history();
    state
        .add_dialog
        .open(state.settings.download_dir.clone(), state.settings.split);
    state.add_dialog_anim.open();
}

pub(crate) fn open_add_dialog_with_urls(state: &mut Remotrix, urls: Vec<String>) {
    if urls.is_empty() {
        return;
    }
    if state.add_dialog.is_visible() {
        state
            .add_dialog
            .apply_payload(crate::clipboard_watch::ClipboardPayload::Urls(urls));
        return;
    }
    state.add_dialog.save_picker.close_history();
    state
        .add_dialog
        .open(state.settings.download_dir.clone(), state.settings.split);
    state.add_dialog.set_urls(urls);
    state.add_dialog_anim.open();
}

pub(crate) fn consume_pending_url_handoff(state: &mut Remotrix) -> bool {
    let urls = crate::url_handoff::take_pending_urls();
    if urls.is_empty() {
        return false;
    }
    open_add_dialog_with_urls(state, urls);
    true
}

pub(crate) fn refresh_tray(state: &mut Remotrix) {
    if !state.tray.enabled() {
        return;
    }
    let summary = tray_summary(state);
    state.tray.refresh(&summary);
}

pub(crate) fn tray_summary(state: &Remotrix) -> crate::tray::TraySummary {
    let active = state.tracking.active_count;
    let paused = state.tracking.paused_gids.len();
    let total = state.tasks.len();
    let (down_speed, up_speed) = if active > 0 {
        state.global_speed.unwrap_or((0, 0))
    } else {
        (0, 0)
    };
    let mut args = std::collections::HashMap::new();
    args.insert(
        std::borrow::Cow::from("down"),
        crate::task::format_speed(down_speed).into(),
    );
    args.insert(
        std::borrow::Cow::from("up"),
        crate::task::format_speed(up_speed).into(),
    );
    args.insert(std::borrow::Cow::from("active"), (active as i64).into());
    let labels = crate::tray::TrayLabels {
        show: state.fluent.get(Tr::TrayShow),
        hide: state.fluent.get(Tr::TrayHide),
        new: state.fluent.get(Tr::TrayNewDownload),
        pause_all: state.fluent.get(Tr::TrayPauseAll),
        start_all: state.fluent.get(Tr::TrayStartAll),
        open_dir: state.fluent.get(Tr::TrayOpenFolder),
        settings: state.fluent.get(Tr::TraySettings),
        quit: state.fluent.get(Tr::TrayQuit),
        tooltip: state.fluent.get_args(Tr::TrayTooltip, &args),
    };
    crate::tray::TraySummary {
        active,
        paused,
        total,
        download_dir: state.settings.download_dir.clone(),
        engine_degraded: state.engine_ui.aria2_fetch_error.is_some(),
        hidden: state.window.hidden_to_tray,
        labels,
    }
}
