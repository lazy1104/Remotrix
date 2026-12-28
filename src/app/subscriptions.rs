use super::*;

pub(crate) struct EventSlot(Arc<Mutex<Option<EventRx>>>);

impl Hash for EventSlot {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl PartialEq for EventSlot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for EventSlot {}

impl Clone for EventSlot {
    fn clone(&self) -> Self {
        EventSlot(self.0.clone())
    }
}

pub(crate) struct WakeSlot(Arc<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Message>>>>);

impl Hash for WakeSlot {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl PartialEq for WakeSlot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for WakeSlot {}

impl Clone for WakeSlot {
    fn clone(&self) -> Self {
        WakeSlot(self.0.clone())
    }
}

pub(crate) fn build_wake_stream(slot: &WakeSlot) -> impl iced::futures::Stream<Item = Message> {
    let rx = {
        let mut guard = slot.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.take()
    };
    iced::stream::channel(
        4,
        move |mut sender: iced::futures::channel::mpsc::Sender<Message>| async move {
            if let Some(mut rx) = rx {
                while let Some(msg) = rx.recv().await {
                    let _ = sender.send(msg).await;
                }
            }
        },
    )
}

pub(crate) fn engine_event_gid(event: &EngineEvent) -> Option<&str> {
    match event {
        EngineEvent::Added { gid, .. }
        | EngineEvent::Progress { gid, .. }
        | EngineEvent::TorrentAdded { gid, .. }
        | EngineEvent::TaskDetails { gid, .. }
        | EngineEvent::TaskDetailsFailed { gid }
        | EngineEvent::SelectFilesFailed { gid }
        | EngineEvent::TaskAdvancedLoaded { gid, .. }
        | EngineEvent::TaskAdvancedLoadFailed { gid }
        | EngineEvent::TaskAdvancedApplied { gid, .. }
        | EngineEvent::TaskAdvancedApplyFailed { gid }
        | EngineEvent::Ed2kSearchStarted { gid }
        | EngineEvent::Ed2kSearchResults { gid, .. }
        | EngineEvent::Ed2kSearchFailed { gid, .. } => Some(gid.as_str()),
        EngineEvent::Removed(gid) => Some(gid.as_str()),
        _ => None,
    }
}

pub(crate) fn coalesce_engine_events(events: Vec<EngineEvent>) -> Vec<EngineEvent> {
    let mut merged: Vec<EngineEvent> = Vec::with_capacity(events.len());
    let mut progress_index: HashMap<String, usize> = HashMap::new();
    for ev in events {
        if let EngineEvent::Progress { .. } = &ev {
            let gid = engine_event_gid(&ev).unwrap_or_default().to_string();
            if let Some(&idx) = progress_index.get(&gid) {
                let same_status = match (&merged[idx], &ev) {
                    (
                        EngineEvent::Progress { status: old, .. },
                        EngineEvent::Progress { status: new, .. },
                    ) => old == new,
                    _ => false,
                };
                if same_status {
                    merged[idx] = ev;
                    continue;
                }
            }
            progress_index.insert(gid, merged.len());
            merged.push(ev);
        } else {
            if let Some(gid) = engine_event_gid(&ev).map(str::to_owned) {
                progress_index.remove(&gid);
            }
            merged.push(ev);
        }
    }
    merged
}

pub(crate) fn build_engine_stream(slot: &EventSlot) -> impl iced::futures::Stream<Item = Message> {
    let rx = {
        let mut guard = slot.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.take()
    };
    iced::stream::channel(
        64,
        move |mut sender: iced::futures::channel::mpsc::Sender<Message>| async move {
            if let Some(mut rx) = rx {
                let mut batch: Vec<EngineEvent> = Vec::new();
                loop {
                    let Some(first) = rx.recv().await else {
                        break;
                    };
                    batch.clear();
                    batch.push(first);
                    while let Ok(ev) = rx.try_recv() {
                        batch.push(ev);
                    }
                    let merged = coalesce_engine_events(std::mem::take(&mut batch));
                    let mut send_failed = false;
                    for ev in merged {
                        if sender
                            .send(Message::Engine(EngineMsg::Event(Box::new(ev))))
                            .await
                            .is_err()
                        {
                            send_failed = true;
                            break;
                        }
                    }
                    if send_failed {
                        break;
                    }
                }
            }
        },
    )
}

pub(crate) fn build_system_dark_stream(
) -> Pin<Box<dyn iced::futures::Stream<Item = Message> + Send>> {
    let stream = theme::system_dark_stream();
    Box::pin(iced::futures::stream::unfold(
        stream,
        |mut stream| async move {
            iced::futures::StreamExt::next(&mut stream)
                .await
                .map(|dark| {
                    (
                        Message::Settings(SettingsMsg::SystemDarkChanged(dark)),
                        stream,
                    )
                })
        },
    ))
}

pub(crate) fn build_system_accent_stream(
) -> Pin<Box<dyn iced::futures::Stream<Item = Message> + Send>> {
    let stream = theme::system_accent_stream();
    Box::pin(iced::futures::stream::unfold(
        stream,
        |mut stream| async move {
            iced::futures::StreamExt::next(&mut stream).await.map(|c| {
                (
                    Message::Settings(SettingsMsg::SystemAccentChanged(Some(c))),
                    stream,
                )
            })
        },
    ))
}

pub(crate) fn signal_stream() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(
        4,
        |mut sender: iced::futures::channel::mpsc::Sender<Message>| async move {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{signal, SignalKind};
                let mut term = signal(SignalKind::terminate()).ok();
                let mut int = signal(SignalKind::interrupt()).ok();
                tokio::select! {
                    _ = async {
                        if let Some(ref mut t) = term {
                            let _ = t.recv().await;
                        }
                    }, if term.is_some() => {}
                    _ = async {
                        if let Some(ref mut i) = int {
                            let _ = i.recv().await;
                        }
                    }, if int.is_some() => {}
                    else => {
                        std::future::pending::<()>().await;
                    }
                }
                tracing::info!("termination signal received");
            }
            #[cfg(not(unix))]
            {
                std::future::pending::<()>().await;
            }
            let _ = sender
                .send(Message::Window(WindowMsg::ShutdownRequested))
                .await;
        },
    )
}

