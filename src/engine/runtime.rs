use super::*;

pub(crate) async fn boot(
    config: &SidecarConfig,
    restart_tx: &mpsc::UnboundedSender<u64>,
    generation: u64,
    event_tx: &EventTx,
) -> Result<(Sidecar, Option<String>), String> {
    let (bin_path, applied) = {
        let proxy = crate::config::load().aria2.all_proxy_value();
        crate::aria2_fetcher::ensure_aria2_next(event_tx, proxy).await?
    };
    let pid_path = config.session_path.join("aria2.pid");
    cleanup_stale_aria2(&bin_path, &pid_path).await;
    let _ = event_tx.send(EngineEvent::Aria2Status {
        stage: "starting".to_string(),
        message: "Starting aria2-next engine...".to_string(),
    });
    let (sidecar, applied) = match Sidecar::spawn(&bin_path, config, event_tx).await {
        Ok(sidecar) => (sidecar, applied),
        Err(e) => {
            let rolled_back = if std::env::var_os("ARIA2_BIN").is_none() {
                crate::config::aria2_bin_dir()
                    .as_deref()
                    .and_then(crate::aria2_fetcher::rollback_installed)
            } else {
                None
            };
            match rolled_back {
                Some((version, previous_path)) => {
                    tracing::warn!(
                        error = %e,
                        version = %version,
                        "aria2-next failed to start; rolling back to previous version"
                    );
                    let _ = event_tx.send(EngineEvent::Aria2Status {
                        stage: "warning".to_string(),
                        message: format!("aria2-next failed to start; rolled back to {version}"),
                    });
                    let sidecar = Sidecar::spawn(&previous_path, config, event_tx).await?;
                    return finish_boot(sidecar, restart_tx, generation, None).await;
                }
                None => return Err(e),
            }
        }
    };

    finish_boot(sidecar, restart_tx, generation, applied).await
}

async fn finish_boot(
    mut sidecar: Sidecar,
    restart_tx: &mpsc::UnboundedSender<u64>,
    generation: u64,
    applied: Option<String>,
) -> Result<(Sidecar, Option<String>), String> {
    if let Some(mut child) = sidecar.child.take() {
        let tx = restart_tx.clone();
        let gen = generation;
        tokio::spawn(async move {
            let _ = child.wait().await;
            tracing::warn!("aria2-next process exited");
            let _ = tx.send(gen);
        });
    }

    Ok((sidecar, applied))
}

pub(crate) fn sum_speeds(speeds: impl Iterator<Item = (u64, u64)>) -> (u64, u64) {
    speeds.fold((0u64, 0u64), |(down, up), (d, u)| {
        (down.saturating_add(d), up.saturating_add(u))
    })
}

pub(crate) fn changed_global_speed(
    last: &mut Option<(u64, u64)>,
    next: (u64, u64),
) -> Option<(u64, u64)> {
    if *last == Some(next) {
        return None;
    }
    *last = Some(next);
    Some(next)
}

