use super::*;

async fn fetch_task_headers(client: &Client, gid: &str) -> Result<Vec<String>, String> {
    let result = timeout(
        RPC_TIMEOUT,
        client.call_and_wait::<serde_json::Value>(
            "getOption",
            vec![serde_json::Value::String(gid.to_string())],
        ),
    )
    .await;
    let map = match result {
        Ok(Ok(map)) => map,
        Ok(Err(e)) => return Err(format!("getOption: {e}")),
        Err(_) => return Err("getOption timed out".to_string()),
    };
    Ok(map
        .get("header")
        .and_then(|value| value.as_array())
        .map(|headers| {
            headers
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default())
}

pub(crate) async fn handle_client_cmd(
    client: &Client,
    capabilities: &EngineCapabilities,
    cmd: EngineCmd,
    event_tx: &EventTx,
) -> Result<(), String> {
    match cmd {
        EngineCmd::AddDownload {
            urls,
            save_dir,
            split,
            advanced,
            bt_metadata_only,
        } => {
            tracing::info!(?urls, ?save_dir, split, "add download");
            add_download_internal(
                client,
                capabilities,
                &urls,
                &save_dir,
                split,
                &advanced,
                &[],
                bt_metadata_only,
                false,
                event_tx,
            )
            .await?;
        }
        EngineCmd::AddExternalDownload {
            urls,
            save_dir,
            split,
            advanced,
            headers,
            bt_metadata_only,
        } => {
            tracing::info!(
                ?urls,
                ?save_dir,
                split,
                headers = headers.len(),
                "add external download"
            );
            add_download_internal(
                client,
                capabilities,
                &urls,
                &save_dir,
                split,
                &advanced,
                &headers,
                bt_metadata_only,
                true,
                event_tx,
            )
            .await?;
        }
        EngineCmd::Pause(gid) => {
            tracing::info!(?gid, "pause");
            let _ = client.pause(&gid).await;
            if let Ok(status) = client.tell_status(&gid).await {
                emit_progress(event_tx, &status).await;
            }
        }
        EngineCmd::Resume(gid) => {
            tracing::info!(?gid, "resume");
            let _ = client.unpause(&gid).await;
            if let Ok(status) = client.tell_status(&gid).await {
                emit_progress(event_tx, &status).await;
            }
        }
        EngineCmd::Remove { gid, delete_files } => {
            tracing::info!(?gid, delete_files, "remove");
            let status = client.tell_status(&gid).await.ok();
            let paths = status.as_ref().map(collect_file_paths).unwrap_or_default();
            let mut related: Vec<String> = Vec::new();
            if let Some(s) = &status {
                if let Some(followed) = &s.followed_by {
                    related.extend(followed.iter().cloned());
                }
                if let Some(parent) = &s.belongs_to {
                    related.push(parent.clone());
                }
            }
            for other in related {
                if other != gid {
                    remove_task_from_aria2(client, &other).await;
                    let _ = event_tx.send(EngineEvent::Removed(other));
                }
            }
            remove_task_from_aria2(client, &gid).await;
            let _ = client.save_session().await;
            if delete_files {
                delete_task_files(&paths).await;
            }
            let _ = event_tx.send(EngineEvent::Removed(gid));
        }
        EngineCmd::PauseAll => {
            tracing::info!("pause all");
            let _ = client.pause_all().await;
            for s in fetch_all_tasks(client).await {
                emit_progress(event_tx, &s).await;
            }
        }
        EngineCmd::ResumeAll => {
            tracing::info!("resume all (staggered by host)");
            resume_staggered(client, None, event_tx).await;
        }
        EngineCmd::ResumeGids(gids) => {
            if gids.is_empty() {
                return Ok(());
            }
            tracing::info!(count = gids.len(), "resume gids (staggered by host)");
            let gids: HashSet<String> = gids.into_iter().collect();
            resume_staggered(client, Some(gids), event_tx).await;
        }
        EngineCmd::RemoveAll { delete_files } => {
            tracing::info!(delete_files, "remove all");
            let tasks = fetch_all_tasks(client).await;
            for s in &tasks {
                remove_task_from_aria2(client, &s.gid).await;
                let _ = event_tx.send(EngineEvent::Removed(s.gid.clone()));
            }
            let _ = client.save_session().await;
            if delete_files {
                for s in &tasks {
                    delete_task_files(&collect_file_paths(s)).await;
                }
            }
        }
        EngineCmd::Snapshot => {
            tracing::debug!("snapshot");
            for s in fetch_all_tasks(client).await {
                emit_progress(event_tx, &s).await;
            }
        }
        EngineCmd::PurgeResults(gids) => {
            tracing::info!(count = gids.len(), "purge download results");
            for gid in gids {
                let _ = client.remove_download_result(&gid).await;
            }
        }
        EngineCmd::CheckMissingFiles => {
            trigger_missing_files_check(client.clone(), event_tx.clone());
        }
        EngineCmd::AddTorrent {
            path,
            save_dir,
            split,
            advanced,
            select_files,
        } => {
            let gid = match add_torrent_and_emit(
                client,
                &path,
                &save_dir,
                split,
                &advanced,
                select_files.as_deref(),
                event_tx,
            )
            .await
            {
                Ok(gid) => gid,
                Err(e) => return Err(e),
            };
            let _ = event_tx.send(EngineEvent::TorrentAdded { gid, path });
        }
        EngineCmd::FollowTorrent {
            gid,
            path,
            save_dir,
            split,
            advanced,
            delete_after,
        } => {
            tracing::info!(
                ?gid,
                ?path,
                ?save_dir,
                split,
                delete_after,
                "follow torrent"
            );
            match add_torrent_and_emit(client, &path, &save_dir, split, &advanced, None, event_tx)
                .await
            {
                Ok(new_gid) => {
                    tracing::info!(?gid, new_gid, "torrent follow created content task");
                    if delete_after {
                        let _ = tokio::fs::remove_file(&path).await;
                        remove_task_from_aria2(client, &gid).await;
                        let _ = client.save_session().await;
                        let _ = event_tx.send(EngineEvent::Removed(gid));
                    }
                }
                Err(e) => {
                    tracing::warn!(?gid, error = ?e, "follow torrent failed, keeping source task");
                }
            }
        }
        EngineCmd::FetchTaskDetails(gid) => {
            tracing::debug!(?gid, "fetch task details");
            match client.tell_status(&gid).await {
                Ok(s) => {
                    let files = s
                        .files
                        .iter()
                        .map(|f| crate::task::TaskFile {
                            index: f.index,
                            path: f.path.clone(),
                            length: f.length,
                            completed_length: f.completed_length,
                            selected: f.selected,
                        })
                        .collect();
                    let mode = s.bittorrent.as_ref().and_then(|b| {
                        b.mode.clone().map(|m| match m {
                            aria2_ws::response::BitTorrentFileMode::Single => "single".to_string(),
                            aria2_ws::response::BitTorrentFileMode::Multi => "multi".to_string(),
                        })
                    });
                    let details = crate::task::TaskDetails {
                        bitfield: s.bitfield,
                        num_pieces: s.num_pieces,
                        piece_length: s.piece_length,
                        files,
                        creation_date: s
                            .bittorrent
                            .as_ref()
                            .and_then(|b| b.creation_date.map(|d| d.timestamp())),
                        comment: s.bittorrent.as_ref().and_then(|b| b.comment.clone()),
                        mode,
                    };
                    let _ = event_tx.send(EngineEvent::TaskDetails { gid, details });
                }
                Err(e) => {
                    tracing::warn!(?gid, error = ?e, "tell_status failed");
                    let _ = event_tx.send(EngineEvent::TaskDetailsFailed { gid });
                }
            }
        }
        EngineCmd::FetchTaskAdvanced(gid) => {
            tracing::debug!(?gid, "fetch task advanced options");
            match client
                .call_and_wait::<serde_json::Value>(
                    "getOption",
                    vec![serde_json::Value::String(gid.clone())],
                )
                .await
            {
                Ok(map) => {
                    let get = |key: &str| -> String {
                        match map.get(key) {
                            Some(serde_json::Value::String(s)) => s.clone(),
                            _ => String::new(),
                        }
                    };
                    let (proxy_server, proxy_username, proxy_password) =
                        parse_all_proxy(&get("all-proxy"));
                    let options = TaskAdvancedOptions {
                        out: String::new(),
                        user_agent: get("user-agent"),
                        http_user: get("http-user"),
                        http_passwd: get("http-passwd"),
                        referer: get("referer"),
                        cookie: cookie_from_get_option(&map),
                        proxy_server,
                        proxy_username,
                        proxy_password,
                    };
                    let _ = event_tx.send(EngineEvent::TaskAdvancedLoaded {
                        gid,
                        options: Box::new(options),
                    });
                }
                Err(e) => {
                    tracing::warn!(?gid, error = ?e, "getOption failed");
                    let _ = event_tx.send(EngineEvent::TaskAdvancedLoadFailed { gid });
                }
            }
        }
        EngineCmd::ChangeTaskAdvanced { gid, advanced } => {
            tracing::info!(?gid, "change task advanced options");
            let current_headers = match fetch_task_headers(client, &gid).await {
                Ok(headers) => headers,
                Err(e) => {
                    tracing::warn!(?gid, error = %e, "getOption before changeOption failed");
                    let _ = event_tx.send(EngineEvent::TaskAdvancedApplyFailed { gid });
                    return Ok(());
                }
            };
            let mut options = TaskOptions::default();
            advanced.apply_change(&mut options, &current_headers);
            let params = match serde_json::to_value(options) {
                Ok(v) => vec![serde_json::Value::String(gid.clone()), v],
                Err(e) => {
                    tracing::warn!(?gid, error = ?e, "serialize advanced options failed");
                    let _ = event_tx.send(EngineEvent::TaskAdvancedApplyFailed { gid });
                    return Ok(());
                }
            };
            match timeout(
                RPC_TIMEOUT,
                client.call_and_wait::<serde_json::Value>("changeOption", params),
            )
            .await
            {
                Ok(Ok(_)) => {
                    let _ = client.save_session().await;
                    let _ = event_tx.send(EngineEvent::TaskAdvancedApplied {
                        gid,
                        options: advanced,
                    });
                }
                Ok(Err(e)) => {
                    tracing::warn!(?gid, error = ?e, "changeOption advanced failed");
                    let _ = event_tx.send(EngineEvent::TaskAdvancedApplyFailed { gid });
                }
                Err(_) => {
                    tracing::warn!(?gid, "changeOption advanced timed out");
                    let _ = event_tx.send(EngineEvent::TaskAdvancedApplyFailed { gid });
                }
            }
        }
        EngineCmd::ReaddTask {
            gid,
            url,
            save_dir,
            split,
            paused,
            bt_metadata_only,
        } => {
            tracing::info!(?gid, ?url, ?save_dir, split, paused, "re-add ghost task");
            let mut options = base_task_options(&save_dir, split);
            options.gid = Some(gid.clone());
            options.r#continue = Some(true);
            options.auto_file_renaming = Some(true);
            apply_bt_url_options(&mut options, &url, bt_metadata_only, capabilities);
            if options.out.is_none() {
                if let Some(name) = basename(&url) {
                    if is_safe_out(&name) {
                        options.out = Some(name);
                    }
                }
            }
            match client
                .add_uri(vec![url.clone()], Some(options), None, None)
                .await
            {
                Ok(_) => {
                    if paused {
                        let _ = client.pause(&gid).await;
                    }
                    let name = basename(&url).unwrap_or_else(|| gid.clone());
                    let dir = save_dir.to_string_lossy().to_string();
                    let _ = event_tx.send(EngineEvent::Added {
                        gid: gid.clone(),
                        name,
                        url,
                        dir,
                        info_hash: None,
                        advanced: TaskAdvancedOptions::default(),
                        from_browser: false,
                        from_sync: true,
                    });
                    if let Ok(status) = client.tell_status(&gid).await {
                        emit_progress(event_tx, &status).await;
                    }
                }
                Err(e) => {
                    tracing::warn!(?gid, error = ?e, "re-add ghost task failed");
                    let _ = event_tx.send(EngineEvent::TaskDetailsFailed { gid });
                }
            }
        }
        EngineCmd::Redownload {
            gid,
            url,
            save_dir,
            split,
            advanced,
            bt_metadata_only,
        } => {
            tracing::info!(?gid, ?url, ?save_dir, split, "re-download task");
            let _ = client.remove_download_result(&gid).await;
            let mut options = base_task_options(&save_dir, split);
            options.gid = Some(gid.clone());
            options.r#continue = Some(false);
            options.auto_file_renaming = Some(true);
            advanced.apply(&mut options);
            apply_bt_url_options(&mut options, &url, bt_metadata_only, capabilities);
            match client
                .add_uri(vec![url.clone()], Some(options), None, None)
                .await
            {
                Ok(_) => {
                    if let Ok(status) = client.tell_status(&gid).await {
                        emit_added(event_tx, &status, TaskAdvancedOptions::default(), false).await;
                        emit_progress(event_tx, &status).await;
                    }
                }
                Err(e) => {
                    tracing::warn!(?gid, error = ?e, "re-download failed");
                }
            }
        }
        EngineCmd::SelectFiles { gid, files } => {
            let Some(csv) = select_file_csv(&files) else {
                return Ok(());
            };
            tracing::info!(?gid, ?files, "change file selection");
            let options = TaskOptions {
                extra_options: {
                    let mut map = serde_json::Map::new();
                    map.insert("select-file".to_string(), serde_json::Value::String(csv));
                    map
                },
                ..Default::default()
            };
            let params = match serde_json::to_value(options) {
                Ok(v) => vec![serde_json::Value::String(gid.clone()), v],
                Err(e) => {
                    tracing::warn!(?gid, error = ?e, "serialize select-file options failed");
                    let _ = event_tx.send(EngineEvent::SelectFilesFailed { gid });
                    return Ok(());
                }
            };
            match client
                .call_and_wait::<serde_json::Value>("changeOption", params)
                .await
            {
                Ok(_) => {
                    let _ = client.save_session().await;
                }
                Err(e) => {
                    tracing::warn!(?gid, error = ?e, "changeOption select-file failed");
                    let _ = event_tx.send(EngineEvent::SelectFilesFailed { gid });
                }
            }
        }
        EngineCmd::ApplyAria2Options { options } => {
            tracing::info!("apply aria2 options");
            if let Err(e) = apply_global_options(client, capabilities, options).await {
                tracing::warn!("apply_global_options: {e}");
            }
        }
        EngineCmd::Shutdown
        | EngineCmd::ForceKill
        | EngineCmd::DownloadAria2Update { .. }
        | EngineCmd::ReloadSchedules
        | EngineCmd::RetryAria2Fetch
        | EngineCmd::RestartEngine => {
            tracing::debug!("cmd handled by supervisor, not dispatched here");
        }
        EngineCmd::AddMetalink {
            path,
            save_dir,
            split,
            advanced,
        } => {
            if let Err(e) =
                add_metalink_and_emit(client, &path, &save_dir, split, &advanced, event_tx).await
            {
                tracing::warn!(?path, error = ?e, "add metalink failed");
            }
        }
        EngineCmd::Ed2kSearchStart {
            keyword,
            options,
            timeout_secs,
        } => {
            ed2k_search_start(client, &keyword, options, timeout_secs, event_tx).await;
        }
        EngineCmd::Ed2kSearchCleanup { gid } => {
            ed2k_search_cleanup(client, &gid, event_tx).await;
        }
        EngineCmd::Ed2kBootstrapSyncNow => {
            tokio::spawn(crate::ed2k_bootstrap::sync_once(event_tx.clone()));
        }
    }
    Ok(())
}

pub(crate) async fn apply_global_options(
    client: &Client,
    capabilities: &EngineCapabilities,
    options: TaskOptions,
) -> Result<(), String> {
    let value = serde_json::to_value(options).map_err(|e| format!("serialize options: {e}"))?;
    let serde_json::Value::Object(mut map) = value else {
        return Err("serialized options are not an object".into());
    };
    capabilities.filter_global_options(&mut map);
    if map.is_empty() {
        return Ok(());
    }
    loop {
        let params = vec![serde_json::Value::Object(map.clone())];
        match timeout(
            RPC_TIMEOUT,
            client.call_and_wait::<String>("changeGlobalOption", params),
        )
        .await
        {
            Ok(Ok(_)) => return Ok(()),
            Ok(Err(e)) => {
                let message = e.to_string();
                if let Some(key) = unknown_option_from_error(&message) {
                    if map.remove(&key).is_some() {
                        capabilities.note_unsupported_option(&key);
                        tracing::warn!(
                            option = %key,
                            "aria2 rejected unknown global option; retrying without it"
                        );
                        if map.is_empty() {
                            return Ok(());
                        }
                        continue;
                    }
                }
                return Err(format!("change_global_option: {e}"));
            }
            Err(_) => return Err("change_global_option timed out".into()),
        }
    }
}

pub(crate) fn trigger_missing_files_check(client: Client, event_tx: EventTx) {
    if MISSING_CHECK_IN_FLIGHT.swap(true, Ordering::AcqRel) {
        return;
    }
    tokio::spawn(async move {
        let gids = timeout(Duration::from_secs(30), check_missing_files(&client))
            .await
            .unwrap_or_default();
        MISSING_CHECK_IN_FLIGHT.store(false, Ordering::Release);
        if !gids.is_empty() {
            let _ = event_tx.send(EngineEvent::FilesMissing { gids });
        }
    });
}

pub(crate) async fn apply_speed_limits(
    client: &Client,
    capabilities: &EngineCapabilities,
    settings: &crate::config::Settings,
    inside: bool,
) {
    let (dl, ul) = if inside {
        (
            (settings.download_limit_kb * 1024).to_string(),
            (settings.upload_limit_kb * 1024).to_string(),
        )
    } else {
        ("0".to_string(), "0".to_string())
    };
    let mut extra = serde_json::Map::new();
    extra.insert(
        "max-overall-download-limit".into(),
        serde_json::Value::String(dl),
    );
    extra.insert(
        "max-overall-upload-limit".into(),
        serde_json::Value::String(ul),
    );
    let options = TaskOptions {
        extra_options: extra,
        ..Default::default()
    };
    if let Err(e) = apply_global_options(client, capabilities, options).await {
        tracing::warn!("apply scheduled speed limits failed: {e}");
    } else {
        tracing::info!(inside, "scheduled speed limit window transition");
    }
}

pub(crate) fn run_scheduler(
    client: Client,
    capabilities: EngineCapabilities,
    event_tx: EventTx,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let settings = crate::config::load();
        let schedule = settings.speed_limit_schedule.clone();

        let now = chrono::Local::now();
        let mut inside = schedule.active_at(&now);

        let missing_enabled = settings.remove_task_if_files_missing;
        const MISSING_CHECK_INTERVAL: Duration = Duration::from_secs(600);
        let mut last_missing_check = tokio::time::Instant::now();

        let mut ticker = interval(Duration::from_secs(1));
        loop {
            ticker.tick().await;
            let now = chrono::Local::now();

            let cur = schedule.active_at(&now);
            if cur && !inside {
                inside = true;
                apply_speed_limits(&client, &capabilities, &settings, true).await;
            } else if !cur && inside {
                inside = false;
                apply_speed_limits(&client, &capabilities, &settings, false).await;
            }

            if missing_enabled && last_missing_check.elapsed() >= MISSING_CHECK_INTERVAL {
                last_missing_check = tokio::time::Instant::now();
                trigger_missing_files_check(client.clone(), event_tx.clone());
            }
        }
    })
}

pub(crate) fn installed_version() -> String {
    aria2_fetcher::installed_version().unwrap_or_default()
}
