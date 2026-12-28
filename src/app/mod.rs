use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use iced::futures::SinkExt;
use iced::widget::text_editor;
use iced::window::Id;
use iced::{Element, Subscription, Task};

use crate::config::{self, Settings};
use crate::db::Db;
use crate::engine::{EngineCmd, EngineEvent, EngineHandle, EventRx};
use crate::i18n::{Fluent, Tr};
use crate::message::{
    AddField, AddMsg, ConfirmAction, CtxTarget, EngineMsg, ExtensionMsg, Message, Page,
    PathPickerId, SettingKey, SettingsCategory, SettingsMsg, SortField, SortMsg, SortOrder,
    TaskFilter, TaskMsg, ToastMsg, WindowMsg,
};
use crate::task::{DownloadTask, TaskStatus};
use crate::ui::add_dialog::AddDialogState;
use crate::ui::components::ctx_menu::{self, CtxCursor, CtxMirrors};
use crate::ui::components::file_tree::FileTreeNode;
use crate::ui::components::toast::{Toast, ToastGroup, ToastKind};
use crate::ui::components::torrent_upload::{self};
use crate::ui::details_dialog::DetailsDialogState;
use crate::ui::settings_page::SettingsUiState;
use crate::ui::theme;

mod actions;
mod context;
mod helpers;
mod init;
mod lifecycle;
mod state;
mod subscriptions;
mod tasks;
mod update_check;
mod window_actions;

pub(crate) use actions::*;
pub(crate) use context::*;
pub(crate) use helpers::*;
pub use init::{app_title, init, theme};
pub(crate) use lifecycle::*;
pub use state::Remotrix;
pub(crate) use state::*;
pub use subscriptions::subscription;
pub(crate) use tasks::*;
pub(crate) use update_check::*;
pub(crate) use window_actions::*;

pub fn update(state: &mut Remotrix, message: Message) -> Task<Message> {
    crate::update::dispatch(state, message)
}

pub(crate) fn is_background_busy(state: &Remotrix) -> bool {
    if state.engine_ui.aria2_fetch_error.is_some() {
        return false;
    }
    let aria2_status_busy = state
        .engine_ui
        .aria2_status
        .as_ref()
        .is_some_and(|(stage, _)| stage != "ready");
    let busy = state.engine_ui.update_check_in_flight
        || state.engine_ui.aria2_downloading
        || state.app_update_in_flight
        || state.restart.engine_restart_in_progress
        || state.settings_ui.syncing_trackers
        || state.settings_ui.syncing_bootstrap
        || aria2_status_busy;
    if tracing::enabled!(tracing::Level::DEBUG) {
        let mut active: Vec<&'static str> = Vec::new();
        if state.engine_ui.update_check_in_flight {
            active.push("update_check_in_flight");
        }
        if state.engine_ui.aria2_downloading {
            active.push("aria2_downloading");
        }
        if state.app_update_in_flight {
            active.push("app_update_in_flight");
        }
        if state.restart.engine_restart_in_progress {
            active.push("engine_restart_in_progress");
        }
        if state.settings_ui.syncing_trackers {
            active.push("syncing_trackers");
        }
        if state.settings_ui.syncing_bootstrap {
            active.push("syncing_bootstrap");
        }
        if aria2_status_busy {
            active.push("aria2_status");
        }
        let active_str = active.join(",");
        let cache = LAST_BUSY_TERMS.get_or_init(|| Mutex::new(Some(String::new())));
        let mut last = cache.lock().unwrap_or_else(|e| e.into_inner());
        let changed = last.as_deref() != Some(active_str.as_str());
        if changed {
            if busy {
                tracing::debug!(terms = %active_str, "is_background_busy: true");
            } else {
                tracing::debug!("is_background_busy: false");
            }
        }
        *last = Some(active_str);
    }
    busy
}

static LAST_CURSOR: Mutex<iced::Point> = Mutex::new(iced::Point { x: 0.0, y: 0.0 });

fn handle_cursor_event(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
            if let Ok(mut last) = LAST_CURSOR.lock() {
                *last = position;
            }
            None
        }
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
            key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
            ..
        }) => Some(Message::CtxClose),
        _ => None,
    }
}

pub(crate) fn cursor_position() -> iced::Point {
    *LAST_CURSOR.lock().unwrap_or_else(|e| e.into_inner())
}

static LAST_BUSY_TERMS: OnceLock<Mutex<Option<String>>> = OnceLock::new();

pub fn view(state: &Remotrix) -> Element<'_, Message> {
    if state.window.hidden_to_tray {
        return iced::widget::Space::new().into();
    }
    crate::ui::view::view(state)
}