pub fn subscription(state: &Remotrix) -> Subscription<Message> {
    let hidden = state.window.hidden_to_tray;
    let engine =
        Subscription::run_with(EventSlot(state.event_rx_slot.clone()), build_engine_stream);

    let wake = Subscription::run_with(WakeSlot(state.wake_rx_slot.clone()), build_wake_stream);

    let extension = Subscription::run_with(
        ExtensionSlot(state.ext_msg_rx_slot.clone()),
        build_extension_stream,
    );

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let notify = Subscription::run_with(
        crate::notify::NotifySlot(state.notify_rx_slot.clone()),
        crate::notify::build_notify_stream,
    );

    let tray = Subscription::run_with(
        crate::tray::TraySlot(state.tray_rx_slot.clone()),
        crate::tray::build_tray_stream,
    );

    let open = iced::window::open_events().map(|id| Message::Window(WindowMsg::WindowOpened(id)));
    let close =
        iced::window::close_requests().map(|_id| Message::Window(WindowMsg::CloseRequested));
    let focus = iced::event::listen_with(|event, _status, window| match event {
        iced::event::Event::Window(iced::window::Event::Focused) => {
            Some(Message::Window(WindowMsg::WindowFocused(window)))
        }
        _ => None,
    });

    let ctx_cursor = iced::event::listen_with(handle_cursor_event);

    let files = iced::event::listen_with(|event, _status, _window| match event {
        iced::event::Event::Window(iced::window::Event::FileHovered(_path)) => {
            Some(Message::Add(AddMsg::FileHovered))
        }
        iced::event::Event::Window(iced::window::Event::FileDropped(path)) => {
            Some(Message::Add(AddMsg::FileDropped(path)))
        }
        iced::event::Event::Window(iced::window::Event::FilesHoveredLeft) => {
            Some(Message::Add(AddMsg::FilesHoveredLeft))
        }
        _ => None,
    });

    let flush_interval = if hidden {
        Duration::from_secs(5)
    } else {
        Duration::from_millis(1000)
    };
    let flush = iced::time::every(flush_interval).map(|_| Message::Window(WindowMsg::FlushDirty));

    let resizes = iced::window::resize_events()
        .map(|(_id, size)| Message::Window(WindowMsg::WindowResized(size)));

    #[cfg(target_os = "windows")]
    let resize_tick = if state.window.resizing {
        iced::time::every(Duration::from_millis(RESIZE_TICK_MS))
            .map(|_| Message::Window(WindowMsg::ResizeTick))
    } else {
        Subscription::none()
    };

    let persist_periodic = if hidden {
        Subscription::none()
    } else {
        iced::time::every(Duration::from_millis(2000))
            .map(|_| Message::Window(WindowMsg::PersistWindowGeometry))
    };

    let refresh = if !hidden && state.details.is_visible() {
        iced::time::every(Duration::from_millis(2000))
            .map(|_| Message::Task(TaskMsg::RefreshTaskDetails))
    } else {
        Subscription::none()
    };

    let toast_tick = if !hidden && state.toasts.toasts.iter().any(|t| t.remaining.is_some()) {
        iced::time::every(Duration::from_millis(200)).map(|_| Message::Toast(ToastMsg::ToastTick))
    } else {
        Subscription::none()
    };

    let signals = Subscription::run_with((), |_| signal_stream());

    let system_dark = if state.settings.theme_mode == theme::ThemeMode::System {
        Subscription::run(build_system_dark_stream)
    } else {
        Subscription::none()
    };

    let system_accent = if state.settings.follow_system_accent && theme::system_accent_supported() {
        Subscription::run(build_system_accent_stream)
    } else {
        Subscription::none()
    };

    let tracker_auto_sync = if state.settings.tracker.auto_sync {
        iced::time::every(Duration::from_secs(3600))
            .map(|_| Message::Settings(SettingsMsg::CheckTrackerAutoSync { startup: false }))
    } else {
        Subscription::none()
    };

    let auto_update = if state.settings.update.enabled {
        iced::time::every(Duration::from_secs(3600))
            .map(|_| Message::Settings(SettingsMsg::CheckAutoUpdate { startup: false }))
    } else {
        Subscription::none()
    };

    let ed2k_bootstrap_auto_sync = if state.settings.aria2.ed2k_bootstrap_auto_sync {
        let hours = state
            .settings
            .aria2
            .ed2k_bootstrap_sync_interval_hours
            .max(1);
        iced::time::every(Duration::from_secs(hours as u64 * 3600))
            .map(|_| Message::Settings(SettingsMsg::Ed2kBootstrapSyncNow))
    } else {
        Subscription::none()
    };

    let shutdown_tick = if state.shutdown.timer_enabled
        || matches!(state.confirm, Some(ConfirmAction::Shutdown { .. }))
    {
        iced::time::every(Duration::from_secs(1))
            .map(|_| Message::Shutdown(crate::message::ShutdownMsg::ShutdownTick))
    } else {
        Subscription::none()
    };

    let scroll_anim_tick = if !hidden && crate::ui::scroll_anim::is_any_active() {
        iced::time::every(Duration::from_millis(16)).map(|_| Message::ScrollAnimTick)
    } else {
        Subscription::none()
    };

    let border_anim_tick =
        if !hidden && (is_background_busy(state) || state.border_anim.is_animating()) {
            iced::time::every(Duration::from_millis(16)).map(|_| Message::BorderAnimTick)
        } else {
            Subscription::none()
        };

    let theme_tick = if !hidden && state.theme_anim.is_animating() {
        iced::time::every(Duration::from_millis(16)).map(Message::ThemeTick)
    } else {
        Subscription::none()
    };

    let speed_limit_tick = if !state.speed_limit_pending_deadlines.is_empty() {
        iced::time::every(Duration::from_millis(100)).map(|_| Message::SpeedLimitDebounceTick)
    } else {
        Subscription::none()
    };

    Subscription::batch(vec![
        engine,
        wake,
        extension,
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        notify,
        tray,
        open,
        close,
        focus,
        ctx_cursor,
        files,
        flush,
        resizes,
        #[cfg(target_os = "windows")]
        resize_tick,
        persist_periodic,
        refresh,
        toast_tick,
        scroll_anim_tick,
        signals,
        tracker_auto_sync,
        auto_update,
        ed2k_bootstrap_auto_sync,
        shutdown_tick,
        speed_limit_tick,
        border_anim_tick,
        theme_tick,
        system_dark,
        system_accent,
    ])
}

