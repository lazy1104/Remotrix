//! Upstream aria2-next ↔ `aria2-ws` contract tests.
//!
//! These tests do not spawn a real engine. A tiny in-process WebSocket
//! server speaks aria2's JSON-RPC protocol and feeds representative
//! aria2-next 3.x payloads through the real `aria2_ws::Client` code path,
//! catching strict-deserialization drift before a live e2e run fails.
//! The option allow-list is pinned to the aria2-next version exercised by
//! CI (`docs/08-testing.md`) and must be updated deliberately when
//! `Settings::to_aria2_task_options()` adds or removes a key.

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

const TEST_TOKEN: &str = "contract-secret";
const TEST_TOKEN_PARAM: &str = "token:contract-secret";

type MockResult = Result<(), String>;

fn http_active_status() -> Value {
    json!({
        "gid": "http-gid",
        "status": "active",
        "totalLength": "1048576",
        "completedLength": "4096",
        "uploadLength": "0",
        "downloadSpeed": "2048",
        "uploadSpeed": "0",
        "connections": "1",
        "dir": "/tmp/remotrix-contract",
        "files": [{
            "index": "1",
            "path": "/tmp/remotrix-contract/archive.bin",
            "length": "1048576",
            "completedLength": "4096",
            "selected": "true",
            "uris": [{
                "uri": "https://example.test/archive.bin",
                "status": "used"
            }],
            "priority": "normal"
        }]
    })
}

fn bt_complete_status() -> Value {
    json!({
        "gid": "bt-gid",
        "status": "complete",
        "totalLength": "12878524",
        "completedLength": "12878524",
        "uploadLength": "0",
        "bitfield": "ffffffffffffffffffffffffffffffff",
        "downloadSpeed": "0",
        "uploadSpeed": "0",
        "infoHash": "1bf3fc3bd55910ef76f1c214f036623a483fc3ec",
        "numSeeders": "1",
        "seeder": "true",
        "pieceLength": "16384",
        "numPieces": "787",
        "connections": "2",
        "dir": "/tmp/remotrix-contract",
        "files": [{
            "index": "1",
            "path": "/tmp/remotrix-contract/media_pack/cover.jpg",
            "length": "51200",
            "completedLength": "51200",
            "selected": "true",
            "uris": []
        }],
        "bittorrent": {
            "announceList": [
                ["http://127.0.0.1:6969/announce"],
                ["udp://tracker.example:6969/announce", "wss://tracker.example/ws"]
            ],
            "comment": "Remotrix contract fixture",
            "creationDate": 1785641721,
            "mode": "multi",
            "webSeeds": [],
            "magnetLink": "magnet:?xt=urn:btih:1bf3fc3bd55910ef76f1c214f036623a483fc3ec",
            "infoHashV1": "1bf3fc3bd55910ef76f1c214f036623a483fc3ec",
            "infoHashV2": "",
            "state": "stopped",
            "fileSelectionState": "normal",
            "privateTorrent": "false",
            "numPeers": "0"
        }
    })
}

fn rpc_result(method: &str, params: &[Value]) -> Result<Value, (i32, &'static str)> {
    if params.first().and_then(Value::as_str) != Some(TEST_TOKEN_PARAM) {
        return Err((1, "Unauthorized"));
    }
    match method {
        "aria2.getVersion" => Ok(json!({
            "version": "3.1.5",
            "product": "aria2-next",
            "rpcVersion": "1.1.0",
            "enabledFeatures": ["BitTorrent", "GZip", "HTTPS", "Message Digest", "Metalink"],
            "mediaFeatures": ["request-contexts", "stable-track-ids"],
            "downloadFeatures": ["filename-hints", "filename-resolution"]
        })),
        "aria2.tellStatus" => match params.get(1).and_then(Value::as_str) {
            Some("http-gid") => Ok(http_active_status()),
            Some("bt-gid") => Ok(bt_complete_status()),
            _ => Err((1, "GID#gid not found")),
        },
        "aria2.tellActive" => Ok(json!([http_active_status(), bt_complete_status()])),
        "aria2.tellWaiting" | "aria2.tellStopped" => Ok(json!([])),
        "aria2.getGlobalStat" => Ok(json!({
            "downloadSpeed": "2048",
            "uploadSpeed": "0",
            "numActive": "2",
            "numWaiting": "0",
            "numStopped": "4",
            "numStoppedTotal": "4"
        })),
        "aria2.shutdown" => Ok(json!("OK")),
        _ => Err((1, "unknown method")),
    }
}

