use super::*;

pub(crate) fn count_task_stats(state: &Remotrix) -> (usize, usize, usize) {
    let mut active = 0;
    let mut waiting = 0;
    let mut stopped = 0;
    for t in state.tasks.values() {
        match t.status {
            TaskStatus::Active => active += 1,
            TaskStatus::Waiting => waiting += 1,
            TaskStatus::Paused
            | TaskStatus::Completed
            | TaskStatus::Error
            | TaskStatus::Removed => stopped += 1,
        }
    }
    (active, waiting, stopped)
}

pub(crate) fn sync_global_stat_cache(state: &Remotrix) {
    let (active, waiting, stopped) = count_task_stats(state);
    if let Ok(mut cache) = state.stat_cache.lock() {
        cache.num_active = active;
        cache.num_waiting = waiting;
        cache.num_stopped = stopped;
        cache.num_stopped_total = stopped;
    }
}

pub(crate) fn begin_task_exit(state: &mut Remotrix, gid: &str, delete_db: bool) {
    if !state.tasks.contains_key(gid) || state.pending_removals.contains(gid) {
        return;
    }
    state.pending_removals.insert(gid.to_string());
    state
        .tracking
        .removed_gids
        .insert(gid.to_string(), Instant::now());
    match state.card_anim.get_mut(gid) {
        Some(a) => a.set_target(0.0),
        None => {
            state.card_anim.insert(
                gid.to_string(),
                crate::ui::animation::Animated::transition(
                    1.0,
                    crate::ui::animation::ease_out_quad(crate::ui::animation::ANIM_HEAVY_EXIT_MS),
                )
                .to(0.0),
            );
        }
    }
    if delete_db {
        if let Some(ref db) = state.db {
            db.delete(gid);
        }
    }
    state.tracking.dirty.remove(gid);
}

pub(crate) fn finalize_task_removal(state: &mut Remotrix, gid: &str) {
    if let Some(t) = state.tasks.remove(gid) {
        if t.status == TaskStatus::Active {
            state.tracking.active_count = state.tracking.active_count.saturating_sub(1);
        }
    }
    sync_sleep_block(state);
    let _ = state.tracking.torrent_files.remove(gid);
    state.tracking.torrent_followed.remove(gid);
    state.tracking.completion_toasted.remove(gid);
    state.tracking.error_notified.remove(gid);
    state.tracking.session_gids.remove(gid);
    state.tracking.paused_gids.remove(gid);
    state.progress_anim.remove(gid);
    state.task_order.retain(|g| g != gid);
    state.task_list.mark_dirty();
    state.tracking.dirty.remove(gid);
    state.pending_removals.remove(gid);
    state.card_anim.remove(gid);
}

pub(crate) const REMOVED_GID_GRACE: Duration = Duration::from_secs(60);

#[cfg(target_os = "windows")]
pub(crate) const RESIZE_TICK_MS: u64 = 33;
#[cfg(target_os = "windows")]
pub(crate) const RESIZE_QUIET_MS: u64 = 150;

pub(crate) fn gid_recently_removed(state: &mut Remotrix, gid: &str) -> bool {
    match state.tracking.removed_gids.get(gid) {
        Some(&removed_at) if removed_at.elapsed() < REMOVED_GID_GRACE => true,
        Some(_) => {
            state.tracking.removed_gids.remove(gid);
            false
        }
        None => false,
    }
}

pub(crate) fn resolve_metadata_name(path: &std::path::Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    crate::torrent_meta::parse_torrent(&bytes).map(|m| m.name)
}

pub(crate) fn apply_task_name(
    db: &Option<Db>,
    gid: &str,
    t: &mut DownloadTask,
    incoming: String,
) -> Task<Message> {
    if !incoming.starts_with("[METADATA]") {
        if t.name != incoming {
            t.name = incoming;
            if let Some(ref db) = db {
                db.update_name(gid, &t.name, t.metadata_only);
            }
        }
        return Task::none();
    }
    t.metadata_only = true;
    let placeholder = t.name.is_empty() || t.name.starts_with("[METADATA]") || t.name == "magnet:";
    if !placeholder {
        return Task::none();
    }
    let infohash = incoming
        .strip_prefix("[METADATA]")
        .or(t.info_hash.as_deref())
        .unwrap_or(&incoming);
    let path = t.save_dir.join(format!("{infohash}.torrent"));
    let prev_size = t.metadata_probe_size;
    let gid = gid.to_string();
    Task::perform(
        async move {
            let size = std::fs::metadata(&path).ok().map(|m| m.len());
            let name = match size {
                Some(s) if Some(s) != prev_size => resolve_metadata_name(&path)
                    .map(|real| {
                        std::path::Path::new(&real)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or_default()
                            .to_string()
                    })
                    .filter(|n| !n.is_empty()),
                _ => None,
            };
            (gid, incoming, size, name)
        },
        |(gid, incoming, size, name)| {
            Message::Task(crate::message::TaskMsg::MetadataProbeResult {
                gid,
                incoming,
                size,
                name,
            })
        },
    )
}

pub(crate) fn clear_specific_local(state: &mut Remotrix, gids: &[String]) {
    for gid in gids {
        begin_task_exit(state, gid, true);
    }
    state.tracking.paused_gids.retain(|g| !gids.contains(g));
}

pub(crate) fn clear_completed_local(state: &mut Remotrix, gids: &[String]) {
    if let Some(ref db) = state.db {
        db.clear_completed(gids);
    }
    if !gids.is_empty()
        && state
            .handle
            .cmd_tx
            .send(EngineCmd::PurgeResults(gids.to_vec()))
            .is_err()
    {
        tracing::warn!("ui: purge results cmd send failed");
    }
    for gid in gids {
        state.tracking.dirty.remove(gid);
        begin_task_exit(state, gid, false);
    }
}

pub(crate) fn flush_dirty(state: &mut Remotrix) {
    if state.tracking.dirty.is_empty() {
        return;
    }
    let batch: Vec<(String, u64, u64, u64, u64, u64, String)> = state
        .tracking
        .dirty
        .iter()
        .filter_map(|gid| {
            state.tasks.get(gid).map(|t| {
                let status = match t.status {
                    TaskStatus::Waiting => "waiting",
                    TaskStatus::Active => "active",
                    TaskStatus::Paused => "paused",
                    TaskStatus::Completed => "complete",
                    TaskStatus::Error => "error",
                    TaskStatus::Removed => "removed",
                };
                (
                    gid.clone(),
                    t.downloaded,
                    t.total,
                    t.speed,
                    t.upload_speed,
                    t.connections,
                    status.to_string(),
                )
            })
        })
        .collect();
    if let Some(ref db) = state.db {
        db.flush(&batch);
    }
    state.tracking.dirty.clear();
}
