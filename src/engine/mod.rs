use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};

use aria2_ws::response::TaskStatus as Aria2TaskStatus;
use aria2_ws::{Client, Event, Notification, TaskOptions};
use tokio::io::AsyncBufReadExt;
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{interval, timeout, Duration};

use crate::aria2_fetcher;
use crate::task::{is_safe_out, TaskAdvancedOptions};

pub mod ed2k;
pub mod install;
pub(super) use ed2k::*;
pub(super) use install::*;

static MISSING_CHECK_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

const RPC_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
pub enum EngineCmd {
    AddDownload {
        urls: Vec<String>,
        save_dir: PathBuf,
        split: u16,
        advanced: TaskAdvancedOptions,
        bt_metadata_only: bool,
    },
    AddExternalDownload {
        urls: Vec<String>,
        save_dir: PathBuf,
        split: u16,
        advanced: TaskAdvancedOptions,
        headers: Vec<(String, String)>,
        bt_metadata_only: bool,
    },
    Pause(String),
    Resume(String),
    Remove {
        gid: String,
        delete_files: bool,
    },
    PauseAll,
    ResumeAll,
    RemoveAll {
        delete_files: bool,
    },
    Snapshot,
    PurgeResults(Vec<String>),
    ApplyAria2Options {
        options: TaskOptions,
    },
    AddTorrent {
        path: PathBuf,
        save_dir: PathBuf,
        split: u16,
        advanced: TaskAdvancedOptions,
        select_files: Option<Vec<u64>>,
    },
    FollowTorrent {
        gid: String,
        path: PathBuf,
        save_dir: PathBuf,
        split: u16,
        advanced: TaskAdvancedOptions,
        delete_after: bool,
    },
    SelectFiles {
        gid: String,
        files: Vec<u64>,
    },
    FetchTaskDetails(String),
    FetchTaskAdvanced(String),
    ChangeTaskAdvanced {
        gid: String,
        advanced: TaskAdvancedOptions,
    },
    ReaddTask {
        gid: String,
        url: String,
        save_dir: PathBuf,
        split: u16,
        paused: bool,
        bt_metadata_only: bool,
    },
    Redownload {
        gid: String,
        url: String,
        save_dir: PathBuf,
        split: u16,
        advanced: TaskAdvancedOptions,
        bt_metadata_only: bool,
    },
    Shutdown,
    ForceKill,
    DownloadAria2Update {
        version: String,
        asset_name: String,
        download_url: String,
        sha256: Option<String>,
    },
    RetryAria2Fetch,
    RestartEngine,
    ResumeGids(Vec<String>),
    CheckMissingFiles,
    ReloadSchedules,
    AddMetalink {
        path: PathBuf,
        save_dir: PathBuf,
        split: u16,
        advanced: TaskAdvancedOptions,
    },
    Ed2kSearchStart {
        keyword: String,
        options: serde_json::Map<String, serde_json::Value>,
        timeout_secs: u32,
    },
    Ed2kSearchCleanup {
        gid: String,
    },
    Ed2kBootstrapSyncNow,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    Added {
        gid: String,
        name: String,
        url: String,
        dir: String,
        info_hash: Option<String>,
        advanced: TaskAdvancedOptions,
        from_browser: bool,
        /// `true` when the task was surfaced by the startup sync of
        /// pre-existing aria2 state rather than by a user-initiated add.
        /// The UI uses this to decide whether a later completion belongs
        /// to a task the user started in this session.
        from_sync: bool,
    },
    Progress {
        gid: String,
        name: String,
        downloaded: u64,
        total: u64,
        speed: u64,
        upload_speed: u64,
        status: String,
        connections: u64,
        info_hash: Option<String>,
        is_seeding: bool,
        error_code: Option<String>,
        error_message: Option<String>,
    },
    TorrentAdded {
        gid: String,
        path: PathBuf,
    },
    Removed(String),
    TaskDetails {
        gid: String,
        details: crate::task::TaskDetails,
    },
    TaskDetailsFailed {
        gid: String,
    },
    SelectFilesFailed {
        gid: String,
    },
    TaskAdvancedLoaded {
        gid: String,
        options: Box<TaskAdvancedOptions>,
    },
    TaskAdvancedLoadFailed {
        gid: String,
    },
    TaskAdvancedApplied {
        gid: String,
        options: TaskAdvancedOptions,
    },
    TaskAdvancedApplyFailed {
        gid: String,
    },
    EngineReady,
    SyncComplete,
    EngineStopped,
    Aria2Status {
        stage: String,
        message: String,
    },
    Aria2Version {
        version: String,
    },
    Aria2UpdateApplied {
        version: String,
    },
    Aria2UpdateProgress {
        downloaded: u64,
        total: u64,
    },
    Aria2UpdateFailed {
        error: String,
    },
    Aria2FetchFailed {
        error: String,
    },
    GlobalSpeed {
        download: u64,
        upload: u64,
    },
    Aria2UpdateStaged {
        version: String,
    },
    EngineDegraded {
        reason: String,
    },
    FilesMissing {
        gids: Vec<String>,
    },
    Ed2kSearchStarted {
        gid: String,
    },
    Ed2kSearchResults {
        gid: String,
        results: serde_json::Value,
    },
    Ed2kSearchFailed {
        gid: String,
        error: String,
    },
    Ed2kBootstrapSynced {
        server_met_modified: Option<i64>,
        nodes_dat_modified: Option<i64>,
    },
    Ed2kBootstrapSyncFailed {
        error: String,
    },
}