pub(crate) async fn poll_loop(poll_client: Client, poll_event_tx: EventTx) {
    let mut ticker = interval(Duration::from_millis(1000));
    let mut slow = interval(Duration::from_secs(10));
    let mut stopped_seen: HashSet<String> = HashSet::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut terminal: HashSet<String> = HashSet::new();
    let mut orphan_grace: HashMap<String, u32> = HashMap::new();
    let mut last_logged_pct: HashMap<String, u32> = HashMap::new();
    let mut last_progress: HashMap<String, ProgressSignature> = HashMap::new();
    let mut last_active: Vec<aria2_ws::response::Status> = Vec::new();
    let mut last_global_speed: Option<(u64, u64)> = None;
    let mut slow_idle_skips: u32 = 0;
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let active = match timeout(RPC_TIMEOUT, poll_client.tell_active()).await {
                    Ok(Ok(list)) => list,
                    Ok(Err(e)) => {
                        tracing::warn!("tell_active: {e}");
                        continue;
                    }
                    Err(_) => {
                        tracing::warn!("tell_active timed out; skipping tick");
                        continue;
                    }
                };
                let active_gids: HashSet<&str> =
                    active.iter().map(|s| s.gid.as_str()).collect();
                last_progress.retain(|gid, _| active_gids.contains(gid.as_str()));
                for s in &active {
                    stopped_seen.remove(&s.gid);
                    let signature = ProgressSignature::from_status(s);
                    if !should_emit_progress(&mut last_progress, &s.gid, signature) {
                        continue;
                    }
                    let total = s.total_length;
                    let pct = if total > 0 {
                        ((s.completed_length as u128 * 100) / total as u128) as u32
                    } else {
                        0
                    };
                    match last_logged_pct.get(&s.gid) {
                        None => {
                            tracing::info!(?s.gid, pct, "download started");
                            last_logged_pct.insert(s.gid.clone(), pct);
                        }
                        Some(&last) if pct >= last.saturating_add(5) => {
                            tracing::info!(
                                ?s.gid, pct, speed = s.download_speed,
                                "download progress"
                            );
                            last_logged_pct.insert(s.gid.clone(), pct);
                        }
                        _ => {}
                    }
                    emit_progress(&poll_event_tx, s).await;
                }
                let speed = sum_speeds(
                    active
                        .iter()
                        .map(|s| (s.download_speed, s.upload_speed)),
                );
                if let Some((download, upload)) =
                    changed_global_speed(&mut last_global_speed, speed)
                {
                    let _ = poll_event_tx.send(EngineEvent::GlobalSpeed { download, upload });
                }
                last_active = active;
            }
            _ = slow.tick() => {
                if last_active.is_empty() {
                    slow_idle_skips += 1;
                    if slow_idle_skips < 3 {
                        continue;
                    }
                    slow_idle_skips = 0;
                } else {
                    slow_idle_skips = 0;
                }
                let (waiting_res, stopped_res) = tokio::join!(
                    timeout(RPC_TIMEOUT, poll_client.tell_waiting(-1, 1000)),
                    timeout(RPC_TIMEOUT, poll_client.tell_stopped(-1, 1000)),
                );
                let (waiting, stopped) = match (waiting_res, stopped_res) {
                    (Ok(Ok(w)), Ok(Ok(s))) => (w, s),
                    _ => {
                        tracing::debug!("slow scan skipped (rpc failure/timeout)");
                        continue;
                    }
                };
                let mut all = last_active.clone();
                all.extend(waiting);
                all.extend(stopped);
                let mut current: HashSet<&str> = HashSet::with_capacity(all.len());
                for s in &all {
                    current.insert(s.gid.as_str());
                    if seen.insert(s.gid.clone()) {
                        emit_added(&poll_event_tx, s, TaskAdvancedOptions::default(), true).await;
                    }
                    let is_terminal = matches!(
                        s.status,
                        Aria2TaskStatus::Complete
                            | Aria2TaskStatus::Error
                            | Aria2TaskStatus::Removed
                    );
                    if is_terminal {
                        terminal.insert(s.gid.clone());
                        if stopped_seen.insert(s.gid.clone()) {
                            match s.status {
                                Aria2TaskStatus::Complete => {
                                    tracing::info!(?s.gid, "download finished")
                                }
                                _ => tracing::warn!(?s.gid, "download failed"),
                            }
                            emit_progress(&poll_event_tx, s).await;
                        }
                    } else {
                        stopped_seen.remove(&s.gid);
                        if s.status != Aria2TaskStatus::Active {
                            emit_progress(&poll_event_tx, s).await;
                        }
                    }
                }
                for g in &seen {
                    if current.contains(g.as_str()) {
                        orphan_grace.remove(g.as_str());
                    }
                }
                let orphans: Vec<String> = seen
                    .iter()
                    .filter(|g| !current.contains(g.as_str()) && !terminal.contains(*g))
                    .cloned()
                    .collect();
                for gid in orphans {
                    let count = orphan_grace.entry(gid.clone()).or_insert(0);
                    *count += 1;
                    if *count < 2 {
                        continue;
                    }
                    tracing::info!(?gid, "orphan task detected, removing");
                    let _ = poll_event_tx.send(EngineEvent::Removed(gid.clone()));
                    orphan_grace.remove(&gid);
                    seen.remove(&gid);
                    terminal.remove(&gid);
                    stopped_seen.remove(&gid);
                }
                seen.retain(|g| current.contains(g.as_str()) || orphan_grace.contains_key(g));
                terminal.retain(|g| current.contains(g.as_str()));
                stopped_seen.retain(|g| current.contains(g.as_str()));
                last_logged_pct.retain(|g, _| current.contains(g.as_str()));
            }
        }
    }
}

