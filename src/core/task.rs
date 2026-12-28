use std::path::PathBuf;

use aria2_ws::TaskOptions;

fn cookie_value_has_control_chars(value: &str) -> bool {
    value.chars().any(|c| matches!(c, '\r' | '\n' | '\0'))
}

/// Returns `true` when `s` is acceptable as an aria2 `out` (output file
/// name) value: a plain file name without path separators, `.` / `..`
/// markers or control characters.
///
/// The check guards the URL-derived file name on the add path and the
/// resolved rename on the re-download path. The Add dialog's explicit
/// rename keeps its historic behaviour of being forwarded verbatim.
pub(crate) fn is_safe_out(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains(['/', '\\', '\0'])
        && !s.bytes().any(|b| b.is_ascii_control())
}

fn cookie_header_entry(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || cookie_value_has_control_chars(value) {
        return None;
    }
    Some(format!("Cookie: {value}"))
}

fn is_cookie_header(entry: &str) -> bool {
    entry
        .split_once(':')
        .is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case("cookie"))
}

fn merge_cookie_header(current_headers: &[String], cookie: &str) -> Vec<String> {
    let mut merged: Vec<String> = current_headers
        .iter()
        .filter(|entry| !is_cookie_header(entry))
        .cloned()
        .collect();
    if let Some(entry) = cookie_header_entry(cookie) {
        merged.push(entry);
    }
    merged
}

fn push_cookie_header(opts: &mut TaskOptions, value: &str) {
    let Some(entry) = cookie_header_entry(value) else {
        return;
    };
    match opts.header.as_mut() {
        Some(headers) => {
            if !headers.iter().any(|h| h == &entry) {
                headers.push(entry);
            }
        }
        None => {
            opts.header = Some(vec![entry]);
        }
    }
}

/// Per-task overrides applied on top of the global `aria2` options when a
/// task is first added.
///
/// Empty strings mean "fall back to the global default"; non-empty values are
/// written into the corresponding aria2 option. Used by the Add dialog and
/// when re-issuing a task from history.
#[derive(Debug, Clone, Default)]
pub struct TaskAdvancedOptions {
    pub out: String,
    pub user_agent: String,
    pub http_user: String,
    pub http_passwd: String,
    pub referer: String,
    pub cookie: String,
    pub proxy_server: String,
    pub proxy_username: String,
    pub proxy_password: String,
}

impl TaskAdvancedOptions {
    /// Apply this override set onto `opts` for a brand-new download.
    ///
    /// Only writes keys whose override string is non-empty, leaving every
    /// other option untouched. Empty strings signal "no override" so the
    /// underlying aria2/global defaults apply.
    pub fn apply(&self, opts: &mut TaskOptions) {
        if !self.out.is_empty() {
            opts.out = Some(self.out.clone());
        }
        let extra = [
            ("user-agent", &self.user_agent),
            ("http-user", &self.http_user),
            ("http-passwd", &self.http_passwd),
            ("referer", &self.referer),
        ];
        for (key, value) in extra {
            if !value.is_empty() {
                opts.extra_options
                    .insert(key.to_string(), serde_json::Value::String(value.clone()));
            }
        }
        push_cookie_header(opts, &self.cookie);
        if let Some(proxy) = crate::config::all_proxy_url(
            &self.proxy_server,
            &self.proxy_username,
            &self.proxy_password,
        ) {
            opts.all_proxy = Some(proxy);
        }
    }

    /// Apply this override set onto `opts` for an existing task being edited.
    ///
    /// Unlike [`Self::apply`], every field is rewritten — including clearing
    /// previously-set headers by overwriting them with the empty string and
    /// resetting `all_proxy` to its default. `current_headers` is the task's
    /// current aria2 `header` array from `getOption`; non-Cookie entries (for
    /// example browser-extension `requestHeaders`) are preserved while any
    /// old `Cookie:` entries are replaced by `self.cookie` (or removed when it
    /// is empty). The `header` key is always written so clearing works.
    pub fn apply_change(&self, opts: &mut TaskOptions, current_headers: &[String]) {
        if !self.out.is_empty() {
            opts.out = Some(self.out.clone());
        }
        let extra = [
            ("user-agent", &self.user_agent),
            ("http-user", &self.http_user),
            ("http-passwd", &self.http_passwd),
            ("referer", &self.referer),
        ];
        for (key, value) in extra {
            opts.extra_options
                .insert(key.to_string(), serde_json::Value::String(value.clone()));
        }
        opts.header = Some(merge_cookie_header(current_headers, &self.cookie));
        opts.all_proxy = Some(
            crate::config::all_proxy_url(
                &self.proxy_server,
                &self.proxy_username,
                &self.proxy_password,
            )
            .unwrap_or_default(),
        );
    }