pub type CmdTx = mpsc::UnboundedSender<EngineCmd>;
pub type CmdRx = mpsc::UnboundedReceiver<EngineCmd>;
pub type EventTx = mpsc::UnboundedSender<EngineEvent>;
pub type EventRx = mpsc::UnboundedReceiver<EngineEvent>;

#[derive(Clone)]
pub struct EngineHandle {
    pub cmd_tx: CmdTx,
}

pub fn spawn_engine() -> (EngineHandle, EventRx) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<EngineCmd>();
    let (event_tx, event_rx) = mpsc::unbounded_channel::<EngineEvent>();

    tokio::spawn(run_supervisor(cmd_rx, event_tx));

    (EngineHandle { cmd_tx }, event_rx)
}

struct Sidecar {
    client: Client,
    child: Option<Child>,
}

struct SidecarConfig {
    session_path: PathBuf,
    download_dir: PathBuf,
}

fn find_free_port_excluding(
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

fn generate_secret() -> String {
    crate::config::generate_secret()
}

fn pipe_lines<R: tokio::io::AsyncRead + Unpin + Send + 'static>(reader: R, target: &'static str) {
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

fn emit_sidecar_line(target: &'static str, line: &str, repeats: u32) {
    if line.trim().is_empty() {
        return;
    }
    tracing::debug!(target, "{line}");
    if repeats > 0 {
        tracing::debug!(target, repeats, "suppressed duplicated sidecar line(s)");
    }
}

fn parse_session_gid(line: &[u8]) -> Option<&str> {
    let rest = line.strip_prefix(b" gid=")?;
    let end = rest
        .iter()
        .position(|&b| b == b' ' || b == b'\t' || b == b'\r')
        .unwrap_or(rest.len());
    std::str::from_utf8(&rest[..end]).ok()
}

/// Pure rewrite of an aria2 session file: drop every download entry whose
/// `gid=` appears in `errors`. Preserves every byte of the input that
/// isn't part of a removed entry (option lines, the URI's trailing tab,
/// and blank-line separators between entries stay in place).
fn filter_error_session_blocks(raw: &[u8], errors: &HashSet<String>) -> (Vec<u8>, usize) {
    let mut lines: Vec<&[u8]> = Vec::new();
    let mut start = 0usize;
    for (i, &b) in raw.iter().enumerate() {
        if b != b'\n' {
            continue;
        }
        let mut end = i;
        if end > start && raw[end - 1] == b'\r' {
            end -= 1;
        }
        lines.push(&raw[start..end]);
        start = i + 1;
    }
    if start < raw.len() {
        let mut end = raw.len();
        if end > start && raw[end - 1] == b'\r' {
            end -= 1;
        }
        lines.push(&raw[start..end]);
    }
    let total = lines.len();
    if total == 0 {
        return (raw.to_vec(), 0);
    }

    let mut entries: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut body_started = false;
    let mut pending: Vec<usize> = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        let only_ws = line.iter().all(|&b| b == b' ' || b == b'\t' || b == b'\r');
        let is_blank = line.is_empty() || only_ws;
        let is_indent = !is_blank && line[0] == b' ';

        if is_blank {
            if !current.is_empty() && body_started {
                entries.push(std::mem::take(&mut current));
                body_started = false;
            }
            pending.push(idx);
            continue;
        }

        if is_indent {
            if current.is_empty() {
                let mut v = std::mem::take(&mut pending);
                v.push(idx);
                current = v;
            } else {
                current.push(idx);
            }
            body_started = true;
            continue;
        }

        if !current.is_empty() && body_started {
            entries.push(std::mem::take(&mut current));
            body_started = false;
        }
        if current.is_empty() {
            let mut v = std::mem::take(&mut pending);
            v.push(idx);
            current = v;
        } else {
            current.push(idx);
        }
    }
    if !current.is_empty() {
        entries.push(current);
    } else if !pending.is_empty() {
        if let Some(last) = entries.last_mut() {
            last.extend(pending);
        } else {
            for li in pending {
                entries.push(vec![li]);
            }
        }
    }

    let mut keep_line = vec![false; total];
    let mut dropped = 0usize;
    for entry in &entries {
        let mut gid = entry.iter().filter_map(|&li| parse_session_gid(lines[li]));
        let drop = gid.next().is_some_and(|g| errors.contains(g));
        if drop {
            dropped += 1;
            continue;
        }
        for &li in entry {
            keep_line[li] = true;
        }
    }
    if dropped == 0 {
        return (raw.to_vec(), 0);
    }

    let trailing_nl = raw.last() == Some(&b'\n');
    let mut out: Vec<u8> = Vec::with_capacity(raw.len());
    for (i, line) in lines.iter().enumerate() {
        if !keep_line[i] {
            continue;
        }
        out.extend_from_slice(line);
        if i + 1 < total || trailing_nl {
            out.push(b'\n');
        }
    }
    (out, dropped)
}

fn strip_error_tasks_from_session(session_file: &Path, db_path: &Path) -> usize {
    let raw = match std::fs::read(session_file) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, "session strip: read failed");
            return 0;
        }
    };
    if raw
        .iter()
        .all(|&b| b == b'\n' || b == b' ' || b == b'\t' || b == b'\r')
    {
        return 0;
    }
    let errors = crate::db::error_gids(db_path);
    if errors.is_empty() {
        return 0;
    }
    let (out, dropped) = filter_error_session_blocks(&raw, &errors);
    if dropped == 0 {
        return 0;
    }
    if let Err(e) = std::fs::write(session_file, &out) {
        tracing::warn!(error = %e, "session strip: write failed");
        return 0;
    }
    tracing::info!(
        count = dropped,
        "startup: stripped error-state entries from session.txt"
    );
    dropped
}

