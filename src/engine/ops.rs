use super::*;

pub(crate) async fn fetch_all_tasks(client: &Client) -> Vec<aria2_ws::response::Status> {
    match fetch_all_tasks_strict(client).await {
        Ok((all, _)) => all,
        Err(e) => {
            tracing::warn!("fetch_all_tasks failed: {e}");
            Vec::new()
        }
    }
}

pub(crate) async fn fetch_all_tasks_strict(
    client: &Client,
) -> Result<(Vec<aria2_ws::response::Status>, bool), String> {
    let active = client
        .tell_active()
        .await
        .map_err(|e| format!("tell_active: {e}"))?;
    let waiting = client
        .tell_waiting(-1, 1000)
        .await
        .map_err(|e| format!("tell_waiting: {e}"))?;
    let stopped = client
        .tell_stopped(-1, 1000)
        .await
        .map_err(|e| format!("tell_stopped: {e}"))?;
    let truncated = waiting.len() >= 1000 || stopped.len() >= 1000;
    let mut all = active;
    all.extend(waiting);
    all.extend(stopped);
    Ok((all, truncated))
}

/// Detect completed aria2 tasks whose output files are no longer on disk
/// (e.g. the user cleared the download directory) so the UI can offer
/// re-download / relink actions.
///
/// Issues a single `tell_stopped(0, 1)` probe first: when the server has no
/// stopped results at all we short-circuit to avoid the heavier full
/// `tell_stopped(-1, 1000)` query. Only tasks whose status is `Complete`
/// are considered; for each we collect every reported file path via
/// `collect_file_paths` and treat the task as missing when *none* of them
/// resolve on disk. Partial-loss tasks (some files present) are not
/// flagged here.
pub(crate) async fn check_missing_files(client: &Client) -> Vec<String> {
    let probe = client.tell_stopped(0, 1).await.unwrap_or_default();
    if probe.is_empty() {
        return vec![];
    }
    let stopped = client.tell_stopped(-1, 1000).await.unwrap_or_default();
    let mut missing = Vec::new();
    for s in stopped {
        if s.status != Aria2TaskStatus::Complete {
            continue;
        }
        let paths = collect_file_paths(&s);
        if paths.is_empty() {
            continue;
        }
        if paths.iter().all(|p| !path_exists(p)) {
            missing.push(s.gid.clone());
        }
    }
    missing
}

pub(crate) fn path_exists(p: &str) -> bool {
    match std::fs::metadata(p) {
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        Ok(_) => true,
    }
}

/// Return the lower-cased host of `uri`, or `None` when the URI does not
/// parse. Used to deduplicate proxy exceptions and the "same-origin"
/// check in the extension API.
pub(crate) fn url_host(uri: &str) -> Option<String> {
    reqwest::Url::parse(uri)
        .ok()?
        .host_str()
        .map(|h| h.to_ascii_lowercase())
}

pub(crate) async fn sync_existing_tasks(client: &Client, event_tx: &EventTx) -> bool {
    let (all, truncated) = match fetch_all_tasks_strict(client).await {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("startup sync failed, skipping reconciliation: {e}");
            return false;
        }
    };
    for s in &all {
        emit_added(event_tx, s, TaskAdvancedOptions::default(), true).await;
        emit_progress(event_tx, s).await;
    }
    if truncated {
        tracing::warn!("startup sync hit result cap, skipping reconciliation");
        return false;
    }
    if all.is_empty() {
        tracing::info!("no existing tasks found during sync");
    } else {
        tracing::info!("synced {} existing tasks", all.len());
    }
    true
}