pub(crate) fn on_sidecar_ready(sidecar: &Sidecar, event_tx: &EventTx) -> Vec<JoinHandle<()>> {
    let _ = event_tx.send(EngineEvent::Aria2Version {
        version: installed_version(),
    });

    // `EngineReady` and `SyncComplete` are emitted from a single task so the
    // UI always observes them in the same order. The UI resets `sync_done` on
    // `EngineReady` and sets it on `SyncComplete`, so `EngineReady` must come
    // first — emitting them from separate tasks let either land last and undo
    // the other, which permanently disabled the ghost-task reconciliation.
    // `SyncComplete` is sent even when the sync itself failed: a failed sync
    // means "nothing to reconcile", not "still reconciling", so the UI never
    // waits forever.
    let sync_client = sidecar.client.clone();
    let boot_client = sidecar.client.clone();
    let boot_event_tx = event_tx.clone();
    let boot_capabilities = sidecar.capabilities.clone();
    tokio::spawn(async move {
        let opts = crate::config::load().effective_task_options();
        if let Err(e) = apply_global_options(&boot_client, &boot_capabilities, opts).await {
            tracing::warn!(error = %e, "boot apply global options failed");
            let _ = boot_event_tx.send(EngineEvent::Aria2Status {
                stage: "warning".to_string(),
                message: format!("Some engine options failed to apply: {e}"),
            });
        }
        let _ = boot_event_tx.send(EngineEvent::EngineReady);
        let synced = sync_existing_tasks(&sync_client, &boot_event_tx).await;
        if !synced {
            tracing::warn!("startup sync incomplete; skipping ghost-task reconciliation");
        }
        let _ = boot_event_tx.send(EngineEvent::SyncComplete);
    });

    let mut handles = Vec::new();

    let notif_client = sidecar.client.clone();
    let notif_event_tx = event_tx.clone();
    handles.push(tokio::spawn(async move {
        let mut rx = notif_client.subscribe_notifications();
        loop {
            match rx.recv().await {
                Ok(Notification::Aria2 { gid, event }) => match event {
                    Event::Start
                    | Event::Pause
                    | Event::Complete
                    | Event::Error
                    | Event::Stop
                    | Event::BtComplete => {
                        match timeout(RPC_TIMEOUT, notif_client.tell_status(&gid)).await {
                            Ok(Ok(status)) => emit_progress(&notif_event_tx, &status).await,
                            Ok(Err(e)) => tracing::warn!(?gid, error = ?e, "tell_status after notification failed"),
                            Err(_) => tracing::warn!(?gid, "tell_status after notification timed out"),
                        }
                    }
                },
                Ok(Notification::WebSocketConnected) => {
                    tracing::info!("aria2-ws reconnected");
                }
                Ok(Notification::WebsocketClosed) => {
                    tracing::warn!("aria2-ws connection closed");
                }
                Err(_) => {
                    break;
                }
            }
        }
    }));

    let poll_client = sidecar.client.clone();
    let poll_event_tx = event_tx.clone();
    handles.push(tokio::spawn(async move {
        loop {
            poll_loop(poll_client.clone(), poll_event_tx.clone()).await;
            tracing::warn!("progress poll loop exited; restarting");
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }));

    handles
}

pub(crate) fn start_scheduler(sidecar: &Sidecar, event_tx: &EventTx) -> JoinHandle<()> {
    run_scheduler(
        sidecar.client.clone(),
        sidecar.capabilities.clone(),
        event_tx.clone(),
    )
}

pub(crate) async fn graceful_stop(client: &Client, event_tx: &EventTx, warn_msg: &str) {
    if let Err(e) = client.pause_all().await {
        tracing::warn!("pause_all failed: {e}");
    }
    let mut paused = false;
    for _ in 0..10 {
        match client.tell_active().await {
            Ok(list) if list.is_empty() => {
                paused = true;
                break;
            }
            _ => {}
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    if !paused {
        tracing::warn!("{warn_msg}");
    }
    for status in fetch_all_tasks(client).await {
        emit_progress(event_tx, &status).await;
    }
    let _ = client.save_session().await;
    let _ = client.shutdown().await;
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn install_sidecar(
    config: &SidecarConfig,
    restart_tx: &mpsc::UnboundedSender<u64>,
    event_tx: &EventTx,
    generation: u64,
    sidecar: &mut Option<Sidecar>,
    poll_handles: &mut Vec<JoinHandle<()>>,
    scheduler_handle: &mut Option<JoinHandle<()>>,
    retry_count: &mut u32,
) -> Result<(), String> {
    for h in poll_handles.drain(..) {
        h.abort();
    }
    if let Some(h) = scheduler_handle.take() {
        h.abort();
    }
    *sidecar = None;
    match boot(config, restart_tx, generation, event_tx).await {
        Ok((s, applied)) => {
            *poll_handles = on_sidecar_ready(&s, event_tx);
            *scheduler_handle = Some(start_scheduler(&s, event_tx));
            *sidecar = Some(s);
            *retry_count = 0;
            if let Some(v) = applied {
                let _ = event_tx.send(EngineEvent::Aria2UpdateApplied { version: v });
            }
            Ok(())
        }
        Err(e) => Err(e),
    }
}

pub(crate) async fn run_supervisor(mut cmd_rx: CmdRx, event_tx: EventTx) {
    cleanup_stale_ed2k_search_dirs();
    let session_path = crate::config::session_dir().unwrap_or_else(|| PathBuf::from("."));
    let download_dir = crate::config::load().download_dir;
    let config = SidecarConfig {
        session_path,
        download_dir,
    };

    let (restart_tx, mut restart_rx) = mpsc::unbounded_channel::<u64>();

    let mut sidecar: Option<Sidecar> = None;
    let mut poll_handles: Vec<JoinHandle<()>> = Vec::new();
    let mut scheduler_handle: Option<JoinHandle<()>> = None;
    let mut retry_count = 0;
    let mut generation: u64 = 0;
    const MAX_RETRIES: u32 = 3;

    match install_sidecar(
        &config,
        &restart_tx,
        &event_tx,
        generation,
        &mut sidecar,
        &mut poll_handles,
        &mut scheduler_handle,
        &mut retry_count,
    )
    .await
    {
        Ok(()) => {}
        Err(e) => {
            tracing::error!("initial sidecar startup failed: {e}");
            let _ = event_tx.send(EngineEvent::Aria2FetchFailed { error: e });
        }
    }

    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else {
                    tracing::info!("cmd channel closed");
                    break;
                };
                match &cmd {
                    EngineCmd::Shutdown => {
                        if let Some(ref s) = sidecar {
                            graceful_stop(&s.client, &event_tx, "tasks did not fully pause before session save").await;
                        }
                        let _ = event_tx.send(EngineEvent::EngineStopped);
                        if let Some(h) = scheduler_handle.take() {
                            h.abort();
                        }
                        break;
                    }
                    EngineCmd::ForceKill => {
                        tracing::warn!("force-killing sidecar");
                        for h in poll_handles.drain(..) {
                            h.abort();
                        }
                        if let Some(h) = scheduler_handle.take() {
                            h.abort();
                        }
                        if let Some(ref s) = sidecar {
                            if let Ok(Ok(())) =
                                tokio::time::timeout(Duration::from_secs(1), s.client.force_shutdown()).await
                            {
                                tracing::info!("sidecar force-shutdown accepted");
                            }
                        }
                        kill_sidecar_by_pid(&config.session_path.join("aria2.pid"));
                        let _ = event_tx.send(EngineEvent::EngineStopped);
                        break;
                    }
                    EngineCmd::DownloadAria2Update { .. } => {
                        let tx = event_tx.clone();
                        let cmd = cmd.clone();
                        if sidecar.is_some() {
                            tokio::spawn(async move {
                                handle_download_aria2_update(cmd, &tx).await;
                            });
                        } else {
                            let _ = event_tx.send(EngineEvent::Aria2UpdateFailed {
                                error: "aria2-next not available".to_string(),
                            });
                        }
                    }
                    EngineCmd::ReloadSchedules => {
                        if let Some(ref s) = sidecar {
                            if let Some(h) = scheduler_handle.take() {
                                h.abort();
                            }
                            scheduler_handle = Some(start_scheduler(s, &event_tx));
                            tracing::info!("scheduler reloaded from config");
                        }
                    }
                    EngineCmd::RetryAria2Fetch => {
                        generation += 1;
                        match install_sidecar(
                            &config,
                            &restart_tx,
                            &event_tx,
                            generation,
                            &mut sidecar,
                            &mut poll_handles,
                            &mut scheduler_handle,
                            &mut retry_count,
                        )
                        .await
                        {
                            Ok(()) => {}
                            Err(e) => {
                                let _ = event_tx.send(EngineEvent::Aria2FetchFailed { error: e });
                            }
                        }
                    }
                    EngineCmd::RestartEngine => {
                        if let Some(ref s) = sidecar {
                            graceful_stop(&s.client, &event_tx, "tasks did not fully pause before engine restart").await;
                            sidecar = None;
                        }
                        generation += 1;
                        match install_sidecar(
                            &config,
                            &restart_tx,
                            &event_tx,
                            generation,
                            &mut sidecar,
                            &mut poll_handles,
                            &mut scheduler_handle,
                            &mut retry_count,
                        )
                        .await
                        {
                            Ok(()) => {}
                            Err(e) => {
                                let _ = event_tx.send(EngineEvent::EngineDegraded { reason: e });
                            }
                        }
                    }
                    _ => {
                        if let Some(ref s) = sidecar {
                            if let Err(e) = handle_client_cmd(&s.client, &s.capabilities, cmd, &event_tx).await {
                                tracing::error!("cmd error: {e}");
                            }
                        } else {
                            let _ = event_tx.send(EngineEvent::EngineDegraded {
                                reason: "aria2-next not available".to_string(),
                            });
                        }
                    }
                }
            }
            gen = restart_rx.recv() => {
                let Some(gen) = gen else {
                    tracing::info!("restart channel closed");
                    continue;
                };
                if gen != generation {
                    tracing::debug!(?gen, current = generation, "ignoring stale sidecar exit notification");
                    continue;
                }
                tracing::warn!("aria2-next exited, restarting...");
                retry_count += 1;
                if retry_count > MAX_RETRIES {
                    tracing::error!("sidecar restart failed after {MAX_RETRIES} attempts");
                    for h in poll_handles.drain(..) { h.abort(); }
                    if let Some(h) = scheduler_handle.take() { h.abort(); }
                    sidecar = None;
                    let _ = event_tx.send(EngineEvent::Aria2FetchFailed {
                        error: "aria2-next crashed repeatedly".to_string(),
                    });
                    continue;
                }
                match install_sidecar(
                    &config,
                    &restart_tx,
                    &event_tx,
                    generation,
                    &mut sidecar,
                    &mut poll_handles,
                    &mut scheduler_handle,
                    &mut retry_count,
                )
                .await
                {
                    Ok(()) => {
                        tracing::info!("aria2-next restarted successfully");
                    }
                    Err(e) => {
                        tracing::warn!("restart attempt failed: {e}");
                        let _ = event_tx.send(EngineEvent::Aria2FetchFailed { error: e });
                    }
                }
            }
        }
    }

    if let Some(h) = scheduler_handle.take() {
        h.abort();
    }
    for h in poll_handles {
        h.abort();
    }
    let _ = std::fs::remove_file(config.session_path.join("aria2.pid"));
    tracing::info!("engine supervisor stopped");
}
