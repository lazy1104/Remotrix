//! Self-contained BitTorrent tracker + seeder fixture for the e2e tests.
//!
//! `BtSeeder` generates a small deterministic `media_pack/` tree and
//! `.torrent` in a temp dir (nothing from the ignored `testdata/` folder
//! is required), serves an in-process HTTP tracker on a free local port,
//! and spawns an `aria2-next` seeder pointing at the generated torrent:
//!
//! ```text
//! --state-dir=<temp>
//! --listen-port=<seeder_port>
//! --bt-tracker=http://127.0.0.1:<tracker_port>/announce
//! --seed-ratio=0.0
//! --enable-dht=false
//! --bt-enable-lpd=false
//! --enable-peer-exchange=false
//! --check-integrity=true
//! media_pack.torrent
//! ```
//!
//! The tracker omits the requesting peer from its compact peer list: with
//! both peers on 127.0.0.1, returning the caller to itself makes
//! libtorrent stick to the self-connection and never dial the seeder.
//! `BtSeeder::start` blocks until the seeder reaches 100% (verification
//! done, now seeding). [`magnet_for_torrent`] computes the v1 info hash
//! from the same torrent for the metadata-only magnet test.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{ConnectInfo, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use sha1::{Digest, Sha1};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, Mutex};

const PIECE_LENGTH: usize = 16 * 1024;
const FIXTURE_NAME: &str = "media_pack";
const FIXTURE_FILES: &[(&str, usize)] = &[
    ("cover.jpg", 4096),
    ("docs/guide.pdf", 3072),
    ("episodes/ep01/ep01.mkv", 20480),
    ("episodes/ep01/subs/ep01.en.srt", 256),
    ("readme.txt", 200),
    ("extras/notes.txt", 128),
];

type PeerMap = HashMap<Vec<u8>, HashSet<(String, u16)>>;

#[derive(Clone, Default)]
struct TrackerState {
    peers: Arc<Mutex<PeerMap>>,
}

fn percent_decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                if let (Some(hi), Some(lo)) = (hi, lo) {
                    out.push(((hi << 4) | lo) as u8);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

fn query_param(query: &str, name: &str) -> Option<Vec<u8>> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (key == name).then(|| percent_decode(value))
    })
}

async fn tracker_announce(
    State(state): State<TrackerState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    RawQuery(query): RawQuery,
) -> Response {
    let Some(query) = query else {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .body(Body::from("missing query"))
            .unwrap();
    };
    let Some(info_hash) = query_param(&query, "info_hash") else {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .body(Body::from("missing info_hash"))
            .unwrap();
    };
    let Some(port) = query_param(&query, "port")
        .and_then(|raw| String::from_utf8(raw).ok())
        .and_then(|raw| raw.parse::<u16>().ok())
    else {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .body(Body::from("bad port"))
            .unwrap();
    };
    let event = query_param(&query, "event").unwrap_or_default();
    let peer_ip = addr.ip().to_string();
    let me = (peer_ip, port);
    let others: Vec<(String, u16)> = {
        let mut map = state.peers.lock().await;
        let peers = map.entry(info_hash).or_default();
        if event == b"stopped" {
            peers.remove(&me);
        } else {
            peers.insert(me.clone());
        }
        let mut others: Vec<(String, u16)> =
            peers.iter().filter(|peer| **peer != me).cloned().collect();
        others.sort();
        others
    };
    let mut compact = Vec::with_capacity(others.len() * 6);
    for (ip, port) in others {
        if let Ok(ip) = ip.parse::<Ipv4Addr>() {
            compact.extend_from_slice(&ip.octets());
            compact.extend_from_slice(&port.to_be_bytes());
        }
    }
    let mut body = format!("d8:intervali2e5:peers{}:", compact.len()).into_bytes();
    body.extend_from_slice(&compact);
    body.push(b'e');
    Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", "text/plain")
        .body(Body::from(body))
        .unwrap()
}

struct TrackerHandle {
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl TrackerHandle {
    async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
        }
    }
}

impl Drop for TrackerHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// Fixture seeder for the BT e2e tests.
#[allow(dead_code)]
pub struct BtSeeder {
    pub tracker_port: u16,
    pub seeder_port: u16,
    pub announce_url: String,
    pub torrent_path: PathBuf,
    seeder: Child,
    tracker: TrackerHandle,
    _state_dir: tempfile::TempDir,
    _fixture: tempfile::TempDir,
}

fn fixture_bytes(seed: u32, len: usize) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9e37_79b9).wrapping_add(1);
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        out.push((state & 0xff) as u8);
    }
    out
}

fn bencode_int(out: &mut Vec<u8>, value: i64) {
    out.push(b'i');
    out.extend_from_slice(value.to_string().as_bytes());
    out.push(b'e');
}

