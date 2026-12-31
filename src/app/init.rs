use super::*;

pub fn init() -> (Remotrix, Task<Message>) {
    config::announce();
    let mut settings = config::load();
    if settings.extension.secret.trim().is_empty() {
        settings.extension.secret = crate::extension_api::generate_secret();
        crate::config::save(&settings);
    }
    std::thread::spawn(|| {
        crate::ui::theme::system_font_families();
    });

    let ua_editor = text_editor::Content::with_text(&settings.aria2.user_agent);
    let bt_tracker_editor =
        text_editor::Content::with_text(&crate::trackers::to_lines(&settings.aria2.bt_tracker));

    let window_w = settings.window_width;
    let window_h = settings.window_height;
    let window_maximized = settings.window_maximized;

    let (handle, event_rx) = crate::engine::spawn_engine();

    let (wake_tx, wake_rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
    let _primary = app_single_instance::start_primary(crate::APP_ID, move || {
        let _ = wake_tx.send(Message::ShowRequested);
    });

    let notifiers = crate::notify::Notifiers::new();
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let (notify_tx, notify_rx) =
        tokio::sync::mpsc::unbounded_channel::<crate::notify::NotifyEvent>();
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let notify_rx_slot: Arc<
        Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<crate::notify::NotifyEvent>>>,
    > = Arc::new(Mutex::new(Some(notify_rx)));

    let (tray_tx, tray_rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
    let tray_rx_slot: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Message>>>> =
        Arc::new(Mutex::new(Some(tray_rx)));
    let tray = crate::tray::TrayManager::new(tray_tx.clone(), true);

    let (ext_msg_tx, ext_msg_rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
    let ext_msg_rx_slot: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Message>>>> =
        Arc::new(Mutex::new(Some(ext_msg_rx)));
    let stat_cache = Arc::new(std::sync::Mutex::new(
        crate::extension_api::GlobalStatCache::default(),
    ));

    let settings_ui = SettingsUiState::new(&settings);
    let add_dialog = AddDialogState::new(settings.download_dir.clone());
    let fluent = Fluent::new(settings.locale);

    let cached_system_accent = theme::detect_system_accent();
    if !theme::system_accent_supported() && settings.follow_system_accent {
        settings.follow_system_accent = false;
        crate::config::save(&settings);
    }

    let theme = theme::build_iced(
        settings_accent(&settings, cached_system_accent),
        theme::resolve_mode(settings.theme_mode, None),
    );
    let (db, db_open_failed) = match crate::config::db_path() {
        Some(p) => match Db::open(&p) {
            Ok(d) => (Some(d), false),
            Err(e) => {
                tracing::error!(error = %e, "db open failed");
                (None, true)
            }
        },
        None => (None, false),
    };
    let (tasks, task_order) = if let Some(ref db) = db {
        let loaded = db.load_all();
        let order: Vec<String> = loaded.iter().map(|t| t.gid.clone()).collect();
        let map: HashMap<String, DownloadTask> =
            loaded.into_iter().map(|t| (t.gid.clone(), t)).collect();
        (map, order)
    } else {
        (HashMap::new(), Vec::new())
    };
    let active_count = tasks
        .values()
        .filter(|t| t.status == TaskStatus::Active)
        .count();

    let mut state = Remotrix {
        page: Page::Tasks,
        task_filter: TaskFilter::All,
        settings_cat: SettingsCategory::General,
        tasks,
        task_order,
        task_list: crate::ui::task_list::TaskListCache::new(),
        handle,
        event_rx_slot: Arc::new(Mutex::new(Some(event_rx))),
        wake_rx_slot: Arc::new(Mutex::new(Some(wake_rx))),
        _primary,
        notifiers,
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        notify_tx,
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        notify_rx_slot,
        tray,
        tray_rx_slot,
        tray_tx,
        ext_msg_rx_slot,
        extension_msg_tx: ext_msg_tx.clone(),
        stat_cache,
        add_dialog,
        drop_hover: false,
        hovered_task_gid: None,
        about_dialog_visible: false,
        applied_settings: settings.clone(),
        settings_dirty: false,
        applied_font_family: settings.font_family.clone(),
        restart_pending: false,
        settings,
        fluent,
        theme: theme.clone(),
        theme_anim: crate::ui::animation::Animated::transition(
            theme,
            crate::ui::animation::ease_in_out_quad(crate::ui::animation::ANIM_THEME_MS),
        ),
        sort_menu_open: false,
        sort_field: SortField::AddedTime,
        sort_order: SortOrder::Desc,
        search_query: String::new(),
        task_list_scroll_offset: 0.0,
        task_list_viewport_height: (window_h - 240.0).max(240.0),
        ua_editor,
        bt_tracker_editor,
        db,
        details: DetailsDialogState::new(),
        confirm: None,
        settings_ui,
        ctx_menu: None,
        ctx_open: None,
        input_cursors: init_ctx_mirrors(),
        global_speed: None,
        toasts: ToastManager::new(),
        engine_ui: EngineUiState::new(),
        window: WindowState::new(iced::Size::new(window_w, window_h), window_maximized),
        restart: EngineRestartState::new(),
        tracking: TaskTracking::new(active_count),
        sleep_block_active: false,
        update_dialog: None,
        app_update_in_flight: false,
        progress_anim: HashMap::new(),
        card_anim: HashMap::new(),
        pending_removals: HashSet::new(),
        filter_pill: crate::ui::animation::Animated::transition(
            0.0,
            crate::ui::animation::ease_in_out_quad(crate::ui::animation::ANIM_LIGHT_ENTER_MS),
        ),
        hud_anim: crate::ui::animation::Animated::transition(
            0.0,
            crate::ui::animation::ease_out_cubic(crate::ui::animation::ANIM_STANDARD_ENTER_MS),
        ),
        border_anim: crate::ui::animation::Animated::transition(
            0.0,
            crate::ui::animation::ease_out_cubic(crate::ui::animation::ANIM_STANDARD_ENTER_MS),
        ),
        add_dialog_anim: Default::default(),
        about_dialog_anim: Default::default(),
        details_anim: Default::default(),
        confirm_anim: Default::default(),
        update_dialog_anim: Default::default(),
        shutdown: crate::shutdown::ShutdownControl {
            timer_minutes: 30,
            ..Default::default()
        },
        port_status: std::collections::HashMap::new(),
        speed_limit_popover_open: false,
        speed_limit_pending_deadlines: HashMap::new(),
        custom_color_picker_open: false,
        custom_color_anchor: iced::Point::ORIGIN,
        cached_system_accent,
    };

    let pending_url_handoff = crate::url_handoff::has_pending_urls();
    state.window.hidden_to_tray = crate::autostart::is_autostart_launch()
        && state.settings.start_hidden_on_autostart
        && !pending_url_handoff;
    if consume_pending_url_handoff(&mut state) {
        state.window.hidden_to_tray = false;
    }

    let ext_on_dialog: Option<
        Box<dyn Fn(crate::extension_api::ExternalDownload) + Send + Sync + 'static>,
    > = Some(Box::new(move |download| {
        let _ = ext_msg_tx.send(Message::Extension(ExtensionMsg::ShowAddDialog(download)));
    }));
    crate::extension_api::spawn_server(
        state.handle.cmd_tx.clone(),
        state.stat_cache.clone(),
        ext_on_dialog,
        None,
        state.extension_msg_tx.clone(),
    );

    refresh_tray(&mut state);
    state.refresh_task_list_cache();

    if db_open_failed {
        state.toasts.spawn(
            ToastGroup::General,
            ToastKind::Warning,
            state.fluent.get(crate::i18n::Tr::DatabaseError),
            Some(Duration::from_secs(6)),
            true,
        );
    }

    sync_sleep_block(&mut state);

    (
        state,
        Task::batch([
            Task::done(Message::Settings(SettingsMsg::CheckTrackerAutoSync {
                startup: true,
            })),
            Task::done(Message::Settings(SettingsMsg::CheckPendingUpdates)),
        ]),
    )
}

pub fn app_title(_state: &Remotrix) -> String {
    "Remotrix".to_string()
}

pub fn theme(state: &Remotrix) -> iced::Theme {
    state.theme.clone()
}