/// Post-spawn cleanup: enumerate aria2's stopped-task list and remove any
/// task in `error` status so it cannot be re-resurrected by the next
/// `--save-session` write or the next `--input-file` replay on restart.
///
/// aria2 is the source of truth here — the SQLite row may still report
/// `waiting` for up to ~1 s after a task fails (or forever if the process
/// is killed mid-flush), so filtering on DB status was unreliable. Using
/// aria2's own `tell_stopped` view gives the same answer regardless of
/// flush timing. DB rows are intentionally left in place: the UI still
/// shows the task as `Error` so the user can delete it or hit "重新下载",
/// which generates a fresh GID via `aria2.addUri`.
///
/// Any failure (RPC error, individual `force_remove` failure) is logged at
/// `warn` and treated as a no-op — the spawn path must never be blocked
/// by this cleanup.
async fn prune_error_tasks_in_aria2(client: &Client) {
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
    async fn spawn(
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
                    let _ = client.get_version().await.map(|v| {
                        tracing::info!(enabled_features = ?v.enabled_features, version = ?v.version, "aria2-next version");
                    });
                    if let Some(pid) = child.id() {
                        let pid_path = config.session_path.join("aria2.pid");
                        if let Err(e) = std::fs::write(&pid_path, pid.to_string()) {
                            tracing::warn!(?e, "write aria2 pid file failed");
                        }
                    }
                    return Ok(Sidecar {
                        client,
                        child: Some(child),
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

/// Map an aria2-ws task-status enum to the lowercase string used on
/// the wire and persisted in our database.
fn status_to_string(status: &aria2_ws::response::TaskStatus) -> &'static str {
    match status {
        Aria2TaskStatus::Active => "active",
        Aria2TaskStatus::Waiting => "waiting",
        Aria2TaskStatus::Paused => "paused",
        Aria2TaskStatus::Complete => "complete",
        Aria2TaskStatus::Error => "error",
        Aria2TaskStatus::Removed => "removed",
    }
}

/// Extract the basename of `uri`, stripping any query/fragment and trailing
/// `/`s. Returns `None` if the URL has no path segment or the result is
/// empty. Both `/` and `\\` are accepted as path separators so Windows file
/// paths still parse.
pub(crate) fn basename(uri: &str) -> Option<String> {
    let trimmed = uri.split('?').next().unwrap_or(uri);
    let trimmed = trimmed.trim_end_matches('/');
    let seg = trimmed.rsplit(['/', '\\']).next()?;
    if seg.is_empty() {
        return None;
    }
    Some(percent_decode_path_segment(seg))
}

fn percent_decode_path_segment(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            let hi = hex_val(bytes[i + 1]);
            let lo = hex_val(bytes[i + 2]);
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

/// Returns `true` when `url` points to a `.torrent` file (case-insensitive,
/// after stripping the query string).
pub(crate) fn is_torrent_url(url: &str) -> bool {
    basename(url)
        .map(|n| n.to_lowercase().ends_with(".torrent"))
        .unwrap_or(false)
}

/// Returns `true` when `url` is a `magnet:` link (case-insensitive,
/// leading whitespace tolerated).
pub(crate) fn is_magnet_url(url: &str) -> bool {
    url.trim_start().to_ascii_lowercase().starts_with("magnet:")
}

/// Returns `true` when `p` ends with a `.metalink` / `.meta4` extension
/// (ASCII-case insensitive). Matches on the last extension component only.
pub fn is_metalink_file(p: &Path) -> bool {
    p.extension()
        .map(|e| {
            let l = e.to_string_lossy().to_ascii_lowercase();
            l == "metalink" || l == "meta4"
        })
        .unwrap_or(false)
}

/// Apply aria2 task-option tweaks that depend on the URL kind.
///
/// - For `.torrent` file URLs (`http(s)://.../foo.torrent`), disable
///   `follow-torrent` so aria2 treats the payload as a regular file rather
///   than auto-loading it as a BitTorrent swarm (the caller has already
///   resolved it through `add_torrent` and wants the bytes saved as-is).
/// - For `bt_metadata_only` metadata-only magnet downloads, set both
///   `bt-metadata-only=true` and `bt-save-metadata=true` so aria2 stops
///   after fetching the `.torrent` metadata and writes it back to disk.
fn apply_bt_url_options(opts: &mut TaskOptions, url: &str, bt_metadata_only: bool) {
    if is_torrent_url(url) {
        opts.extra_options
            .insert("follow-torrent".to_string(), "false".into());
    }
    if bt_metadata_only && is_magnet_url(url) {
        opts.extra_options
            .insert("bt-metadata-only".to_string(), "true".into());
        opts.extra_options
            .insert("bt-save-metadata".to_string(), "true".into());
    }
}

/// Collect the local filesystem paths aria2 will write (or already wrote)
/// for the task in `s`, used by file deletion and missing-file detection.
///
/// aria2 reports a per-file `path` (filled in once the file is created /
/// resolved); for downloads still buffering we fall back to `dir + basename`
/// of the first source URI when no path is yet known. Entries with neither
/// a path nor a usable URI basename are skipped.
fn collect_file_paths(s: &aria2_ws::response::Status) -> Vec<String> {
    let mut paths = Vec::new();
    for f in &s.files {
        if !f.path.is_empty() {
            paths.push(f.path.clone());
        } else if let Some(uri) = f.uris.first() {
            if let Some(name) = basename(&uri.uri) {
                paths.push(
                    std::path::Path::new(&s.dir)
                        .join(name)
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    paths
}

/// Derive a human-readable display name for a task from its aria2 status,
/// used by the GUI before the user-visible torrent name has been resolved.
///
/// Falls back through: file basename of the first file's declared `path`,
/// then basename of the first source URI, then the gid itself when neither
/// yields a usable name. The gid fallback guarantees we always emit a
/// non-empty name (the UI expects `name` to be present).
fn name_from_status(s: &aria2_ws::response::Status) -> String {
    if let Some(file) = s.files.first() {
        let path = std::path::Path::new(&file.path);
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if !name.is_empty() {
                return name.to_string();
            }
        }
        if let Some(u) = file.uris.first() {
            if let Some(b) = basename(&u.uri) {
                return b;
            }
        }
    }
    s.gid.clone()
}

async fn emit_added(
    event_tx: &EventTx,
    s: &aria2_ws::response::Status,
    advanced: TaskAdvancedOptions,
    from_sync: bool,
) {
    let url = s
        .files
        .first()
        .and_then(|f| f.uris.first())
        .map(|u| u.uri.clone())
        .unwrap_or_default();
    let _ = event_tx.send(EngineEvent::Added {
        gid: s.gid.clone(),
        name: name_from_status(s),
        url,
        dir: s.dir.clone(),
        info_hash: s.info_hash.clone(),
        advanced,
        from_browser: false,
        from_sync,
    });
}

#[derive(PartialEq, Eq)]
struct ProgressSignature {
    name: String,
    downloaded: u64,
    total: u64,
    speed: u64,
    upload_speed: u64,
    status: &'static str,
    connections: u64,
    info_hash: Option<String>,
    is_seeding: bool,
    error_code: Option<String>,
    error_message: Option<String>,
}

impl ProgressSignature {
    fn from_status(s: &aria2_ws::response::Status) -> Self {
        Self {
            name: name_from_status(s),
            downloaded: s.completed_length,
            total: s.total_length,
            speed: s.download_speed,
            upload_speed: s.upload_speed,
            status: status_to_string(&s.status),
            connections: s.connections,
            info_hash: s.info_hash.clone(),
            is_seeding: s.seeder.unwrap_or(false),
            error_code: s.error_code.clone(),
            error_message: s.error_message.clone(),
        }
    }
}

fn should_emit_progress(
    last: &mut HashMap<String, ProgressSignature>,
    gid: &str,
    signature: ProgressSignature,
) -> bool {
    if last.get(gid) == Some(&signature) {
        return false;
    }
    last.insert(gid.to_string(), signature);
    true
}

async fn emit_progress(event_tx: &EventTx, s: &aria2_ws::response::Status) {
    let _ = event_tx.send(EngineEvent::Progress {
        gid: s.gid.clone(),
        name: name_from_status(s),
        downloaded: s.completed_length,
        total: s.total_length,
        speed: s.download_speed,
        upload_speed: s.upload_speed,
        status: status_to_string(&s.status).to_string(),
        connections: s.connections,
        info_hash: s.info_hash.clone(),
        is_seeding: s.seeder.unwrap_or(false),
        error_code: s.error_code.clone(),
        error_message: s.error_message.clone(),
    });
}

async fn fetch_all_tasks(client: &Client) -> Vec<aria2_ws::response::Status> {
    match fetch_all_tasks_strict(client).await {
        Ok((all, _)) => all,
        Err(e) => {
            tracing::warn!("fetch_all_tasks failed: {e}");
            Vec::new()
        }
    }
}

async fn fetch_all_tasks_strict(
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
async fn check_missing_files(client: &Client) -> Vec<String> {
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

fn path_exists(p: &str) -> bool {
    match std::fs::metadata(p) {
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        Ok(_) => true,
    }
}

/// Return the lower-cased host of `uri`, or `None` when the URI does not
/// parse. Used to deduplicate proxy exceptions and the "same-origin"
/// check in the extension API.
fn url_host(uri: &str) -> Option<String> {
    reqwest::Url::parse(uri)
        .ok()?
        .host_str()
        .map(|h| h.to_ascii_lowercase())
}

async fn sync_existing_tasks(client: &Client, event_tx: &EventTx) -> bool {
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

async fn remove_task_from_aria2(client: &Client, gid: &str) {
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

async fn delete_task_files(paths: &[String]) {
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

fn base_task_options(dir: &Path, split: u16) -> TaskOptions {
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
fn has_header_control_chars(name: &str, value: &str) -> bool {
    [name, value]
        .iter()
        .any(|s| s.chars().any(|c| matches!(c, '\r' | '\n' | '\0')))
}

/// Extract the value of the first `Cookie` header from an aria2 `getOption`
/// response. aria2 does not expose a top-level `cookie` option; cookies are
/// stored inside the `header` array (case-insensitive name prefix).
fn cookie_from_get_option(value: &serde_json::Value) -> String {
    let serde_json::Value::Object(map) = value else {
        return String::new();
    };
    let Some(serde_json::Value::Array(headers)) = map.get("header") else {
        return String::new();
    };
    for entry in headers {
        if let serde_json::Value::String(s) = entry {
            if let Some(rest) = strip_cookie_header(s) {
                return rest.to_string();
            }
        }
    }
    String::new()
}

fn strip_cookie_header(entry: &str) -> Option<&str> {
    let (name, value) = entry.split_once(':')?;
    if name.trim().eq_ignore_ascii_case("cookie") {
        Some(value.trim())
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
async fn add_download_internal(
    client: &Client,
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
        apply_bt_url_options(&mut opts, url, bt_metadata_only);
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
async fn add_torrent_and_emit(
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
async fn add_metalink_and_emit(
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
async fn resume_staggered(client: &Client, gids: Option<HashSet<String>>, event_tx: &EventTx) {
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

async fn handle_client_cmd(
    client: &Client,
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
            let mut options = TaskOptions::default();
            advanced.apply_change(&mut options);
            let params = match serde_json::to_value(options) {
                Ok(v) => vec![serde_json::Value::String(gid.clone()), v],
                Err(e) => {
                    tracing::warn!(?gid, error = ?e, "serialize advanced options failed");
                    let _ = event_tx.send(EngineEvent::TaskAdvancedApplyFailed { gid });
                    return Ok(());
                }
            };
            match client
                .call_and_wait::<serde_json::Value>("changeOption", params)
                .await
            {
                Ok(_) => {
                    let _ = client.save_session().await;
                    let _ = event_tx.send(EngineEvent::TaskAdvancedApplied {
                        gid,
                        options: advanced,
                    });
                }
                Err(e) => {
                    tracing::warn!(?gid, error = ?e, "changeOption advanced failed");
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
            apply_bt_url_options(&mut options, &url, bt_metadata_only);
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
            apply_bt_url_options(&mut options, &url, bt_metadata_only);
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
            if let Err(e) = apply_global_options(client, options).await {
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

async fn apply_global_options(client: &Client, options: TaskOptions) -> Result<(), String> {
    let params = serde_json::to_value(options).map_err(|e| format!("serialize options: {e}"))?;
    match timeout(
        RPC_TIMEOUT,
        client.call_and_wait::<String>("changeGlobalOption", vec![params]),
    )
    .await
    {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(format!("change_global_option: {e}")),
        Err(_) => Err("change_global_option timed out".into()),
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

async fn apply_speed_limits(client: &Client, settings: &crate::config::Settings, inside: bool) {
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
    if let Err(e) = apply_global_options(client, options).await {
        tracing::warn!("apply scheduled speed limits failed: {e}");
    } else {
        tracing::info!(inside, "scheduled speed limit window transition");
    }
}

fn run_scheduler(client: Client, event_tx: EventTx) -> JoinHandle<()> {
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
                apply_speed_limits(&client, &settings, true).await;
            } else if !cur && inside {
                inside = false;
                apply_speed_limits(&client, &settings, false).await;
            }

            if missing_enabled && last_missing_check.elapsed() >= MISSING_CHECK_INTERVAL {
                last_missing_check = tokio::time::Instant::now();
                trigger_missing_files_check(client.clone(), event_tx.clone());
            }
        }
    })
}

fn installed_version() -> String {
    aria2_fetcher::installed_version().unwrap_or_default()
}

async fn boot(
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
    let mut sidecar = Sidecar::spawn(&bin_path, config, event_tx).await?;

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

async fn poll_loop(poll_client: Client, poll_event_tx: EventTx) {
    let mut ticker = interval(Duration::from_millis(1000));
    let mut slow = interval(Duration::from_secs(10));
    let mut stopped_seen: HashSet<String> = HashSet::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut terminal: HashSet<String> = HashSet::new();
    let mut orphan_grace: HashMap<String, u32> = HashMap::new();
    let mut last_logged_pct: HashMap<String, u32> = HashMap::new();
    let mut last_progress: HashMap<String, ProgressSignature> = HashMap::new();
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
                match timeout(RPC_TIMEOUT, poll_client.get_global_stat()).await {
                    Ok(Ok(stat)) => {
                        let _ = poll_event_tx.send(EngineEvent::GlobalSpeed {
                            download: stat.download_speed,
                            upload: stat.upload_speed,
                        });
                    }
                    Ok(Err(e)) => tracing::warn!("get_global_stat: {e}"),
                    Err(_) => tracing::debug!("get_global_stat timed out"),
                }
            }
            _ = slow.tick() => {
                let (active_res, waiting_res, stopped_res) = tokio::join!(
                    timeout(RPC_TIMEOUT, poll_client.tell_active()),
                    timeout(RPC_TIMEOUT, poll_client.tell_waiting(-1, 1000)),
                    timeout(RPC_TIMEOUT, poll_client.tell_stopped(-1, 1000)),
                );
                let (active, waiting, stopped) = match (active_res, waiting_res, stopped_res) {
                    (Ok(Ok(a)), Ok(Ok(w)), Ok(Ok(s))) => (a, w, s),
                    _ => {
                        tracing::debug!("slow scan skipped (rpc failure/timeout)");
                        continue;
                    }
                };
                let mut all = active;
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

fn on_sidecar_ready(sidecar: &Sidecar, event_tx: &EventTx) -> Vec<JoinHandle<()>> {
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
    tokio::spawn(async move {
        let opts = crate::config::load().effective_task_options();
        if let Err(e) = apply_global_options(&boot_client, opts).await {
            tracing::warn!("boot apply global options: {e}");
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

fn start_scheduler(sidecar: &Sidecar, event_tx: &EventTx) -> JoinHandle<()> {
    run_scheduler(sidecar.client.clone(), event_tx.clone())
}

async fn graceful_stop(client: &Client, event_tx: &EventTx, warn_msg: &str) {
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
async fn install_sidecar(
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

async fn run_supervisor(mut cmd_rx: CmdRx, event_tx: EventTx) {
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
                            if let Err(e) = handle_client_cmd(&s.client, cmd, &event_tx).await {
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

#[cfg(test)]
mod tests {
    use super::*;
    use aria2_ws::response::TaskStatus as Aria2TaskStatus;

    fn signature(downloaded: u64) -> ProgressSignature {
        ProgressSignature {
            name: "file.bin".to_string(),
            downloaded,
            total: 100,
            speed: 0,
            upload_speed: 0,
            status: "active",
            connections: 0,
            info_hash: None,
            is_seeding: false,
            error_code: None,
            error_message: None,
        }
    }

    #[test]
    fn progress_dedupe_skips_unchanged_and_emits_changed() {
        let mut last = HashMap::new();
        assert!(should_emit_progress(&mut last, "g1", signature(10)));
        assert!(!should_emit_progress(&mut last, "g1", signature(10)));
        assert!(should_emit_progress(&mut last, "g1", signature(11)));
        assert!(should_emit_progress(&mut last, "g2", signature(10)));
    }

    #[test]
    fn status_to_string_all_variants() {
        assert_eq!(status_to_string(&Aria2TaskStatus::Active), "active");
        assert_eq!(status_to_string(&Aria2TaskStatus::Waiting), "waiting");
        assert_eq!(status_to_string(&Aria2TaskStatus::Paused), "paused");
        assert_eq!(status_to_string(&Aria2TaskStatus::Complete), "complete");
        assert_eq!(status_to_string(&Aria2TaskStatus::Error), "error");
        assert_eq!(status_to_string(&Aria2TaskStatus::Removed), "removed");
    }

    #[test]
    fn basename_with_query() {
        assert_eq!(
            basename("https://example.com/path/file.bin?download=1"),
            Some("file.bin".to_string()),
        );
    }

    #[test]
    fn basename_with_fragment() {
        // Fragments are NOT stripped — only the query is.
        assert_eq!(
            basename("https://example.com/file.zip#section"),
            Some("file.zip#section".to_string()),
        );
    }

    #[test]
    fn basename_trailing_slash() {
        assert_eq!(
            basename("https://example.com/path/"),
            Some("path".to_string()),
        );
        // The hostname is itself the trailing path segment.
        assert_eq!(
            basename("https://example.com/"),
            Some("example.com".to_string())
        );
    }

    #[test]
    fn basename_relative_path() {
        assert_eq!(basename("dir/file.iso"), Some("file.iso".to_string()));
        assert_eq!(basename("file.iso"), Some("file.iso".to_string()));
        assert_eq!(basename("C:\\dir\\file.iso"), Some("file.iso".to_string()));
    }

    #[test]
    fn basename_percent_encoded() {
        assert_eq!(
            basename("https://example.com/my%20file.bin"),
            Some("my file.bin".to_string()),
        );
        assert_eq!(
            basename("https://example.com/%E4%B8%AD%E6%96%87.zip"),
            Some("中文.zip".to_string()),
        );
        // A malformed escape (`%A-`) stays literal; the lone 0xE4 byte it
        // leaves behind is not valid UTF-8 and decodes to U+FFFD.
        assert_eq!(
            basename("https://example.com/%E4%A-%E4%B8%AD.bin"),
            Some("\u{fffd}%A-中.bin".to_string()),
        );
        assert_eq!(
            basename("https://example.com/a+b.bin"),
            Some("a+b.bin".to_string()),
        );
    }

    #[test]
    fn is_safe_out_blocks_unsafe() {
        assert!(!is_safe_out(""));
        assert!(!is_safe_out("."));
        assert!(!is_safe_out(".."));
        assert!(!is_safe_out("a/b"));
        assert!(!is_safe_out("a\\b"));
        assert!(!is_safe_out("a\0b"));
        assert!(!is_safe_out("a\nb"));
        assert!(!is_safe_out("a\tb"));
        assert!(is_safe_out("中文.zip"));
        assert!(is_safe_out("my file.bin"));
        assert!(is_safe_out("a+b.bin"));
    }

    #[test]
    fn is_torrent_url_matches_extension() {
        assert!(is_torrent_url("https://example.com/x.torrent"));
        assert!(is_torrent_url("https://example.com/X.TORRENT?x=1"));
        assert!(!is_torrent_url("https://example.com/file.bin"));
        assert!(!is_torrent_url("not a url"));
    }

    #[test]
    fn is_magnet_url_case_and_whitespace() {
        assert!(is_magnet_url("magnet:?xt=urn:btih:abc"));
        assert!(is_magnet_url("MAGNET:?xt=urn:btih:abc"));
        assert!(is_magnet_url("Magnet:?xt=urn:btih:abc"));
        assert!(is_magnet_url("  magnet:?xt=urn:btih:abc"));
        assert!(!is_magnet_url("http://example.com"));
        assert!(!is_magnet_url(""));
    }

    #[test]
    fn select_file_csv_empty() {
        assert_eq!(select_file_csv(&[]), None);
    }

    #[test]
    fn select_file_csv_single() {
        assert_eq!(select_file_csv(&[3]), Some("3".to_string()));
    }

    #[test]
    fn select_file_csv_consecutive() {
        assert_eq!(select_file_csv(&[0, 1, 2]), Some("0,1,2".to_string()));
    }

    #[test]
    fn select_file_csv_with_gaps() {
        assert_eq!(select_file_csv(&[0, 2, 5]), Some("0,2,5".to_string()));
    }

    #[test]
    fn parse_all_proxy_empty() {
        assert_eq!(
            parse_all_proxy(""),
            (String::new(), String::new(), String::new())
        );
    }

    #[test]
    fn parse_all_proxy_http_no_auth() {
        assert_eq!(
            parse_all_proxy("http://127.0.0.1:8080"),
            (
                "http://127.0.0.1:8080".to_string(),
                String::new(),
                String::new()
            ),
        );
    }

    #[test]
    fn parse_all_proxy_socks5() {
        assert_eq!(
            parse_all_proxy("socks5://127.0.0.1:1080"),
            (
                "socks5://127.0.0.1:1080".to_string(),
                String::new(),
                String::new()
            ),
        );
        assert_eq!(
            parse_all_proxy("socks5h://1.2.3.4:1080"),
            (
                "socks5h://1.2.3.4:1080".to_string(),
                String::new(),
                String::new()
            ),
        );
        assert_eq!(
            parse_all_proxy("socks4://1.2.3.4:1080"),
            (
                "socks4://1.2.3.4:1080".to_string(),
                String::new(),
                String::new()
            ),
        );
    }

    #[test]
    fn parse_all_proxy_with_user_and_pass() {
        assert_eq!(
            parse_all_proxy("http://alice:secret@1.2.3.4:80"),
            (
                "http://1.2.3.4:80".to_string(),
                "alice".to_string(),
                "secret".to_string()
            ),
        );
    }

    #[test]
    fn parse_all_proxy_user_only() {
        assert_eq!(
            parse_all_proxy("socks5://alice@1.2.3.4:1080"),
            (
                "socks5://1.2.3.4:1080".to_string(),
                "alice".to_string(),
                String::new()
            ),
        );
    }

    #[test]
    fn parse_all_proxy_no_scheme() {
        assert_eq!(
            parse_all_proxy("1.2.3.4:8080"),
            ("1.2.3.4:8080".to_string(), String::new(), String::new()),
        );
    }

    #[test]
    fn parse_all_proxy_pass_with_colon() {
        // userinfo `u:p@ss:wo/rd` → split on LAST `:` → user=`u:p@ss`,
        // pass=`wo/rd` (rsplit_once).
        let (server, user, pass) = parse_all_proxy("http://u:p@ss:wo/rd@h:1");
        assert_eq!(server, "http://h:1");
        assert_eq!(user, "u:p@ss");
        assert_eq!(pass, "wo/rd");
    }

    #[test]
    fn has_header_control_chars_rejects_crlf() {
        assert!(has_header_control_chars("X-Header", "value\r\nInjection"));
        assert!(has_header_control_chars("X-Header", "value\n"));
        assert!(has_header_control_chars("X-Header", "value\r"));
        assert!(has_header_control_chars("X-Header\rinjected", "value"));
        assert!(has_header_control_chars("X-Header\ninjected", "value"));
    }

    #[test]
    fn has_header_control_chars_rejects_null() {
        assert!(has_header_control_chars("X-Header", "value\0here"));
    }

    #[test]
    fn has_header_control_chars_allows_tabs_and_spaces() {
        assert!(!has_header_control_chars("X-Header", "value with spaces"));
        assert!(!has_header_control_chars("X-Header", "value\twith\ttabs"));
    }

    #[test]
    fn url_host_extracts_lowercase() {
        assert_eq!(
            url_host("https://Example.COM/path"),
            Some("example.com".to_string())
        );
        assert_eq!(
            url_host("http://127.0.0.1:8080/"),
            Some("127.0.0.1".to_string())
        );
        assert_eq!(url_host("not a url"), None);
    }

    #[test]
    fn is_metalink_file_matches_both_extensions() {
        assert!(is_metalink_file(&std::path::PathBuf::from("foo.metalink")));
        assert!(is_metalink_file(&std::path::PathBuf::from("FOO.METALINK")));
        assert!(is_metalink_file(&std::path::PathBuf::from("foo.meta4")));
        assert!(!is_metalink_file(&std::path::PathBuf::from("foo.torrent")));
        assert!(!is_metalink_file(&std::path::PathBuf::from("foo.txt")));
        assert!(!is_metalink_file(&std::path::PathBuf::from("foo")));
    }

    #[test]
    fn is_safe_gid_rejects_path_traversal() {
        assert!(is_safe_gid("0123abc"));
        assert!(is_safe_gid("DEADBEEF"));
        assert!(!is_safe_gid(""));
        assert!(!is_safe_gid("../etc"));
        assert!(!is_safe_gid("0123 xyz"));
        assert!(!is_safe_gid("0123_gid"));
    }

    #[test]
    fn follow_metalink_serializes_into_change_global_option_payload() {
        let opts = aria2_ws::TaskOptions {
            extra_options: {
                let mut m = serde_json::Map::new();
                m.insert(
                    "follow-metalink".to_string(),
                    serde_json::Value::String("true".to_string()),
                );
                m
            },
            ..Default::default()
        };
        let v = serde_json::to_value(&opts).unwrap();
        let obj = v.as_object().expect("TaskOptions serializes to object");
        let key = obj
            .get("follow-metalink")
            .expect("follow-metalink key present");
        assert_eq!(key, &serde_json::Value::String("true".to_string()));
    }

    fn value_with_header(headers: Vec<serde_json::Value>) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        m.insert("header".to_string(), serde_json::Value::Array(headers));
        serde_json::Value::Object(m)
    }

    #[test]
    fn cookie_from_get_option_extracts_cookie_header() {
        let value = value_with_header(vec![
            serde_json::Value::String("User-Agent: x".to_string()),
            serde_json::Value::String("Cookie: a=b; c=d".to_string()),
        ]);
        assert_eq!(cookie_from_get_option(&value), "a=b; c=d");
    }

    #[test]
    fn cookie_from_get_option_case_insensitive_name() {
        let value = value_with_header(vec![serde_json::Value::String(
            "cookie: session=xyz".to_string(),
        )]);
        assert_eq!(cookie_from_get_option(&value), "session=xyz");
    }

    #[test]
    fn cookie_from_get_option_returns_empty_when_absent() {
        let value = value_with_header(vec![serde_json::Value::String("X-Foo: bar".to_string())]);
        assert_eq!(cookie_from_get_option(&value), "");
        let empty = serde_json::Value::Object(serde_json::Map::new());
        assert_eq!(cookie_from_get_option(&empty), "");
        let non_object = serde_json::Value::String("nope".to_string());
        assert_eq!(cookie_from_get_option(&non_object), "");
    }

    #[test]
    fn cookie_from_get_option_takes_first_cookie_entry() {
        let value = value_with_header(vec![
            serde_json::Value::String("Cookie: first=1".to_string()),
            serde_json::Value::String("Cookie: second=2".to_string()),
        ]);
        assert_eq!(cookie_from_get_option(&value), "first=1");
    }

    #[test]
    fn filter_error_session_blocks_drops_only_matching_gids() {
        let raw = b"\
http://err.example/a\t
 gid=deadbeefdeadbeef
 dir=/d
 out=a

http://keep.example/b\t
 gid=keepkeepkeep
 dir=/d
 out=b
";
        let mut errors = HashSet::new();
        errors.insert("deadbeefdeadbeef".to_string());

        let (out, dropped) = filter_error_session_blocks(raw, &errors);
        assert_eq!(dropped, 1);

        let out_str = std::str::from_utf8(&out).unwrap();
        assert!(!out_str.contains("deadbeefdeadbeef"));
        assert!(!out_str.contains("http://err.example/a"));
        assert!(out_str.contains("keepkeepkeep"));
        assert!(out_str.contains("http://keep.example/b\t"));
        assert!(out_str.contains(" out=b"));
        let expected = "\nhttp://keep.example/b\t\n gid=keepkeepkeep\n dir=/d\n out=b\n";
        assert_eq!(out_str, expected);
    }

    #[test]
    fn filter_error_session_blocks_handles_multi_uri_entry() {
        let raw = b"\
http://x/a
http://x/b
 gid=keepkeepkeep
 dir=/d

http://y/a\t
 gid=deadbeefdeadbeef
 dir=/d
";
        let mut errors = HashSet::new();
        errors.insert("deadbeefdeadbeef".to_string());

        let (out, dropped) = filter_error_session_blocks(raw, &errors);
        assert_eq!(dropped, 1);

        let out_str = std::str::from_utf8(&out).unwrap();
        assert!(out_str.contains("http://x/a"));
        assert!(out_str.contains("http://x/b"));
        assert!(out_str.contains("gid=keepkeepkeep"));
        assert!(!out_str.contains("deadbeefdeadbeef"));
        assert!(!out_str.contains("http://y/a"));
        let expected = "http://x/a\nhttp://x/b\n gid=keepkeepkeep\n dir=/d\n";
        assert_eq!(out_str, expected);
    }

    #[test]
    fn filter_error_session_blocks_keeps_blank_separator_between_kept_entries() {
        let raw = b"\
http://a.example\t
 gid=keepaaaaaaaaaaa
 dir=/d

http://b.example\t
 gid=keepbbbbbbbbbbb
 dir=/d
";
        let errors = HashSet::<String>::new();
        let (out, dropped) = filter_error_session_blocks(raw, &errors);
        assert_eq!(dropped, 0);
        let out_str = std::str::from_utf8(&out).unwrap();
        assert!(
            out_str.contains("\n\n"),
            "blank separator between two kept entries should be preserved; got: {:?}",
            out_str
        );
    }

    #[test]
    fn filter_error_session_blocks_keeps_unknown_entries() {
        let raw = b"\
http://x/a\t
 gid=unknownunknown00
 dir=/d
";
        let errors = HashSet::<String>::new();
        let (out, dropped) = filter_error_session_blocks(raw, &errors);
        assert_eq!(dropped, 0);
        assert_eq!(out.as_slice(), raw);
    }

    #[test]
    fn filter_error_session_blocks_no_change_returns_input() {
        let raw = b"\
http://x/a\t
 gid=keepkeepkeep
 dir=/d
";
        let mut errors = HashSet::new();
        errors.insert("deadbeefdeadbeef".to_string());
        let (out, dropped) = filter_error_session_blocks(raw, &errors);
        assert_eq!(dropped, 0);
        assert_eq!(out.as_slice(), raw);
    }
}