    /// Returns `true` when every override field is empty (i.e. this task uses
    /// only the global defaults).
    pub fn is_empty(&self) -> bool {
        self.out.is_empty()
            && self.user_agent.is_empty()
            && self.http_user.is_empty()
            && self.http_passwd.is_empty()
            && self.referer.is_empty()
            && self.cookie.is_empty()
            && self.proxy_server.is_empty()
            && self.proxy_username.is_empty()
            && self.proxy_password.is_empty()
    }
}

/// Snapshot of a download tracked by the UI.
///
/// Mirrors the aria2 fields we surface to the user, plus a few UI-only flags
/// (`is_seeding`, `metadata_only`) that derive from aria2 events. All numeric
/// progress fields are monotonically non-decreasing per task.
#[derive(Debug, Clone)]
pub struct DownloadTask {
    pub gid: String,
    pub name: String,
    pub url: String,
    pub save_dir: PathBuf,
    pub downloaded: u64,
    pub total: u64,
    pub speed: u64,
    pub upload_speed: u64,
    pub status: TaskStatus,
    pub connections: u64,
    pub added_at: i64,
    pub info_hash: Option<String>,
    pub metadata_probe_size: Option<u64>,
    pub is_seeding: bool,
    pub metadata_only: bool,
    pub advanced: Option<TaskAdvancedOptions>,
}

impl DownloadTask {
    /// Returns the download progress as a percentage in `[0, 100]`.
    ///
    /// Returns `0.0` when `total` is `0` (unknown size) to avoid division by
    /// zero; otherwise clamps to `100.0` so overshoot from late-arriving
    /// `completed` updates never displays as more than complete.
    pub fn progress_pct(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.downloaded as f64 / self.total as f64 * 100.0).min(100.0) as f32
        }
    }

    /// Returns the estimated seconds remaining, or `None` when unknown.
    ///
    /// `None` is returned both when `speed == 0` (stalled/idle) and when the
    /// task has no remaining bytes (already complete). Saturating subtraction
    /// guards against overshoot from late progress updates.
    pub fn eta_secs(&self) -> Option<u64> {
        if self.speed == 0 {
            return None;
        }
        let remaining = self.total.saturating_sub(self.downloaded);
        Some(remaining / self.speed)
    }

    /// Returns `true` while the task is in a non-terminal aria2 state.
    pub fn is_download_active(&self) -> bool {
        matches!(self.status, TaskStatus::Active | TaskStatus::Waiting)
    }

    /// Returns `true` only when the task has reached the `Completed` state.
    /// For seeding BitTorrent tasks that remain `active`, use
    /// [`Self::is_download_complete`] instead.
    pub fn is_completed(&self) -> bool {
        matches!(self.status, TaskStatus::Completed)
    }

    /// Returns `true` when the user-visible download has finished, even if
    /// the task is still seeding. Seeding BitTorrent tasks stay `active` in
    /// aria2 but should be rendered as complete by the UI.
    pub fn is_download_complete(&self) -> bool {
        is_download_complete(self.status.to_str(), self.is_seeding)
    }

    /// The per-task overrides to reuse when this task is re-downloaded.
    ///
    /// User-Agent / Referer / Cookie / proxy are carried over verbatim.
    /// The output file name (`out`) is resolved in this order:
    ///
    /// 1. an explicit rename recorded for the task wins;
    /// 2. otherwise the file name produced by the previous download is
    ///    reused (single-file, non-BitTorrent tasks only);
    /// 3. otherwise `out` stays empty and aria2 picks the name itself.
    pub fn redownload_advanced(&self) -> TaskAdvancedOptions {
        let mut advanced = self.advanced.clone().unwrap_or_default();
        if !advanced.out.is_empty() {
            if is_safe_out(&advanced.out) {
                return advanced;
            }
            advanced.out.clear();
        }
        if self.info_hash.is_none() && !self.is_magnet() {
            if let Some(name) = self.usable_output_name() {
                advanced.out = name.to_string();
            }
        }
        advanced
    }

    /// Returns `true` when the task's source is a magnet link.
    fn is_magnet(&self) -> bool {
        self.url
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("magnet:")
    }

    /// The file name produced by the previous download, if it may be reused
    /// as an aria2 `out` value.
    ///
    /// Placeholder names written before a torrent's metadata is resolved
    /// (`[METADATA]…`, `magnet:`) and the gid fallback emitted by
    /// `name_from_status` when aria2 reports no usable name are rejected.
    fn usable_output_name(&self) -> Option<&str> {
        let name = self.name.as_str();
        if name.is_empty() || name == self.gid {
            return None;
        }
        if name.starts_with("[METADATA]") || name.starts_with("magnet:") {
            return None;
        }
        if name.contains("://") {
            return None;
        }
        if !is_safe_out(name) {
            return None;
        }
        Some(name)
    }
}

