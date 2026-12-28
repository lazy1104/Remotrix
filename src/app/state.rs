use super::*;

pub(crate) struct ToastManager {
    pub(crate) toasts: Vec<crate::ui::components::toast::Toast>,
    pub(crate) next_toast_id: u64,
    pub(crate) hovered_toast_id: Option<u64>,
}

impl ToastManager {
    pub(crate) fn new() -> Self {
        Self {
            toasts: Vec::new(),
            next_toast_id: 0,
            hovered_toast_id: None,
        }
    }

    pub(crate) fn push(&mut self, mut toast: crate::ui::components::toast::Toast) -> u64 {
        const CAP: usize = 6;
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        toast.id = id;
        let pos = toast.position;
        let group = toast.group;
        let removed_hovered = matches!(
            self.hovered_toast_id,
            Some(h)
                if self.toasts.iter().any(|t| t.id == h && t.position == pos && t.group == group && t.close_after.is_some())
        );
        // The retained toasts at this position+group are evicted instantly
        // (no scale-out) so the new toast can fade in over the same slot
        // without two animations overlapping.
        self.toasts
            .retain(|t| !(t.position == pos && t.group == group && t.close_after.is_some()));
        if removed_hovered {
            self.hovered_toast_id = None;
        }
        let at_pos = self.toasts.iter().filter(|t| t.position == pos).count();
        if at_pos >= CAP {
            if let Some(idx) = self.toasts.iter().position(|t| t.position == pos) {
                self.toasts.remove(idx);
            }
        }
        toast.remaining = toast.close_after;
        self.toasts.push(toast);
        if let Some(t) = self.toasts.last_mut() {
            t.open();
        }
        id
    }

    pub(crate) fn spawn(
        &mut self,
        group: ToastGroup,
        kind: ToastKind,
        message: String,
        close_after: Option<Duration>,
        show_close: bool,
    ) -> u64 {
        let mut toast = Toast::new(kind, message)
            .group(group)
            .close_after(close_after);
        if show_close {
            toast = toast.show_close();
        }
        self.push(toast)
    }

    pub(crate) fn clear_transient(&mut self) {
        self.toasts.retain(|t| t.close_after.is_none());
        if let Some(h) = self.hovered_toast_id {
            if !self.toasts.iter().any(|t| t.id == h) {
                self.hovered_toast_id = None;
            }
        }
    }

    pub(crate) fn dismiss(&mut self, id: u64) {
        for t in &mut self.toasts {
            if t.id == id && !t.dismissing {
                t.begin_exit();
                if self.hovered_toast_id == Some(id) {
                    self.hovered_toast_id = None;
                }
                return;
            }
        }
    }

    pub(crate) fn hover(&mut self, id: u64) {
        self.hovered_toast_id = Some(id);
    }

    pub(crate) fn unhover(&mut self, id: u64) {
        if self.hovered_toast_id == Some(id) {
            self.hovered_toast_id = None;
        }
    }

    pub(crate) fn tick(&mut self) {
        const TICK: Duration = Duration::from_millis(200);
        let mut expired = Vec::new();
        for toast in self.toasts.iter_mut() {
            if let Some(rem) = toast.remaining.as_mut() {
                if Some(toast.id) != self.hovered_toast_id && !toast.dismissing {
                    if *rem <= TICK {
                        *rem = Duration::ZERO;
                        expired.push(toast.id);
                    } else {
                        *rem -= TICK;
                    }
                }
            }
        }
        for id in expired {
            self.dismiss(id);
        }
    }

    /// Forward an `iced_anim` event to the matching toast's anim. Ignored
    /// if the toast has already been removed.
    pub(crate) fn forward_anim(&mut self, id: u64, event: crate::ui::animation::Event<f32>) {
        for t in &mut self.toasts {
            if t.id == id {
                t.update(event);
                return;
            }
        }
    }

    /// Drop toasts whose exit animation has finished. Returns `true` if any
    /// toast is still animating (used to keep the per-toast subscription
    /// alive; in practice the `animation()` widget drives itself).
    pub(crate) fn prune_completed(&mut self) -> bool {
        let mut any_animating = false;
        let mut changed = false;
        self.toasts.retain(|t| {
            if t.dismissing && !t.is_animating() {
                changed = true;
                return false;
            }
            if t.is_animating() {
                any_animating = true;
            }
            true
        });
        if changed {
            if let Some(h) = self.hovered_toast_id {
                if !self.toasts.iter().any(|t| t.id == h) {
                    self.hovered_toast_id = None;
                }
            }
        }
        any_animating
    }
}

pub(crate) struct EngineUiState {
    pub(crate) aria2_version: Option<String>,
    pub(crate) update_check_in_flight: bool,
    pub(crate) aria2_status: Option<(String, String)>,
    pub(crate) aria2_fetch_error: Option<String>,
    pub(crate) downloading_toast_id: Option<u64>,
    pub(crate) startup_error_toast_id: Option<u64>,
    pub(crate) startup_starting_toast_shown: bool,
    pub(crate) degraded_notified: bool,
    pub(crate) aria2_downloading: bool,
    pub(crate) aria2_downloading_version: Option<String>,
    pub(crate) aria2_download_progress: Option<(u64, u64)>,
    pub(crate) aria2_download_silent: bool,
    pub(crate) app_update_progress: Option<(u64, u64)>,
    pub(crate) app_update_toast_id: Option<u64>,
}