#[derive(Clone)]
pub(crate) struct ExtensionSlot(Arc<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Message>>>>);

impl std::hash::Hash for ExtensionSlot {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl PartialEq for ExtensionSlot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ExtensionSlot {}

pub(crate) fn build_extension_stream(
    slot: &ExtensionSlot,
) -> impl iced::futures::Stream<Item = Message> {
    let rx = {
        let mut guard = slot.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.take()
    };
    iced::stream::channel(
        1,
        move |mut sender: iced::futures::channel::mpsc::Sender<Message>| async move {
            if let Some(mut rx) = rx {
                while let Some(msg) = rx.recv().await {
                    let _ = sender.send(msg).await;
                }
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn progress(gid: &str, status: &str, downloaded: u64) -> EngineEvent {
        EngineEvent::Progress {
            gid: gid.to_string(),
            name: "file.bin".to_string(),
            downloaded,
            total: 100,
            speed: 0,
            upload_speed: 0,
            status: status.to_string(),
            connections: 0,
            info_hash: None,
            is_seeding: false,
            error_code: None,
            error_message: None,
        }
    }

    pub(crate) fn downloaded_of(event: &EngineEvent) -> u64 {
        match event {
            EngineEvent::Progress { downloaded, .. } => *downloaded,
            _ => panic!("expected progress"),
        }
    }

    #[test]
    pub(crate) fn coalesce_keeps_latest_progress_for_same_gid_and_status() {
        let merged = coalesce_engine_events(vec![
            progress("a", "active", 1),
            EngineEvent::GlobalSpeed {
                download: 10,
                upload: 0,
            },
            progress("a", "active", 2),
            progress("b", "active", 3),
        ]);
        assert_eq!(merged.len(), 3);
        assert_eq!(downloaded_of(&merged[0]), 2);
        assert!(matches!(merged[1], EngineEvent::GlobalSpeed { .. }));
        assert_eq!(downloaded_of(&merged[2]), 3);
    }

    #[test]
    pub(crate) fn coalesce_preserves_status_transitions_and_events_after_remove() {
        let merged = coalesce_engine_events(vec![
            progress("a", "active", 1),
            progress("a", "complete", 100),
            EngineEvent::Removed("a".to_string()),
            progress("a", "active", 2),
            progress("a", "active", 3),
        ]);
        assert_eq!(merged.len(), 4);
        assert_eq!(downloaded_of(&merged[0]), 1);
        assert_eq!(downloaded_of(&merged[1]), 100);
        assert!(matches!(merged[2], EngineEvent::Removed(ref g) if g == "a"));
        assert_eq!(downloaded_of(&merged[3]), 3);
    }
}
