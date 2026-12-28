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

pub(crate) mod capabilities;
pub mod ed2k;
pub mod install;
pub(super) use ed2k::*;
pub(super) use install::*;
pub(crate) mod commands;
pub(crate) mod ops;
pub(crate) mod progress;
pub(crate) mod runtime;
pub(crate) mod session;
pub(crate) mod sidecar;

pub(crate) use capabilities::*;
pub(crate) use commands::*;
pub(crate) use ops::*;
pub(crate) use progress::*;
pub(crate) use runtime::*;
pub(crate) use session::*;
pub(crate) use sidecar::*;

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
    fn active_speeds_sum_and_global_speed_dedupes() {
        assert_eq!(crate::engine::runtime::sum_speeds([].into_iter()), (0, 0));
        assert_eq!(
            crate::engine::runtime::sum_speeds([(10, 2), (30, 5)].into_iter()),
            (40, 7)
        );
        let mut last = None;
        assert_eq!(
            crate::engine::runtime::changed_global_speed(&mut last, (40, 7)),
            Some((40, 7))
        );
        assert_eq!(
            crate::engine::runtime::changed_global_speed(&mut last, (40, 7)),
            None
        );
        assert_eq!(
            crate::engine::runtime::changed_global_speed(&mut last, (0, 0)),
            Some((0, 0))
        );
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
    fn cookie_from_get_option_joins_all_cookie_entries() {
        let value = value_with_header(vec![
            serde_json::Value::String("Cookie: first=1".to_string()),
            serde_json::Value::String("X-Foo: bar".to_string()),
            serde_json::Value::String("Cookie: second=2".to_string()),
        ]);
        assert_eq!(cookie_from_get_option(&value), "first=1; second=2");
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