async fn spawn_mock_aria2() -> Result<(String, tokio::task::JoinHandle<MockResult>), String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("bind mock aria2: {e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("local_addr: {e}"))?;
    let handle = tokio::spawn(async move {
        let (stream, _) = listener
            .accept()
            .await
            .map_err(|e| format!("accept websocket: {e}"))?;
        let mut ws = accept_async(stream)
            .await
            .map_err(|e| format!("websocket handshake: {e}"))?;
        while let Some(message) = ws.next().await {
            let Ok(message) = message else {
                break;
            };
            let Message::Text(text) = message else {
                continue;
            };
            let request: Value =
                serde_json::from_str(text.as_str()).map_err(|e| format!("request json: {e}"))?;
            let id = request.get("id").cloned().unwrap_or(Value::Null);
            let method = request
                .get("method")
                .and_then(Value::as_str)
                .ok_or_else(|| "request missing method".to_string())?;
            let params = request
                .get("params")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let response = match rpc_result(method, params) {
                Ok(result) => json!({"id": id, "jsonrpc": "2.0", "result": result}),
                Err((code, message)) => json!({
                    "id": id,
                    "jsonrpc": "2.0",
                    "error": {"code": code, "message": message}
                }),
            };
            ws.send(Message::Text(response.to_string().into()))
                .await
                .map_err(|e| format!("websocket write: {e}"))?;
            if method == "aria2.tellStatus"
                && params.get(1).and_then(Value::as_str) == Some("bt-gid")
            {
                let notification = json!({
                    "jsonrpc": "2.0",
                    "method": "aria2.onDownloadComplete",
                    "params": [{"gid": "bt-gid"}]
                });
                ws.send(Message::Text(notification.to_string().into()))
                    .await
                    .map_err(|e| format!("websocket notification: {e}"))?;
            }
        }
        Ok(())
    });
    Ok((format!("ws://{addr}/jsonrpc"), handle))
}