fn bencode_bytes(out: &mut Vec<u8>, value: &[u8]) {
    out.extend_from_slice(value.len().to_string().as_bytes());
    out.push(b':');
    out.extend_from_slice(value);
}

fn write_bt_fixture(root: &Path, announce_url: &str) -> Result<PathBuf, String> {
    let pack_dir = root.join(FIXTURE_NAME);
    let mut files: Vec<(Vec<Vec<u8>>, Vec<u8>)> = Vec::new();
    for (index, (rel, len)) in FIXTURE_FILES.iter().enumerate() {
        let data = fixture_bytes(index as u32 + 1, *len);
        let path = pack_dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create fixture dir {}: {e}", parent.display()))?;
        }
        std::fs::write(&path, &data)
            .map_err(|e| format!("write fixture {}: {e}", path.display()))?;
        let segments = rel
            .split('/')
            .map(|segment| segment.as_bytes().to_vec())
            .collect();
        files.push((segments, data));
    }

    let mut all = Vec::new();
    for (_, data) in &files {
        all.extend_from_slice(data);
    }
    let mut pieces = Vec::new();
    for chunk in all.chunks(PIECE_LENGTH) {
        let mut hasher = Sha1::new();
        hasher.update(chunk);
        pieces.extend_from_slice(&hasher.finalize());
    }

    let mut info = vec![b'd'];
    bencode_bytes(&mut info, b"files");
    info.push(b'l');
    for (segments, data) in &files {
        info.push(b'd');
        bencode_bytes(&mut info, b"length");
        bencode_int(&mut info, data.len() as i64);
        bencode_bytes(&mut info, b"path");
        info.push(b'l');
        for segment in segments {
            bencode_bytes(&mut info, segment);
        }
        info.push(b'e');
        info.push(b'e');
    }
    info.push(b'e');
    bencode_bytes(&mut info, b"name");
    bencode_bytes(&mut info, FIXTURE_NAME.as_bytes());
    bencode_bytes(&mut info, b"piece length");
    bencode_int(&mut info, PIECE_LENGTH as i64);
    bencode_bytes(&mut info, b"pieces");
    bencode_bytes(&mut info, &pieces);
    info.push(b'e');

    let mut torrent = vec![b'd'];
    bencode_bytes(&mut torrent, b"announce");
    bencode_bytes(&mut torrent, announce_url.as_bytes());
    bencode_bytes(&mut torrent, b"announce-list");
    torrent.push(b'l');
    torrent.push(b'l');
    bencode_bytes(&mut torrent, announce_url.as_bytes());
    torrent.push(b'e');
    torrent.push(b'e');
    bencode_bytes(&mut torrent, b"comment");
    bencode_bytes(&mut torrent, b"Remotrix generated test fixture");
    bencode_bytes(&mut torrent, b"created by");
    bencode_bytes(&mut torrent, b"remotrix-e2e");
    bencode_bytes(&mut torrent, b"creation date");
    bencode_int(&mut torrent, 1_785_641_721);
    bencode_bytes(&mut torrent, b"info");
    torrent.extend_from_slice(&info);
    torrent.push(b'e');

    let torrent_path = root.join("media_pack.torrent");
    std::fs::write(&torrent_path, &torrent)
        .map_err(|e| format!("write {}: {e}", torrent_path.display()))?;
    Ok(torrent_path)
}

impl BtSeeder {
    /// Start a local tracker and seed the generated `media_pack` torrent.
    pub async fn start(aria2_bin: &Path) -> Result<Self, String> {
        let tracker_listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| format!("bind tracker: {e}"))?;
        let tracker_port = tracker_listener
            .local_addr()
            .map_err(|e| format!("tracker local_addr: {e}"))?
            .port();
        let announce_url = format!("http://127.0.0.1:{tracker_port}/announce");

        let fixture = tempfile::tempdir().map_err(|e| format!("fixture dir: {e}"))?;
        let torrent_path = write_bt_fixture(fixture.path(), &announce_url)?;

        let app = Router::new()
            .route("/announce", get(tracker_announce))
            .with_state(TrackerState::default());
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let tracker_task = tokio::spawn(async move {
            let _ = axum::serve(
                tracker_listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
        });
        let tracker = TrackerHandle {
            shutdown: Some(shutdown_tx),
            task: Some(tracker_task),
        };

        let seeder_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("bind seeder port: {e}"))?;
        let seeder_port = seeder_listener
            .local_addr()
            .map_err(|e| format!("seeder local_addr: {e}"))?
            .port();
        drop(seeder_listener);

        let state_dir = tempfile::tempdir().map_err(|e| format!("seeder state dir: {e}"))?;