impl EngineUiState {
    pub(crate) fn new() -> Self {
        Self {
            aria2_version: None,
            update_check_in_flight: false,
            aria2_status: None,
            aria2_fetch_error: None,
            downloading_toast_id: None,
            startup_error_toast_id: None,
            startup_starting_toast_shown: false,
            degraded_notified: false,
            aria2_downloading: false,
            aria2_downloading_version: None,
            aria2_download_progress: None,
            aria2_download_silent: false,
            app_update_progress: None,
            app_update_toast_id: None,
        }
    }
}

pub(crate) struct UpdateDialogState {
    pub(crate) offers: Vec<crate::ui::update_dialog::UpdateOffer>,
    pub(crate) changelogs: Vec<crate::ui::update_dialog::ChangelogState>,
    pub(crate) active_tab: usize,
}

/// In-flight touch drag of the window chrome. `origin` is the last window
/// position we committed, `last` the finger position that produced it.
pub(crate) struct TouchDrag {
    pub(crate) finger: iced::touch::Finger,
    pub(crate) origin: iced::Point,
    pub(crate) last: iced::Point,
    pub(crate) ready: bool,
}

pub(crate) struct WindowState {
    pub(crate) maximized: bool,
    pub(crate) show_close_dialog: bool,
    pub(crate) close_dialog_anim: Option<crate::ui::animation::Animated<f32>>,
    pub(crate) close_dialog_dismissing: bool,
    pub(crate) window_id: Option<Id>,
    pub(crate) window_size: iced::Size,
    pub(crate) last_resize: Option<iced::Size>,
    pub(crate) geometry_dirty: bool,
    pub(crate) pending_close: bool,
    pub(crate) closing: bool,
    pub(crate) hidden_to_tray: bool,
    pub(crate) wayland: bool,
    pub(crate) touch_drag: Option<TouchDrag>,
    #[cfg(target_os = "windows")]
    pub(crate) resizing: bool,
    #[cfg(target_os = "windows")]
    pub(crate) resize_quiet: Option<Instant>,
}

impl WindowState {
    pub(crate) fn new(window_size: iced::Size, maximized: bool) -> Self {
        Self {
            maximized,
            show_close_dialog: false,
            close_dialog_anim: None,
            close_dialog_dismissing: false,
            window_id: None,
            window_size,
            last_resize: None,
            geometry_dirty: false,
            pending_close: false,
            closing: false,
            hidden_to_tray: false,
            wayland: is_wayland(),
            touch_drag: None,
            #[cfg(target_os = "windows")]
            resizing: false,
            #[cfg(target_os = "windows")]
            resize_quiet: None,
        }
    }
}