#[tokio::test]
async fn mock_websocket_roundtrip_tolerates_aria2_next_payloads() -> Result<(), String> {
    let (url, server) = spawn_mock_aria2().await?;
    let client = aria2_ws::Client::connect(&url, Some(TEST_TOKEN))
        .await
        .map_err(|e| format!("connect mock aria2: {e}"))?;
    let mut notifications = client.subscribe_notifications();

    let version = client
        .get_version()
        .await
        .map_err(|e| format!("getVersion: {e}"))?;
    assert_eq!(version.version, "3.1.5");
    assert!(version.enabled_features.iter().any(|f| f == "BitTorrent"));

    let http = client
        .tell_status("http-gid")
        .await
        .map_err(|e| format!("tellStatus HTTP: {e}"))?;
    assert_eq!(http.gid, "http-gid");
    assert_eq!(http.status, aria2_ws::response::TaskStatus::Active);
    assert_eq!(http.total_length, 1_048_576);
    assert_eq!(http.completed_length, 4096);
    assert_eq!(http.download_speed, 2048);
    assert_eq!(http.connections, 1);
    assert_eq!(http.piece_length, 0);
    assert_eq!(http.num_pieces, 0);
    assert!(http.bittorrent.is_none());
    assert_eq!(http.files.len(), 1);
    assert_eq!(http.files[0].index, 1);
    assert_eq!(http.files[0].completed_length, 4096);

    let bt = client
        .tell_status("bt-gid")
        .await
        .map_err(|e| format!("tellStatus BT: {e}"))?;
    assert_eq!(bt.gid, "bt-gid");
    assert_eq!(bt.status, aria2_ws::response::TaskStatus::Complete);
    assert_eq!(
        bt.info_hash.as_deref(),
        Some("1bf3fc3bd55910ef76f1c214f036623a483fc3ec")
    );
    assert_eq!(bt.seeder, Some(true));
    assert_eq!(bt.piece_length, 16_384);
    assert_eq!(bt.num_pieces, 787);
    let torrent = bt.bittorrent.as_ref().expect("bittorrent status");
    assert_eq!(
        torrent.announce_list,
        vec![
            vec!["http://127.0.0.1:6969/announce".to_string()],
            vec![
                "udp://tracker.example:6969/announce".to_string(),
                "wss://tracker.example/ws".to_string()
            ]
        ]
    );
    assert_eq!(
        torrent.comment.as_deref(),
        Some("Remotrix contract fixture")
    );
    assert_eq!(
        torrent.creation_date.map(|d| d.timestamp()),
        Some(1_785_641_721)
    );
    assert_eq!(
        torrent.mode,
        Some(aria2_ws::response::BitTorrentFileMode::Multi)
    );

    let active = client
        .tell_active()
        .await
        .map_err(|e| format!("tellActive: {e}"))?;
    assert_eq!(active.len(), 2);
    assert_eq!(active[0].gid, "http-gid");
    assert_eq!(active[1].gid, "bt-gid");

    let waiting = client
        .tell_waiting(-1, 1000)
        .await
        .map_err(|e| format!("tellWaiting: {e}"))?;
    assert!(waiting.is_empty());
    let stopped = client
        .tell_stopped(-1, 1000)
        .await
        .map_err(|e| format!("tellStopped: {e}"))?;
    assert!(stopped.is_empty());

    let stat = client
        .get_global_stat()
        .await
        .map_err(|e| format!("getGlobalStat: {e}"))?;
    assert_eq!(stat.download_speed, 2048);
    assert_eq!(stat.num_active, 2);
    assert_eq!(stat.num_stopped, 4);

    let notification = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match notifications.recv().await {
                Ok(aria2_ws::Notification::Aria2 { gid, event }) => return Some((gid, event)),
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
            }
        }
    })
    .await
    .map_err(|_| "timed out waiting for mock notification".to_string())?
    .ok_or_else(|| "notification channel closed".to_string())?;
    assert_eq!(notification.0, "bt-gid");
    assert_eq!(notification.1, aria2_ws::Event::Complete);

    client
        .shutdown()
        .await
        .map_err(|e| format!("shutdown: {e}"))?;
    drop(client);
    tokio::time::timeout(Duration::from_secs(3), server)
        .await
        .map_err(|_| "mock server did not stop".to_string())?
        .map_err(|e| format!("mock server join: {e}"))??;
    Ok(())
}

/// Pinned to `aria2-next 3.1.5` (the version installed by CI). Adding a key
/// to `Settings::to_aria2_task_options()` requires updating this list and
/// verifying the new key is accepted by the pinned engine.
const ARIA2_TASK_OPTION_ALLOWLIST: &[&str] = &[
    "all-proxy",
    "allow-overwrite",
    "auto-file-renaming",
    "bt-enable-lpd",
    "bt-require-crypto",
    "bt-tracker",
    "check-integrity",
    "connect-timeout",
    "continue",
    "disk-cache",
    "enable-dht",
    "enable-peer-exchange",
    "file-allocation",
    "follow-metalink",
    "lowest-speed-limit",
    "max-concurrent-downloads",
    "max-connection-per-server",
    "max-download-limit",
    "max-overall-download-limit",
    "max-overall-upload-limit",
    "max-tries",
    "max-upload-limit",
    "min-split-size",
    "retry-wait",
    "seed-ratio",
    "seed-time",
    "split",
    "timeout",
    "user-agent",
];

#[test]
fn to_aria2_task_options_keys_match_pinned_allowlist() {
    let mut settings = remotrix::config::Settings::default();
    settings.aria2.bt_tracker = "udp://tracker.example:80/announce".to_string();
    settings.aria2.seed_time = 1;

    let options = settings.to_aria2_task_options();
    let value = serde_json::to_value(options).expect("serialize TaskOptions");
    let Value::Object(map) = value else {
        panic!("TaskOptions must serialize to a JSON object");
    };
    let mut keys: Vec<String> = map.keys().cloned().collect();
    keys.sort();
    let expected: Vec<String> = ARIA2_TASK_OPTION_ALLOWLIST
        .iter()
        .map(|key| (*key).to_string())
        .collect();
    assert_eq!(
        keys, expected,
        "to_aria2_task_options() keys drifted from the pinned aria2-next allow-list"
    );
}