/// Underlying rule for [`DownloadTask::is_download_complete`].
///
/// A task is considered complete when its aria2 status is `complete`, or
/// when it is an `active` BitTorrent task that has switched to seeding mode
/// (aria2 reports `active` forever for seeders).
pub(crate) fn is_download_complete(status: &str, is_seeding: bool) -> bool {
    status == "complete" || (status == "active" && is_seeding)
}

/// High-level lifecycle states used by the UI to render and filter tasks.
///
/// These are a closed enum, not raw aria2 status strings, so the rest of the
/// app can pattern-match without worrying about aria2 introducing new state
/// names. Use [`Self::from_engine`] to bridge aria2's lowercase strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Waiting,
    Active,
    Paused,
    Completed,
    Error,
    Removed,
}

impl TaskStatus {
    /// Map an aria2 status string (e.g. `"active"`, `"complete"`) into a
    /// [`TaskStatus`]. Unrecognized values fall back to [`Self::Waiting`].
    pub fn from_engine(status: &str) -> Self {
        match status {
            "waiting" => TaskStatus::Waiting,
            "active" => TaskStatus::Active,
            "paused" => TaskStatus::Paused,
            "complete" => TaskStatus::Completed,
            "error" => TaskStatus::Error,
            "removed" => TaskStatus::Removed,
            _ => TaskStatus::Waiting,
        }
    }

    /// The aria2 wire-format name for this state.
    ///
    /// This is the inverse of [`Self::from_engine`] and is used when sending
    /// `tell_status` queries back to aria2 or persisting tasks to disk.
    pub fn to_str(self) -> &'static str {
        match self {
            TaskStatus::Waiting => "waiting",
            TaskStatus::Active => "active",
            TaskStatus::Paused => "paused",
            TaskStatus::Completed => "complete",
            TaskStatus::Error => "error",
            TaskStatus::Removed => "removed",
        }
    }
}

/// High-level classification of a download's source protocol.
///
/// Used by the task details view to pick a representative icon/badage and
/// the relevant aria2 status fields. Derived from an aria2 [`Status`] by
/// [`Self::from_status`]; the wire-format Status has no explicit
/// `kind` field, so the classification is best-effort:
///
/// - `Bt` — `status.bittorrent` is set or `status.info_hash` is present.
/// - `Ed2k` — the task's first file URI uses the `ed2k://` scheme (or the
///   task is the parent of an ed2k-derived download).
/// - `Metalink` — the task's first file URI uses the `metalink://` /
///   `meta4://` scheme, or the path ends in `.metalink` / `.meta4`.
/// - `Uri` — fallback for ordinary HTTP(S) downloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum TaskKind {
    Uri,
    Bt,
    Ed2k,
    Metalink,
}