pub(crate) async fn remove_task_from_aria2(client: &Client, gid: &str) {
    if client.force_remove(gid).await.is_err() {
        let _ = client.remove(gid).await;
    }
    let mut gone = false;
    for _ in 0..25 {
        match client.tell_status(gid).await {
            Err(_) => {
                gone = true;
                break;
            }
            Ok(s) => {
                if matches!(
                    s.status,
                    Aria2TaskStatus::Removed | Aria2TaskStatus::Complete | Aria2TaskStatus::Error
                ) {
                    gone = true;
                    break;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let _ = client.remove_download_result(gid).await;
    if !gone {
        tracing::warn!(?gid, "remove: task still present after force");
    }
}

pub(crate) async fn delete_task_files(paths: &[String]) {
    for p in paths {
        if p.is_empty() {
            continue;
        }
        tracing::debug!(path = %p, "deleting file");
        if let Err(e) = tokio::fs::remove_file(std::path::Path::new(p)).await {
            tracing::debug!(path = %p, error = %e, "delete file skipped");
        }
        let _ = tokio::fs::remove_file(std::path::Path::new(&format!("{p}.aria2"))).await;
    }
}

/// Join a slice of file indices into the comma-separated string accepted
/// by aria2's `--select-file` option. Returns `None` for an empty input,
/// which means "select all" rather than "select nothing".
pub(crate) fn select_file_csv(files: &[u64]) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    Some(
        files
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(","),
    )
}

/// Split a proxy URL into `(server, username, password)` for aria2's
/// `--all-proxy` plus auth options. Accepts URLs with or without a scheme
/// (defaults to whatever aria2 accepts); userinfo is optional and only
/// the part before the last `@` is split.
///
/// Passwords containing `:` or `@` are returned verbatim — callers must
/// handle percent-encoding if needed.
pub(crate) fn parse_all_proxy(url: &str) -> (String, String, String) {
    let url = url.trim();
    if url.is_empty() {
        return (String::new(), String::new(), String::new());
    }
    let (scheme, rest) = match url.split_once("://") {
        Some((s, r)) => (Some(s), r),
        None => (None, url),
    };
    let (server, user, pass) = if let Some((userinfo, host)) = rest.rsplit_once('@') {
        if host.is_empty() {
            (url.to_string(), String::new(), String::new())
        } else {
            let (user, pass) = match userinfo.rsplit_once(':') {
                Some((u, p)) => (u.to_string(), p.to_string()),
                None => (userinfo.to_string(), String::new()),
            };
            (host.to_string(), user, pass)
        }
    } else {
        (rest.to_string(), String::new(), String::new())
    };
    let server = match scheme {
        Some(s) => format!("{s}://{server}"),
        None => server,
    };
    (server, user, pass)
}

pub(crate) fn base_task_options(dir: &Path, split: u16) -> TaskOptions {
    TaskOptions {
        dir: Some(dir.to_string_lossy().to_string()),
        split: Some(split as i32),
        max_connection_per_server: Some((split as i32).max(1)),
        ..Default::default()
    }
}

/// Returns `true` if either `name` or `value` contains `\r`, `\n`, or
/// `\0`. Used to reject attacker-controlled HTTP headers that could
/// inject extra request lines.
pub(crate) fn has_header_control_chars(name: &str, value: &str) -> bool {
    [name, value]
        .iter()
        .any(|s| s.chars().any(|c| matches!(c, '\r' | '\n' | '\0')))
}

/// Extract the value of the first `Cookie` header from an aria2 `getOption`
/// response. aria2 does not expose a top-level `cookie` option; cookies are
/// stored inside the `header` array (case-insensitive name prefix).
pub(crate) fn cookie_from_get_option(value: &serde_json::Value) -> String {
    let serde_json::Value::Object(map) = value else {
        return String::new();
    };
    let Some(serde_json::Value::Array(headers)) = map.get("header") else {
        return String::new();
    };
    let mut cookies = Vec::new();
    for entry in headers {
        if let serde_json::Value::String(s) = entry {
            if let Some(rest) = strip_cookie_header(s) {
                let rest = rest.trim();
                if !rest.is_empty() {
                    cookies.push(rest.to_string());
                }
            }
        }
    }
    cookies.join("; ")
}

pub(crate) fn strip_cookie_header(entry: &str) -> Option<&str> {
    let (name, value) = entry.split_once(':')?;
    if name.trim().eq_ignore_ascii_case("cookie") {
        Some(value.trim())
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn add_download_internal(
    client: &Client,
    capabilities: &EngineCapabilities,
    urls: &[String],
    save_dir: &Path,
    split: u16,
    advanced: &TaskAdvancedOptions,
    headers: &[(String, String)],
    bt_metadata_only: bool,
    from_browser: bool,
    event_tx: &EventTx,
) -> Result<(), String> {
    if urls.is_empty() {
        return Err("no URLs provided".into());
    }
    let mut options = base_task_options(save_dir, split);
    advanced.apply(&mut options);
    if !headers.is_empty() {
        let extra_headers: Vec<String> = headers
            .iter()
            .filter(|(n, v)| !n.trim().is_empty() && !has_header_control_chars(n, v))
            .map(|(n, v)| format!("{n}: {v}"))
            .collect();
        match options.header.as_mut() {
            Some(existing) => existing.extend(extra_headers),
            None => options.header = Some(extra_headers),
        }
    }
    let dir = save_dir.to_string_lossy().to_string();
    let aria2 = crate::config::load();
    let mut added = 0;
    for url in urls {
        let mut opts = options.clone();
        if opts.out.is_none() {
            if let Some(name) = basename(url) {
                if is_safe_out(&name) {
                    opts.out = Some(name);
                }
            }
        }
        apply_bt_url_options(&mut opts, url, bt_metadata_only, capabilities);
        if url
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("ed2k://|file|")
        {
            if let Err(e) = crate::ed2k_bootstrap::inject_managed_bootstrap_options(
                &mut opts.extra_options,
                &aria2.aria2,
            ) {
                tracing::warn!(url = %url, error = %e, "ed2k download: managed bootstrap injection failed");
            }
        }
        match client
            .add_uri(vec![url.clone()], Some(opts), None, None)
            .await
        {
            Ok(gid) => {
                let name = basename(url).unwrap_or_else(|| gid.clone());
                let _ = event_tx.send(EngineEvent::Added {
                    gid,
                    name,
                    url: url.clone(),
                    dir: dir.clone(),
                    info_hash: None,
                    advanced: advanced.clone(),
                    from_browser,
                    from_sync: false,
                });
                added += 1;
            }
            Err(e) => {
                tracing::error!(url = %url, error = %e, "add_uri failed");
            }
        }
    }
    if added == 0 {
        return Err("all add_uri calls failed".into());
    }
    Ok(())
}

/// Read a local `.torrent` file from disk, hand it to aria2 via
/// `add_torrent`, then synthesize the same events the URL-based
/// `AddDownload` path emits.
///
/// Three steps, each with its own failure handling:
///
/// 1. Read the file (`tokio::fs::read`); a read failure aborts with an
///    error string (file missing or unreadable).
/// 2. Call aria2's `add_torrent` with the base save_dir/split options
///    plus any per-task advanced overrides, and any `select-file` CSV
///    the caller wants pre-checked.
/// 3. Immediately `tell_status` the new gid and emit `EngineEvent::Added`
///    and `Progress` so the GUI sees the new task within the same tick.
///    If `tell_status` itself fails (transient RPC issue), we still
///    surface an `Added` event synthesised from the file path and
///    save_dir, rather than losing the gid entirely.
///
/// Returns the aria2 gid on success.
pub(crate) async fn add_torrent_and_emit(
    client: &Client,
    path: &Path,
    save_dir: &Path,
    split: u16,
    advanced: &TaskAdvancedOptions,
    select_files: Option<&[u64]>,
    event_tx: &EventTx,
) -> Result<String, String> {
    tracing::info!(?path, ?save_dir, split, "add torrent");
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|e| format!("read torrent: {e}"))?;
    let mut options = base_task_options(save_dir, split);
    advanced.apply(&mut options);
    if let Some(csv) = select_file_csv(select_files.unwrap_or(&[])) {
        options
            .extra_options
            .insert("select-file".to_string(), serde_json::Value::String(csv));
    }
    let gid = client
        .add_torrent(bytes, None, Some(options), None, None)
        .await
        .map_err(|e| format!("add_torrent: {e}"))?;
    match client.tell_status(&gid).await {
        Ok(status) => {
            emit_added(event_tx, &status, advanced.clone(), false).await;
            emit_progress(event_tx, &status).await;
        }
        Err(e) => {
            tracing::warn!(?gid, error = ?e, "tell_status after add_torrent failed");
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&gid)
                .to_string();
            let dir = save_dir.to_string_lossy().to_string();
            let _ = event_tx.send(EngineEvent::Added {
                gid: gid.clone(),
                name,
                url: String::new(),
                dir,
                info_hash: None,
                advanced: advanced.clone(),
                from_browser: false,
                from_sync: false,
            });
        }
    }
    Ok(gid)
}

/// Read a local `.metalink` / `.meta4` file from disk, hand it to aria2
/// via `add_metalink`, then synthesize the same events the URL-based
/// `AddDownload` path emits.
///
/// Mirrors `add_torrent_and_emit` so the GUI sees the new task within the
/// same tick. If `tell_status` itself fails (transient RPC issue), we
/// still surface an `Added` event synthesised from the file path and
/// save_dir rather than losing the gid entirely.
pub(crate) async fn add_metalink_and_emit(
    client: &Client,
    path: &Path,
    save_dir: &Path,
    split: u16,
    advanced: &TaskAdvancedOptions,
    event_tx: &EventTx,
) -> Result<String, String> {
    tracing::info!(?path, ?save_dir, split, "add metalink");
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|e| format!("read metalink: {e}"))?;
    let mut options = base_task_options(save_dir, split);
    advanced.apply(&mut options);
    let gid = client
        .add_metalink(bytes, Some(options), None, None)
        .await
        .map_err(|e| format!("add_metalink: {e}"))?;
    match client.tell_status(&gid).await {
        Ok(status) => {
            emit_added(event_tx, &status, advanced.clone(), false).await;
            emit_progress(event_tx, &status).await;
        }
        Err(e) => {
            tracing::warn!(?gid, error = ?e, "tell_status after add_metalink failed");
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&gid)
                .to_string();
            let dir = save_dir.to_string_lossy().to_string();
            let _ = event_tx.send(EngineEvent::Added {
                gid: gid.clone(),
                name,
                url: String::new(),
                dir,
                info_hash: None,
                advanced: advanced.clone(),
                from_browser: false,
                from_sync: false,
            });
        }
    }
    Ok(gid)
}

/// Resume paused aria2 tasks in a host-keyed staggered burst, never
/// hitting the same remote server with a tight burst of simultaneous
/// connections.
///
/// When `gids` is `Some`, only paused tasks whose gid appears in the set
/// are resumed (used for "Resume all" after settings changes that touch
/// a subset). The remaining paused tasks are grouped by lower-cased URI
/// host (`None` for tasks without a parseable URL — they all share one
/// group), then dispatched as one `tokio::spawn` per group; inside the
/// group each `unpause` is delayed by 500 ms (`RESUME_GROUP_INTERVAL`)
/// relative to the previous one. The same operation also refreshes the
/// progress event for every resumed task.
pub(crate) async fn resume_staggered(
    client: &Client,
    gids: Option<HashSet<String>>,
    event_tx: &EventTx,
) {
    let tasks = fetch_all_tasks(client).await;
    let mut groups: Vec<(Option<String>, Vec<aria2_ws::response::Status>)> = Vec::new();
    for s in tasks {
        if s.status != Aria2TaskStatus::Paused {
            continue;
        }
        if let Some(gids) = &gids {
            if !gids.contains(&s.gid) {
                continue;
            }
        }
        let url = s
            .files
            .first()
            .and_then(|f| f.uris.first())
            .map(|u| u.uri.clone())
            .unwrap_or_default();
        let host = url_host(&url);
        match groups.iter_mut().find(|(h, _)| *h == host) {
            Some((_, v)) => v.push(s),
            None => groups.push((host, vec![s])),
        }
    }
    if groups.is_empty() {
        return;
    }
    const RESUME_GROUP_INTERVAL: Duration = Duration::from_millis(500);
    tracing::info!(groups = groups.len(), "resume staggered groups");
    for (host, group) in groups {
        tracing::info!(?host, count = group.len(), "resuming group");
        let client = client.clone();
        let tx = event_tx.clone();
        tokio::spawn(async move {
            for (i, s) in group.iter().enumerate() {
                if i > 0 {
                    tokio::time::sleep(RESUME_GROUP_INTERVAL).await;
                }
                let _ = client.unpause(&s.gid).await;
                if let Ok(st) = client.tell_status(&s.gid).await {
                    emit_progress(&tx, &st).await;
                }
            }
        });
    }
}
