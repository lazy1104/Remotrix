use super::*;

pub(crate) struct Sidecar {
    pub(crate) client: Client,
    pub(crate) child: Option<Child>,
    pub(crate) capabilities: EngineCapabilities,
}

pub(crate) struct SidecarConfig {
    pub(crate) session_path: PathBuf,
    pub(crate) download_dir: PathBuf,
}

pub(crate) fn find_free_port_excluding(
    reserved: &std::collections::HashSet<u16>,
) -> Result<u16, std::io::Error> {
    loop {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        if !reserved.contains(&addr.port()) {
            return Ok(addr.port());
        }
    }
}

pub(crate) fn generate_secret() -> String {
    crate::config::generate_secret()
}

pub(crate) fn pipe_lines<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
    reader: R,
    target: &'static str,
) {
    tokio::spawn(async move {
        let reader = tokio::io::BufReader::new(reader);
        let mut lines = reader.lines();
        let mut prev: Option<String> = None;
        let mut repeats: u32 = 0;
        while let Ok(Some(line)) = lines.next_line().await {
            let line = line.trim_end().to_string();
            match prev.as_deref() {
                Some(p) if p == line => repeats += 1,
                _ => {
                    if let Some(p) = prev.take() {
                        emit_sidecar_line(target, &p, repeats);
                    }
                    prev = Some(line);
                    repeats = 0;
                }
            }
        }
        if let Some(p) = prev.take() {
            emit_sidecar_line(target, &p, repeats);
        }
    });
}

pub(crate) fn emit_sidecar_line(target: &'static str, line: &str, repeats: u32) {
    if line.trim().is_empty() {
        return;
    }
    tracing::debug!(target, "{line}");
    if repeats > 0 {
        tracing::debug!(target, repeats, "suppressed duplicated sidecar line(s)");
    }
}

pub(crate) async fn prune_error_tasks_in_aria2(client: &Client) {
    let stopped = match client.tell_stopped(-1, 1000).await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(error = %e, "aria2 post-spawn prune: tell_stopped error");
            return;
        }
    };
    let mut removed = Vec::new();
    for s in stopped {
        if status_to_string(&s.status) != "error" {
            continue;
        }
        let force_ok = client.force_remove(&s.gid).await.is_ok();
        let result_ok = client.remove_download_result(&s.gid).await.is_ok();
        if force_ok && result_ok {
            removed.push(s.gid.clone());
        } else {
            tracing::warn!(gid = %s.gid, force_ok, result_ok, "aria2 post-spawn prune: remove failed");
        }
    }
    if removed.is_empty() {
        tracing::debug!("aria2 post-spawn prune: no error tasks");
    } else {
        tracing::info!(
            count = removed.len(),
            gids = ?removed,
            "aria2 post-spawn prune: removed error tasks from aria2"
        );
    }
}

