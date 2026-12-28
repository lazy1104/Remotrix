use super::*;

/// Map an aria2-ws task-status enum to the lowercase string used on
/// the wire and persisted in our database.
pub(crate) fn status_to_string(status: &aria2_ws::response::TaskStatus) -> &'static str {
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

pub(crate) fn percent_decode_path_segment(s: &str) -> String {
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

pub(crate) fn hex_val(b: u8) -> u8 {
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
/// - For `bt_metadata_only` magnet downloads: aria2-next < 3 uses the
///   legacy `bt-metadata-only` + `bt-save-metadata`; 3.x retired both and
///   uses `pause-metadata=true` instead so content downloads stay paused
///   after metadata is resolved.
pub(crate) fn apply_bt_url_options(
    opts: &mut TaskOptions,
    url: &str,
    bt_metadata_only: bool,
    capabilities: &EngineCapabilities,
) {
    if is_torrent_url(url) {
        opts.extra_options
            .insert("follow-torrent".to_string(), "false".into());
    }
    if bt_metadata_only && is_magnet_url(url) {
        if capabilities.supports_legacy_bt_metadata_only() {
            opts.extra_options
                .insert("bt-metadata-only".to_string(), "true".into());
            opts.extra_options
                .insert("bt-save-metadata".to_string(), "true".into());
        } else {
            opts.extra_options
                .insert("pause-metadata".to_string(), "true".into());
        }
    }
}

/// Collect the local filesystem paths aria2 will write (or already wrote)
/// for the task in `s`, used by file deletion and missing-file detection.
///
/// aria2 reports a per-file `path` (filled in once the file is created /
/// resolved); for downloads still buffering we fall back to `dir + basename`
/// of the first source URI when no path is yet known. Entries with neither
/// a path nor a usable URI basename are skipped.
pub(crate) fn collect_file_paths(s: &aria2_ws::response::Status) -> Vec<String> {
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
pub(crate) fn name_from_status(s: &aria2_ws::response::Status) -> String {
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

pub(crate) async fn emit_added(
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
pub(crate) struct ProgressSignature {
    pub(crate) name: String,
    pub(crate) downloaded: u64,
    pub(crate) total: u64,
    pub(crate) speed: u64,
    pub(crate) upload_speed: u64,
    pub(crate) status: &'static str,
    pub(crate) connections: u64,
    pub(crate) info_hash: Option<String>,
    pub(crate) is_seeding: bool,
    pub(crate) error_code: Option<String>,
    pub(crate) error_message: Option<String>,
}

impl ProgressSignature {
    pub(crate) fn from_status(s: &aria2_ws::response::Status) -> Self {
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

pub(crate) fn should_emit_progress(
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

pub(crate) async fn emit_progress(event_tx: &EventTx, s: &aria2_ws::response::Status) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn options_with_magnet(caps: &EngineCapabilities) -> TaskOptions {
        let mut opts = TaskOptions::default();
        apply_bt_url_options(
            &mut opts,
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567",
            true,
            caps,
        );
        opts
    }

    #[test]
    fn bt_metadata_uses_legacy_options_before_v3() {
        let caps = EngineCapabilities::new(
            Some("2.8.3".to_string()),
            ["BitTorrent"].into_iter().map(str::to_string),
        );
        let opts = options_with_magnet(&caps);
        assert!(opts.extra_options.contains_key("bt-metadata-only"));
        assert!(opts.extra_options.contains_key("bt-save-metadata"));
        assert!(!opts.extra_options.contains_key("pause-metadata"));
    }

    #[test]
    fn bt_metadata_uses_pause_metadata_on_v3() {
        let caps = EngineCapabilities::new(
            Some("3.1.5".to_string()),
            ["BitTorrent"].into_iter().map(str::to_string),
        );
        let opts = options_with_magnet(&caps);
        assert!(!opts.extra_options.contains_key("bt-metadata-only"));
        assert!(!opts.extra_options.contains_key("bt-save-metadata"));
        assert_eq!(
            opts.extra_options.get("pause-metadata"),
            Some(&serde_json::Value::String("true".to_string()))
        );
    }
}