        let mut seeder = Command::new(aria2_bin)
            .arg(format!("--state-dir={}", state_dir.path().display()))
            .arg(format!("--listen-port={seeder_port}"))
            .arg(format!("--bt-tracker={announce_url}"))
            .arg("--seed-ratio=0.0")
            .arg("--enable-dht=false")
            .arg("--bt-enable-lpd=false")
            .arg("--enable-peer-exchange=false")
            .arg("--check-integrity=true")
            .arg("--console-log-level=info")
            .arg("--summary-interval=1")
            .arg("--log=-")
            .arg("--log-level=info")
            .arg("media_pack.torrent")
            .current_dir(fixture.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("spawn aria2 seeder: {e}"))?;

        let stdout = seeder
            .stdout
            .take()
            .ok_or_else(|| "seeder stdout unavailable".to_string())?;
        let stderr = seeder.stderr.take();
        let mut reader = BufReader::new(stdout).lines();
        let mut err_reader: Option<tokio::io::Lines<BufReader<tokio::process::ChildStderr>>> =
            stderr.map(|e| BufReader::new(e).lines());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let mut ready = false;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                let _ = seeder.start_kill();
                return Err("seeder did not reach SEED state in time".into());
            }
            tokio::select! {
                _ = tokio::time::sleep(remaining) => {
                    let _ = seeder.start_kill();
                    return Err("seeder did not reach SEED state in time".into());
                }
                line = reader.next_line() => {
                    match line {
                        Ok(Some(text)) => {
                            eprintln!("seeder: {text}");
                            tracing::debug!(seeder = %text);
                            if text.contains("SEED(") || text.contains("(100%)") {
                                ready = true;
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(e) => return Err(format!("seeder stdout read: {e}")),
                    }
                }
                line = async {
                    if let Some(r) = err_reader.as_mut() {
                        r.next_line().await
                    } else {
                        Ok(None)
                    }
                } => {
                    if let Ok(Some(text)) = line {
                        eprintln!("seeder-err: {text}");
                    }
                }
            }
        }
        if !ready {
            let _ = seeder.start_kill();
            return Err("seeder exited before reaching SEED state".into());
        }

        tokio::spawn(async move {
            let mut reader = reader;
            while let Ok(Some(_)) = reader.next_line().await {}
        });

        Ok(Self {
            tracker_port,
            seeder_port,
            announce_url,
            torrent_path,
            seeder,
            tracker,
            _state_dir: state_dir,
            _fixture: fixture,
        })
    }

    pub fn torrent_path(&self) -> &Path {
        &self.torrent_path
    }

    pub async fn shutdown(mut self) {
        let _ = self.seeder.start_kill();
        let _ = self.seeder.wait().await;
        self.tracker.shutdown().await;
    }
}

/// Compute the BitTorrent v1 info hash (SHA1 of the raw bencoded
/// `info` dict) for a `.torrent` file and return a magnet URI pointing
/// at the given tracker.
pub fn magnet_for_torrent(torrent_path: &Path, tracker_url: &str) -> Result<String, String> {
    let bytes = std::fs::read(torrent_path).map_err(|e| format!("read torrent: {e}"))?;
    if bytes.first() != Some(&b'd') {
        return Err("torrent root is not a bencoded dict".into());
    }
    const KEY: &[u8] = b"4:info";
    let info_start = bytes
        .windows(KEY.len())
        .position(|w| w == KEY)
        .ok_or_else(|| "info dict not found in torrent".to_string())?
        + KEY.len();
    if bytes.get(info_start) != Some(&b'd') {
        return Err("info value is not a dictionary".into());
    }
    let mut depth: i32 = 0;
    let mut i = info_start;
    while i < bytes.len() {
        match bytes[i] {
            b'd' | b'l' => {
                depth += 1;
                i += 1;
            }
            b'e' => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    break;
                }
            }
            b'i' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'e' {
                    i += 1;
                }
                if i >= bytes.len() {
                    return Err("unterminated integer in info dict".into());
                }
                i += 1;
            }
            b'0'..=b'9' => {
                let len_start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let len: usize = std::str::from_utf8(&bytes[len_start..i])
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| "bad byte-string length in info dict".to_string())?;
                if bytes.get(i) != Some(&b':') {
                    return Err("missing ':' after byte-string length".into());
                }
                i += 1 + len;
                if i > bytes.len() {
                    return Err("byte string runs past end of torrent".into());
                }
            }
            _ => return Err("unexpected byte in info dict".into()),
        }
    }
    if depth != 0 {
        return Err("info dict not closed".into());
    }
    let info_bytes = &bytes[info_start..i];
    let mut hasher = Sha1::new();
    hasher.update(info_bytes);
    let info_hash = hex::encode(hasher.finalize());
    Ok(format!("magnet:?xt=urn:btih:{info_hash}&tr={tracker_url}"))
}