impl Sidecar {
    pub(crate) async fn spawn(
        bin_path: &Path,
        config: &SidecarConfig,
        event_tx: &EventTx,
    ) -> Result<Self, String> {
        let secret = generate_secret();
        let settings = crate::config::load();
        let reserved_tcp: std::collections::HashSet<u16> =
            crate::port_guard::reserved_tcp_ports(&settings);
        let configured = settings.aria2.rpc_listen_port;
        let port = if configured > 0 && crate::port_guard::tcp_available(configured) {
            configured
        } else if configured > 0 {
            let _ = event_tx.send(EngineEvent::Aria2Status {
                stage: "warning".to_string(),
                message: format!(
                    "RPC port {configured} is occupied; falling back to an auto-assigned port"
                ),
            });
            tracing::warn!(port = configured, "rpc port occupied, falling back to auto");
            find_free_port_excluding(&reserved_tcp).map_err(|e| format!("port allocation: {e}"))?
        } else {
            // Auto-allocated port that explicitly avoids the Extension API and
            // ed2k TCP ports, so the random port can never collide with them.
            find_free_port_excluding(&reserved_tcp).map_err(|e| format!("port allocation: {e}"))?
        };

        let state_dir = config.session_path.join("state");
        std::fs::create_dir_all(&state_dir).map_err(|e| format!("create aria2 state dir: {e}"))?;
        let session_file = config.session_path.join("session.txt");
        if !session_file.exists() {
            std::fs::write(&session_file, "").map_err(|e| format!("create session file: {e}"))?;
        }
        if let Some(db) = crate::config::db_path() {
            strip_error_tasks_from_session(&session_file, &db);
        }
        let session_str = session_file.to_string_lossy().to_string();

        let dir_str = config.download_dir.to_string_lossy();
        tracing::info!(port, session = %session_str, dir = %dir_str, "spawning aria2-next sidecar");

        let mut cmd = Command::new(bin_path);
        #[cfg(unix)]
        cmd.arg("--stop-with-process")
            .arg(std::process::id().to_string());
        // aria2-next is a console-subsystem binary; without this flag Windows
        // allocates a new console window for it alongside our GUI.
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        for arg in settings.aria2.ed2k_startup_args() {
            cmd.arg(arg);
        }
        let mut managed_ed2k = Vec::new();
        if let Err(e) =
            crate::ed2k_bootstrap::inject_managed_bootstrap_args(&mut managed_ed2k, &settings.aria2)
        {
            tracing::warn!(error = %e, "ed2k: managed bootstrap injection skipped");
        }
        for arg in managed_ed2k {
            cmd.arg(arg);
        }
        if let Some(log_file) = crate::logging::engine_log_path() {
            let level = crate::logging::normalize_engine_level(&settings.log.engine_level);
            cmd.arg("--log").arg(&log_file);
            cmd.arg("--log-level").arg(&level);
            tracing::info!(?log_file, level, "aria2-next log file");
        }
        let mut child = cmd
            .arg("--enable-rpc")
            .arg("--rpc-listen-all=false")
            .arg("--rpc-listen-port")
            .arg(port.to_string())
            .arg("--rpc-secret")
            .arg(&secret)
            .arg("--state-dir")
            .arg(&state_dir)
            .arg("--input-file")
            .arg(&session_str)
            .arg("--save-session")
            .arg(&session_str)
            .arg("--save-session-interval")
            .arg("5")
            .arg("--dir")
            .arg(&config.download_dir)
            .arg("--continue=true")
            .arg("--auto-file-renaming=true")
            .arg("--allow-overwrite=false")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("spawn aria2-next: {e}"))?;

        if let Some(out) = child.stdout.take() {
            pipe_lines(out, "aria2-stdout");
        }
        if let Some(err) = child.stderr.take() {
            pipe_lines(err, "aria2-stderr");
        }

        let ws_url = format!("ws://127.0.0.1:{port}/jsonrpc");
        let mut last_err = String::new();
        for attempt in 1..=10 {
            tokio::time::sleep(Duration::from_millis(500 * attempt as u64)).await;
            match Client::connect(&ws_url, Some(&secret)).await {
                Ok(client) => {
                    tracing::info!(port, "aria2-ws connected");
                    prune_error_tasks_in_aria2(&client).await;
                    let capabilities = match client.get_version().await {
                        Ok(v) => {
                            tracing::info!(
                                enabled_features = ?v.enabled_features,
                                version = ?v.version,
                                "aria2-next version"
                            );
                            EngineCapabilities::from_version(&v)
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "aria2-next getVersion failed; using default capabilities");
                            EngineCapabilities::default()
                        }
                    };
                    if let Some(pid) = child.id() {
                        let pid_path = config.session_path.join("aria2.pid");
                        if let Err(e) = std::fs::write(&pid_path, pid.to_string()) {
                            tracing::warn!(?e, "write aria2 pid file failed");
                        }
                    }
                    return Ok(Sidecar {
                        client,
                        child: Some(child),
                        capabilities,
                    });
                }
                Err(e) => {
                    last_err = format!("connect attempt {attempt}: {e}");
                    tracing::warn!("{last_err}");
                }
            }
        }
        Err(format!(
            "failed to connect aria2-ws after 10 attempts: {last_err}"
        ))
    }
}