impl TaskKind {
    #[allow(dead_code)]
    pub fn from_status(status: &aria2_ws::response::Status) -> Self {
        if status.bittorrent.is_some() || status.info_hash.is_some() {
            return Self::Bt;
        }
        if let Some(file) = status.files.first() {
            if let Some(uri) = file.uris.first() {
                let lower = uri.uri.to_ascii_lowercase();
                if lower.starts_with("ed2k://") {
                    return Self::Ed2k;
                }
                if lower.starts_with("metalink://") || lower.starts_with("meta4://") {
                    return Self::Metalink;
                }
            }
            let lower_path = file.path.to_ascii_lowercase();
            if lower_path.ends_with(".metalink") || lower_path.ends_with(".meta4") {
                return Self::Metalink;
            }
        }
        Self::Uri
    }
}

/// Single file within a multi-file task (BitTorrent / metalink).
#[derive(Debug, Clone)]
pub struct TaskFile {
    pub index: u64,
    pub path: String,
    pub length: u64,
    pub completed_length: u64,
    pub selected: bool,
}

/// Extended metadata fetched lazily from aria2 for the details panel.
#[derive(Debug, Clone)]
pub struct TaskDetails {
    pub bitfield: Option<String>,
    pub num_pieces: u64,
    pub piece_length: u64,
    pub files: Vec<TaskFile>,
    pub creation_date: Option<i64>,
    pub comment: Option<String>,
    pub mode: Option<String>,
}

/// Render a byte count as a human-readable string with a binary (1024-based)
/// unit suffix.
///
/// `0` formats as `"0 B"` and values up to `1023` keep the integer `B` unit.
/// Larger values use one decimal place (`"1.5 KB"`). The largest unit is
/// `TB`; values larger than that are still reported in `TB`.
pub fn format_size(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[0])
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

/// Render a transfer rate (bytes/second) as `"<size>/s"` using
/// [`format_size`] for the numeric portion.
pub fn format_speed(bytes_per_sec: u64) -> String {
    format!("{}/s", format_size(bytes_per_sec))
}

/// Render a duration in seconds as `MM:SS` or, once it crosses one hour, as
/// `HH:MM:SS`. Values are always zero-padded to two digits per segment.
pub fn format_duration(secs: u64) -> String {
    if secs >= 3600 {
        format!(
            "{:02}:{:02}:{:02}",
            secs / 3600,
            (secs % 3600) / 60,
            secs % 60
        )
    } else {
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }
}