pub(crate) fn is_wayland() -> bool {
    std::env::var("XDG_SESSION_TYPE")
        .map(|t| t.eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
        || std::env::var("WAYLAND_DISPLAY").is_ok()
}

pub(crate) struct EngineRestartState {
    pub(crate) engine_restart_pending: bool,
    pub(crate) engine_restart_in_progress: bool,
    pub(crate) restart_resume_gids: HashSet<String>,
}

impl EngineRestartState {
    pub(crate) fn new() -> Self {
        Self {
            engine_restart_pending: false,
            engine_restart_in_progress: false,
            restart_resume_gids: HashSet::new(),
        }
    }
}

pub(crate) struct TaskTracking {
    pub(crate) paused_gids: HashSet<String>,
    pub(crate) synced_gids: HashSet<String>,
    pub(crate) removed_gids: HashMap<String, Instant>,
    pub(crate) sync_done: bool,
    pub(crate) active_count: usize,
    pub(crate) dirty: HashSet<String>,
    pub(crate) completion_toasted: HashSet<String>,
    pub(crate) error_notified: HashSet<String>,
    /// Tasks the user started in this session. Only these raise a
    /// "download complete" toast / system notification — tasks surfaced by
    /// the startup sync of pre-existing aria2 state are excluded so a
    /// restart does not replay a flood of stale completion notices.
    pub(crate) session_gids: HashSet<String>,
    pub(crate) torrent_files: HashMap<String, PathBuf>,
    pub(crate) torrent_followed: HashSet<String>,
}

impl TaskTracking {
    pub(crate) fn new(active_count: usize) -> Self {
        Self {
            paused_gids: HashSet::new(),
            synced_gids: HashSet::new(),
            removed_gids: HashMap::new(),
            sync_done: false,
            active_count,
            dirty: HashSet::new(),
            completion_toasted: HashSet::new(),
            error_notified: HashSet::new(),
            session_gids: HashSet::new(),
            torrent_files: HashMap::new(),
            torrent_followed: HashSet::new(),
        }
    }
}

pub(crate) struct CtxMenuState {
    pub(crate) target: CtxTarget,
    pub(crate) position: iced::Point,
    pub(crate) clipboard: Option<String>,
}

pub struct Remotrix {
    pub(crate) page: Page,
    pub(crate) task_filter: TaskFilter,
    pub(crate) settings_cat: SettingsCategory,
    pub(crate) tasks: HashMap<String, DownloadTask>,
    pub(crate) task_order: Vec<String>,
    pub(crate) task_list: crate::ui::task_list::TaskListCache,
    pub(crate) handle: EngineHandle,
    pub(crate) event_rx_slot: Arc<Mutex<Option<EventRx>>>,
    pub(crate) wake_rx_slot: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Message>>>>,
    pub(crate) _primary: app_single_instance::PrimaryHandle,
    pub(crate) notifiers: crate::notify::Notifiers,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub(crate) notify_tx: tokio::sync::mpsc::UnboundedSender<crate::notify::NotifyEvent>,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub(crate) notify_rx_slot:
        Arc<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<crate::notify::NotifyEvent>>>>,
    pub(crate) tray: crate::tray::TrayManager,
    pub(crate) tray_rx_slot: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Message>>>>,
    pub(crate) tray_tx: tokio::sync::mpsc::UnboundedSender<Message>,
    pub(crate) ext_msg_rx_slot: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Message>>>>,
    pub(crate) extension_msg_tx: tokio::sync::mpsc::UnboundedSender<Message>,
    pub(crate) stat_cache: Arc<std::sync::Mutex<crate::extension_api::GlobalStatCache>>,
    pub(crate) add_dialog: AddDialogState,
    pub(crate) drop_hover: bool,
    pub(crate) hovered_task_gid: Option<String>,
    pub(crate) about_dialog_visible: bool,
    pub(crate) settings: Settings,
    pub(crate) fluent: Fluent,
    pub(crate) theme: iced::Theme,
    pub(crate) theme_anim: crate::ui::animation::Animated<iced::Theme>,
    pub(crate) sort_menu_open: bool,
    pub(crate) sort_field: SortField,
    pub(crate) sort_order: SortOrder,
    pub(crate) search_query: String,
    pub(crate) task_list_scroll_offset: f32,
    pub(crate) task_list_viewport_height: f32,
    pub(crate) ua_editor: text_editor::Content,
    pub(crate) bt_tracker_editor: text_editor::Content,
    pub(crate) db: Option<Db>,
    pub(crate) details: DetailsDialogState,
    pub(crate) confirm: Option<ConfirmAction>,
    pub(crate) applied_settings: Settings,
    pub(crate) settings_dirty: bool,
    pub(crate) applied_font_family: String,
    pub(crate) restart_pending: bool,
    pub(crate) settings_ui: SettingsUiState,
    pub(crate) ctx_menu: Option<CtxMenuState>,
    pub(crate) ctx_open: Option<(CtxTarget, iced::Point)>,
    pub(crate) input_cursors: CtxMirrors,
    pub(crate) global_speed: Option<(u64, u64)>,
    pub(crate) toasts: ToastManager,
    pub(crate) engine_ui: EngineUiState,
    pub(crate) window: WindowState,
    pub(crate) restart: EngineRestartState,
    pub(crate) tracking: TaskTracking,
    pub(crate) sleep_block_active: bool,
    pub(crate) update_dialog: Option<UpdateDialogState>,
    pub(crate) app_update_in_flight: bool,
    pub(crate) progress_anim: HashMap<String, crate::ui::animation::Animated<f32>>,
    pub(crate) card_anim: HashMap<String, crate::ui::animation::Animated<f32>>,
    pub(crate) pending_removals: HashSet<String>,
    pub(crate) filter_pill: crate::ui::animation::Animated<f32>,
    pub(crate) hud_anim: crate::ui::animation::Animated<f32>,
    pub(crate) border_anim: crate::ui::animation::Animated<f32>,
    pub(crate) add_dialog_anim: crate::ui::animation::DialogAnim,
    pub(crate) about_dialog_anim: crate::ui::animation::DialogAnim,
    pub(crate) details_anim: crate::ui::animation::DialogAnim,
    pub(crate) confirm_anim: crate::ui::animation::DialogAnim,
    pub(crate) update_dialog_anim: crate::ui::animation::DialogAnim,
    pub(crate) shutdown: crate::shutdown::ShutdownControl,
    pub(crate) port_status: std::collections::HashMap<
        crate::port_guard::PortKind,
        (u16, crate::port_guard::PortStatus),
    >,
    pub(crate) speed_limit_popover_open: bool,
    pub(crate) speed_limit_pending_deadlines: HashMap<SettingKey, Instant>,
    pub(crate) custom_color_picker_open: bool,
    pub(crate) custom_color_anchor: iced::Point,
    pub(crate) cached_system_accent: Option<iced::Color>,
}

impl Remotrix {
    pub(crate) fn mark_task_list_dirty(&mut self) {
        self.task_list.mark_dirty();
    }

    pub(crate) fn refresh_task_list_cache(&mut self) {
        self.task_list.refresh(
            &self.tasks,
            &self.task_order,
            self.task_filter,
            self.sort_field,
            self.sort_order,
            &self.search_query,
        );
    }
}