/// Render a Unix timestamp (seconds) as the local-time `YYYY-MM-DD HH:MM:SS`
/// string used in task lists. Out-of-range timestamps render as `"1970-01-01
/// 00:00:00"` rather than panicking, since `chrono::DateTime::from_timestamp`
/// returns `None` for values outside its representable range.
pub fn format_add_time(unix_secs: i64) -> String {
    use chrono::{DateTime, Local, Utc};
    let dt: DateTime<Utc> = DateTime::from_timestamp(unix_secs, 0).unwrap_or_default();
    let local: DateTime<Local> = dt.with_timezone(&Local);
    local.format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Count completed pieces from an aria2 hex-encoded bitfield.
///
/// Returns `(done, total)` where `total` is always `num_pieces`. Returns
/// `(0, num_pieces)` when the bitfield is `None`, empty, malformed hex, or
/// shorter than expected — never panics on bad input. Bits beyond
/// `num_pieces` in the input are ignored (aria2 sometimes pads with zeroes).
pub fn completed_pieces(bitfield: Option<&str>, num_pieces: u64) -> (u64, u64) {
    let Some(bf) = bitfield else {
        return (0, num_pieces);
    };
    if bf.is_empty() || num_pieces == 0 {
        return (0, num_pieces);
    }
    let bits = match hex::decode(bf) {
        Ok(b) => b,
        Err(_) => return (0, num_pieces),
    };
    let mut done = 0u64;
    let mut total_bits = 0u64;
    for &byte in &bits {
        for i in (0..8).rev() {
            if total_bits >= num_pieces {
                break;
            }
            if (byte >> i) & 1 == 1 {
                done += 1;
            }
            total_bits += 1;
        }
        if total_bits >= num_pieces {
            break;
        }
    }
    (done, num_pieces)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_size_bytes() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1), "1 B");
        assert_eq!(format_size(1023), "1023 B");
    }

    #[test]
    fn format_size_kb_boundary() {
        assert_eq!(format_size(1024), "1.0 KB");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(1024 * 1024 - 1), "1024.0 KB");
    }

    #[test]
    fn format_size_mb_gb_tb() {
        assert_eq!(format_size(1024 * 1024), "1.0 MB");
        assert_eq!(format_size(1024u64.pow(3)), "1.0 GB");
        assert_eq!(format_size(1024u64.pow(4)), "1.0 TB");
    }

    #[test]
    fn format_size_max_bytes() {
        let s = format_size(u64::MAX);
        assert!(s.contains("TB"));
    }

    #[test]
    fn format_speed_appends_per_second() {
        assert_eq!(format_speed(0), "0 B/s");
        assert_eq!(format_speed(1024), "1.0 KB/s");
        assert_eq!(format_speed(2 * 1024 * 1024), "2.0 MB/s");
    }

    #[test]
    fn format_duration_sub_minute() {
        assert_eq!(format_duration(0), "00:00");
        assert_eq!(format_duration(59), "00:59");
    }

    #[test]
    fn format_duration_under_hour() {
        assert_eq!(format_duration(60), "01:00");
        assert_eq!(format_duration(125), "02:05");
        assert_eq!(format_duration(3599), "59:59");
    }

    #[test]
    fn format_duration_hour_or_more() {
        assert_eq!(format_duration(3600), "01:00:00");
        assert_eq!(format_duration(3661), "01:01:01");
        assert_eq!(format_duration(86_400), "24:00:00");
    }

    #[test]
    fn format_add_time_returns_prefix() {
        let s = format_add_time(1_700_000_000);
        assert!(s.len() >= 10, "expected non-empty formatted time");
        assert!(
            s.starts_with("20") || s.starts_with("19"),
            "unexpected prefix: {s}"
        );
        assert!(s.as_bytes().get(4) == Some(&b'-'));
    }

    #[test]
    fn completed_pieces_none() {
        assert_eq!(completed_pieces(None, 16), (0, 16));
    }

    #[test]
    fn completed_pieces_empty_bitfield() {
        assert_eq!(completed_pieces(Some(""), 16), (0, 16));
    }

    #[test]
    fn completed_pieces_zero_total() {
        assert_eq!(completed_pieces(Some("ffff"), 0), (0, 0));
    }

    #[test]
    fn completed_pieces_all_done() {
        assert_eq!(completed_pieces(Some("ffff"), 16), (16, 16));
    }

    #[test]
    fn completed_pieces_partial() {
        assert_eq!(completed_pieces(Some("ff00"), 16), (8, 16));
    }

    #[test]
    fn completed_pieces_short_bitfield() {
        assert_eq!(completed_pieces(Some("0f"), 16), (4, 16));
    }

    #[test]
    fn completed_pieces_invalid_hex() {
        assert_eq!(completed_pieces(Some("zzzz"), 8), (0, 8));
    }

    #[test]
    fn completed_pieces_ignores_padding() {
        assert_eq!(completed_pieces(Some("fffffff0"), 4), (4, 4));
    }

    #[test]
    fn is_download_complete_true_for_complete() {
        assert!(is_download_complete("complete", false));
        assert!(is_download_complete("complete", true));
    }

    #[test]
    fn is_download_complete_seeding_active() {
        assert!(is_download_complete("active", true));
        assert!(!is_download_complete("active", false));
    }

    #[test]
    fn is_download_complete_other_statuses() {
        assert!(!is_download_complete("waiting", true));
        assert!(!is_download_complete("paused", false));
        assert!(!is_download_complete("error", false));
        assert!(!is_download_complete("removed", false));
    }

    #[test]
    fn task_status_from_engine_known() {
        assert_eq!(TaskStatus::from_engine("waiting"), TaskStatus::Waiting);
        assert_eq!(TaskStatus::from_engine("active"), TaskStatus::Active);
        assert_eq!(TaskStatus::from_engine("paused"), TaskStatus::Paused);
        assert_eq!(TaskStatus::from_engine("complete"), TaskStatus::Completed);
        assert_eq!(TaskStatus::from_engine("error"), TaskStatus::Error);
        assert_eq!(TaskStatus::from_engine("removed"), TaskStatus::Removed);
    }

    #[test]
    fn task_status_from_engine_unknown_falls_back() {
        assert_eq!(TaskStatus::from_engine(""), TaskStatus::Waiting);
        assert_eq!(TaskStatus::from_engine("garbage"), TaskStatus::Waiting);
        assert_eq!(TaskStatus::from_engine("Active"), TaskStatus::Waiting);
    }

    #[test]
    fn task_status_to_str_round_trip() {
        for s in [
            TaskStatus::Waiting,
            TaskStatus::Active,
            TaskStatus::Paused,
            TaskStatus::Completed,
            TaskStatus::Error,
            TaskStatus::Removed,
        ] {
            assert_eq!(TaskStatus::from_engine(s.to_str()), s);
        }
    }

    fn dummy_status(uri: &str, path: &str) -> aria2_ws::response::Status {
        aria2_ws::response::Status {
            gid: "1".to_string(),
            status: aria2_ws::response::TaskStatus::Active,
            total_length: 0,
            completed_length: 0,
            upload_length: 0,
            bitfield: None,
            download_speed: 0,
            upload_speed: 0,
            info_hash: None,
            num_seeders: None,
            seeder: None,
            piece_length: 0,
            num_pieces: 0,
            connections: 0,
            error_code: None,
            error_message: None,
            followed_by: None,
            following: None,
            belongs_to: None,
            dir: String::new(),
            files: vec![aria2_ws::response::File {
                index: 0,
                path: path.to_string(),
                length: 0,
                completed_length: 0,
                selected: true,
                uris: vec![aria2_ws::response::Uri {
                    status: aria2_ws::response::UriStatus::Used,
                    uri: uri.to_string(),
                }],
            }],
            bittorrent: None,
            verified_length: None,
            verify_integrity_pending: None,
        }
    }

    #[test]
    fn task_kind_classifies_bt_ed2k_metalink_uri() {
        let s = dummy_status("https://example.com/a.zip", "/tmp/a.zip");
        assert_eq!(TaskKind::from_status(&s), TaskKind::Uri);

        let s = dummy_status("ed2k://|file|a|1|hash|/", "/tmp/a");
        assert_eq!(TaskKind::from_status(&s), TaskKind::Ed2k);

        let s = dummy_status("metalink://example.com/x.metalink", "/tmp/x.metalink");
        assert_eq!(TaskKind::from_status(&s), TaskKind::Metalink);

        let s = dummy_status("https://example.com/x.meta4", "/tmp/x.meta4");
        assert_eq!(TaskKind::from_status(&s), TaskKind::Metalink);
    }

    fn blank_task(status: TaskStatus) -> DownloadTask {
        DownloadTask {
            gid: String::new(),
            name: String::new(),
            url: String::new(),
            save_dir: PathBuf::new(),
            downloaded: 0,
            total: 0,
            speed: 0,
            upload_speed: 0,
            status,
            connections: 0,
            added_at: 0,
            info_hash: None,
            metadata_probe_size: None,
            is_seeding: false,
            metadata_only: false,
            advanced: None,
        }
    }

    #[test]
    fn download_task_progress_pct() {
        let mut t = blank_task(TaskStatus::Active);
        assert_eq!(t.progress_pct(), 0.0);
        t.total = 100;
        t.downloaded = 50;
        assert!((t.progress_pct() - 50.0).abs() < 1e-3);
        t.downloaded = 200;
        assert_eq!(t.progress_pct(), 100.0);
    }

    #[test]
    fn download_task_eta() {
        let mut t = blank_task(TaskStatus::Active);
        assert_eq!(t.eta_secs(), None);
        t.speed = 100;
        t.total = 1000;
        t.downloaded = 200;
        assert_eq!(t.eta_secs(), Some(8));
        t.downloaded = t.total;
        assert_eq!(t.eta_secs(), Some(0));
    }

    #[test]
    fn download_task_active_and_completed() {
        let mut t = blank_task(TaskStatus::Waiting);
        assert!(t.is_download_active());
        assert!(!t.is_completed());
        assert!(!t.is_download_complete());
        t.status = TaskStatus::Active;
        t.is_seeding = true;
        assert!(t.is_download_active());
        assert!(t.is_download_complete());
        assert!(!t.is_completed());
        t.status = TaskStatus::Completed;
        assert!(t.is_completed());
        assert!(!t.is_download_active());
    }

    #[test]
    fn advanced_options_apply_only_non_empty() {
        let mut opts = TaskOptions::default();
        let adv = TaskAdvancedOptions {
            out: "name.bin".to_string(),
            user_agent: "ua".to_string(),
            ..Default::default()
        };
        adv.apply(&mut opts);
        assert_eq!(opts.out.as_deref(), Some("name.bin"));
        assert_eq!(
            opts.extra_options
                .get("user-agent")
                .and_then(|v| v.as_str()),
            Some("ua"),
        );
        assert!(opts.extra_options.get("http-user").is_none());
    }

    #[test]
    fn advanced_options_apply_change_always_writes() {
        let mut opts = TaskOptions::default();
        opts.extra_options.insert(
            "user-agent".to_string(),
            serde_json::Value::String("old".to_string()),
        );
        let adv = TaskAdvancedOptions::default();
        adv.apply_change(&mut opts, &[]);
        assert_eq!(
            opts.extra_options
                .get("user-agent")
                .and_then(|v| v.as_str()),
            Some(""),
        );
    }

    #[test]
    fn advanced_options_is_empty() {
        assert!(TaskAdvancedOptions::default().is_empty());
        let a = TaskAdvancedOptions {
            out: "x".to_string(),
            ..TaskAdvancedOptions::default()
        };
        assert!(!a.is_empty());
    }

    #[test]
    fn advanced_options_apply_sets_cookie_header() {
        let mut opts = TaskOptions::default();
        let adv = TaskAdvancedOptions {
            cookie: "a=b; c=d".to_string(),
            ..Default::default()
        };
        adv.apply(&mut opts);
        assert!(opts.extra_options.get("cookie").is_none());
        assert_eq!(
            opts.header.as_deref(),
            Some(&["Cookie: a=b; c=d".to_string()][..])
        );
    }

    #[test]
    fn advanced_options_apply_empty_cookie_does_not_touch_header() {
        let mut opts = TaskOptions {
            header: Some(vec!["X-Keep: 1".to_string()]),
            ..Default::default()
        };
        let adv = TaskAdvancedOptions::default();
        adv.apply(&mut opts);
        assert!(opts.extra_options.get("cookie").is_none());
        assert_eq!(opts.header.as_deref(), Some(&["X-Keep: 1".to_string()][..]));
    }

    #[test]
    fn advanced_options_apply_rejects_control_chars_in_cookie() {
        let mut opts = TaskOptions::default();
        let adv = TaskAdvancedOptions {
            cookie: "a=b\r\nX-Inject: 1".to_string(),
            ..Default::default()
        };
        adv.apply(&mut opts);
        assert!(opts.header.is_none());
        assert!(opts.extra_options.get("cookie").is_none());
    }

    #[test]
    fn advanced_options_apply_change_sets_cookie_header() {
        let mut opts = TaskOptions::default();
        let adv = TaskAdvancedOptions {
            cookie: "session=abc".to_string(),
            ..Default::default()
        };
        adv.apply_change(&mut opts, &["X-Keep: 1".to_string()]);
        assert!(opts.extra_options.get("cookie").is_none());
        assert_eq!(
            opts.header.as_deref(),
            Some(&["X-Keep: 1".to_string(), "Cookie: session=abc".to_string()][..])
        );
    }

    #[test]
    fn advanced_options_apply_change_clears_cookie_and_preserves_other_headers() {
        let mut opts = TaskOptions::default();
        let adv = TaskAdvancedOptions::default();
        adv.apply_change(
            &mut opts,
            &[
                "Cookie: old=1".to_string(),
                "X-Keep: 1".to_string(),
                "cookie: old=2".to_string(),
            ],
        );
        assert_eq!(opts.header.as_deref(), Some(&["X-Keep: 1".to_string()][..]));
        assert!(opts.extra_options.get("cookie").is_none());
    }

    #[test]
    fn advanced_options_apply_change_empty_headers_clears_header_array() {
        let mut opts = TaskOptions::default();
        let adv = TaskAdvancedOptions::default();
        adv.apply_change(&mut opts, &[]);
        assert_eq!(opts.header.as_deref(), Some(&[][..]));
    }

    #[test]
    fn is_safe_out_accepts_plain_file_names() {
        assert!(is_safe_out("name.bin"));
        assert!(is_safe_out("a b.zip"));
        assert!(is_safe_out("中文名.zip"));
    }

    #[test]
    fn is_safe_out_rejects_paths_and_control_chars() {
        assert!(!is_safe_out(""));
        assert!(!is_safe_out("."));
        assert!(!is_safe_out(".."));
        assert!(!is_safe_out("a/b.zip"));
        assert!(!is_safe_out("a\\b.zip"));
        assert!(!is_safe_out("a\0b"));
        assert!(!is_safe_out("a\nb"));
    }

    #[test]
    fn redownload_advanced_prefers_explicit_rename() {
        let mut t = blank_task(TaskStatus::Completed);
        t.name = "server-name.zip".to_string();
        t.advanced = Some(TaskAdvancedOptions {
            out: "custom.zip".to_string(),
            user_agent: "ua".to_string(),
            ..Default::default()
        });
        let adv = t.redownload_advanced();
        assert_eq!(adv.out, "custom.zip");
        assert_eq!(adv.user_agent, "ua");
    }

    #[test]
    fn redownload_advanced_falls_back_to_last_file_name() {
        let mut t = blank_task(TaskStatus::Completed);
        t.gid = "abc123".to_string();
        t.name = "server-name.zip".to_string();
        t.url = "https://example.com/download?id=1".to_string();
        let adv = t.redownload_advanced();
        assert_eq!(adv.out, "server-name.zip");
    }

    #[test]
    fn redownload_advanced_skips_bt_and_magnet() {
        let mut t = blank_task(TaskStatus::Completed);
        t.gid = "abc123".to_string();
        t.name = "payload.bin".to_string();
        t.url = "https://example.com/payload.bin".to_string();
        t.info_hash = Some("0123456789abcdef".to_string());
        assert_eq!(t.redownload_advanced().out, "");

        let mut t = blank_task(TaskStatus::Completed);
        t.gid = "abc123".to_string();
        t.name = "payload.bin".to_string();
        t.url = "magnet:?xt=urn:btih:0123456789abcdef".to_string();
        assert_eq!(t.redownload_advanced().out, "");
    }

    #[test]
    fn redownload_advanced_rejects_placeholder_names() {
        for name in [
            "[METADATA]0123456789abcdef",
            "magnet:?xt=urn:btih:0123456789abcdef",
            "https://example.com/a.zip",
        ] {
            let mut t = blank_task(TaskStatus::Completed);
            t.gid = "abc123".to_string();
            t.name = name.to_string();
            t.url = "https://example.com/download".to_string();
            assert_eq!(t.redownload_advanced().out, "", "name: {name}");
        }
    }

    #[test]
    fn redownload_advanced_rejects_gid_placeholder() {
        let mut t = blank_task(TaskStatus::Completed);
        t.gid = "abc123".to_string();
        t.name = "abc123".to_string();
        t.url = "https://example.com/download".to_string();
        assert_eq!(t.redownload_advanced().out, "");
    }

    #[test]
    fn redownload_advanced_drops_unsafe_explicit_rename() {
        let mut t = blank_task(TaskStatus::Completed);
        t.gid = "abc123".to_string();
        t.name = "server-name.zip".to_string();
        t.url = "https://example.com/download".to_string();
        t.advanced = Some(TaskAdvancedOptions {
            out: "sub/dir.zip".to_string(),
            ..Default::default()
        });
        assert_eq!(t.redownload_advanced().out, "server-name.zip");
    }

    #[test]
    fn redownload_advanced_keeps_other_overrides() {
        let mut t = blank_task(TaskStatus::Completed);
        t.gid = "abc123".to_string();
        t.name = "server-name.zip".to_string();
        t.url = "https://example.com/download".to_string();
        t.advanced = Some(TaskAdvancedOptions {
            user_agent: "ua".to_string(),
            referer: "https://example.com/".to_string(),
            cookie: "a=b".to_string(),
            proxy_server: "http://127.0.0.1:1080".to_string(),
            ..Default::default()
        });
        let adv = t.redownload_advanced();
        assert_eq!(adv.user_agent, "ua");
        assert_eq!(adv.referer, "https://example.com/");
        assert_eq!(adv.cookie, "a=b");
        assert_eq!(adv.proxy_server, "http://127.0.0.1:1080");
        assert_eq!(adv.out, "server-name.zip");
    }
}
