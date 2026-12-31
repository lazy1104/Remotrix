use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use salvo::cors::{AllowOrigin, Cors};
use salvo::http::{HeaderValue, Method, StatusCode};
use salvo::prelude::*;
use serde::{Deserialize, Serialize};

use crate::config::{EXTENSION_API_MAX_PORT, EXTENSION_API_MIN_PORT};
use crate::core::message::Message;
use crate::engine::{CmdTx, EngineCmd};
use crate::integration::clipboard_watch::normalize_download_url;
use crate::task::TaskAdvancedOptions;

/// Shared, app-maintained counters + speeds consumed by `GET /stat`.
///
/// Mirrors aria2 `getGlobalStat`: every field is exposed as a string with
/// camelCase JSON keys. The app refreshes it on `EngineEvent::GlobalSpeed`
/// and on task status transitions.
#[derive(Debug, Clone, Default)]
pub struct GlobalStatCache {
    pub download_speed: u64,
    pub upload_speed: u64,
    pub num_active: usize,
    pub num_waiting: usize,
    pub num_stopped: usize,
    pub num_stopped_total: usize,
}

/// A download handed over by the browser extension.
///
/// Used for the dialog-mode path (`/add` when auto-submit is disabled).
#[derive(Debug, Clone, Default)]
pub struct ExternalDownload {
    pub urls: Vec<String>,
    pub referer: Option<String>,
    pub cookie: Option<String>,
    pub filename: Option<String>,
    pub user_agent: Option<String>,
    pub request_headers: Vec<(String, String)>,
    pub dir: Option<PathBuf>,
    pub out_basename: Option<String>,
}

struct Shared {
    cmd_tx: CmdTx,
    stat_cache: Arc<Mutex<GlobalStatCache>>,
    on_dialog: Option<Box<dyn Fn(ExternalDownload) + Send + Sync + 'static>>,
    extension_msg_tx: tokio::sync::mpsc::UnboundedSender<Message>,
}

#[derive(Clone, Default)]
struct RuntimeSettings {
    secret: String,
    auto_submit: bool,
    download_dir: PathBuf,
    allowed_dirs: Vec<PathBuf>,
    split: u16,
    register_remotrix: bool,
}

impl RuntimeSettings {
    fn from_settings(settings: &crate::config::Settings) -> Self {
        Self {
            secret: settings.extension.secret.clone(),
            auto_submit: settings.extension.auto_submit,
            download_dir: settings.download_dir.clone(),
            allowed_dirs: settings.extension.allowed_dirs.clone(),
            split: settings.split,
            register_remotrix: settings.url_schemes.register_remotrix,
        }
    }

    fn allowed_save_roots(&self) -> Vec<PathBuf> {
        let mut roots = Vec::with_capacity(1 + self.allowed_dirs.len());
        if !self.download_dir.as_os_str().is_empty() {
            roots.push(self.download_dir.clone());
        }
        roots.extend(self.allowed_dirs.iter().cloned());
        roots
    }
}

static RUNTIME_SETTINGS: Mutex<Option<RuntimeSettings>> = Mutex::new(None);
static SHARED: Mutex<Option<Arc<Shared>>> = Mutex::new(None);
static TASK: Mutex<Option<tokio::task::JoinHandle<()>>> = Mutex::new(None);

pub fn update_runtime_settings(settings: &crate::config::Settings) {
    *RUNTIME_SETTINGS.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(RuntimeSettings::from_settings(settings));
}

fn runtime_settings() -> RuntimeSettings {
    RUNTIME_SETTINGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddDownloadRequest {
    url: String,
    #[serde(default)]
    final_url: Option<String>,
    #[serde(default)]
    referer: Option<String>,
    #[serde(default)]
    cookie: Option<String>,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    user_agent: Option<String>,
    #[serde(default)]
    request_headers: Option<Vec<HeaderItem>>,
    #[serde(default)]
    dir: Option<String>,
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
struct HeaderItem {
    name: String,
    value: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatResponse {
    download_speed: String,
    upload_speed: String,
    num_active: String,
    num_waiting: String,
    num_stopped: String,
    num_stopped_total: String,
}

impl GlobalStatCache {
    fn to_stat_response(&self) -> StatResponse {
        StatResponse {
            download_speed: self.download_speed.to_string(),
            upload_speed: self.upload_speed.to_string(),
            num_active: self.num_active.to_string(),
            num_waiting: self.num_waiting.to_string(),
            num_stopped: self.num_stopped.to_string(),
            num_stopped_total: self.num_stopped_total.to_string(),
        }
    }
}

impl ExternalDownload {
    fn from_request(body: &AddDownloadRequest, allowed_roots: &[PathBuf]) -> Option<Self> {
        let url = normalize_download_url(&body.url)?;
        let final_url = match body.final_url.as_deref() {
            Some(raw) if !raw.trim().is_empty() => Some(normalize_download_url(raw)?),
            _ => None,
        };
        let primary = match final_url {
            Some(final_url) if final_url != url => final_url,
            _ => url,
        };
        let request_headers = body
            .request_headers
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|h| (h.name, h.value))
            .collect();
        let (dir, out_basename) = resolve_save_target(body, allowed_roots);
        Some(Self {
            urls: vec![primary],
            referer: body.referer.clone(),
            cookie: body.cookie.clone(),
            filename: body.filename.clone(),
            user_agent: body.user_agent.clone(),
            request_headers,
            dir,
            out_basename,
        })
    }
}

fn resolve_save_target(
    body: &AddDownloadRequest,
    allowed_roots: &[PathBuf],
) -> (Option<PathBuf>, Option<String>) {
    if let Some(raw) = body.dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        match resolve_save_candidate(raw, true, allowed_roots) {
            Some(resolved) => return resolved,
            None => tracing::warn!(raw, "extension save dir rejected by allow-list"),
        }
    }
    if let Some(raw) = body
        .path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match resolve_save_candidate(raw, false, allowed_roots) {
            Some(resolved) => return resolved,
            None => tracing::warn!(raw, "extension save path rejected by allow-list"),
        }
    }
    (None, None)
}

fn resolve_save_candidate(
    raw: &str,
    directory_field: bool,
    allowed_roots: &[PathBuf],
) -> Option<(Option<PathBuf>, Option<String>)> {
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return None;
    }
    let meta = std::fs::metadata(&path).ok();
    let (dir, basename) = if directory_field {
        if meta.as_ref().is_some_and(|m| m.is_file()) {
            return None;
        }
        (path, None)
    } else if meta.as_ref().is_some_and(|m| m.is_dir()) {
        (path, None)
    } else if meta.as_ref().is_some_and(|m| m.is_file()) || !raw.ends_with(['/', '\\']) {
        let name = path.file_name()?.to_str()?.to_string();
        let mut comps = Path::new(&name).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(_)), None) => {}
            _ => return None,
        }
        let parent = path.parent()?.to_path_buf();
        (parent, Some(name))
    } else {
        (path, None)
    };
    if !is_allowed_save_dir(&dir, allowed_roots) {
        return None;
    }
    Some((Some(absolute_normalized(&dir)), basename))
}

fn is_allowed_save_dir(dir: &Path, allowed_roots: &[PathBuf]) -> bool {
    if !dir.is_absolute() {
        return false;
    }
    let target = absolute_normalized(dir);
    allowed_roots
        .iter()
        .any(|root| root.is_absolute() && target.starts_with(absolute_normalized(root)))
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn absolute_normalized(path: &Path) -> PathBuf {
    let lexical = lexical_normalize(path);
    if let Ok(canonical) = std::fs::canonicalize(&lexical) {
        return canonical;
    }
    let mut existing = lexical.as_path();
    let mut tail: Vec<OsString> = Vec::new();
    while let Some(name) = existing.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            break;
        };
        if parent.as_os_str().is_empty() {
            break;
        }
        if let Ok(canonical) = std::fs::canonicalize(parent) {
            let mut out = canonical;
            for seg in tail.iter().rev() {
                out.push(seg);
            }
            return lexical_normalize(&out);
        }
        existing = parent;
    }
    lexical
}

pub fn generate_secret() -> String {
    crate::config::generate_secret()
}

pub fn spawn_server(
    cmd_tx: CmdTx,
    stat_cache: Arc<Mutex<GlobalStatCache>>,
    on_dialog: Option<Box<dyn Fn(ExternalDownload) + Send + Sync + 'static>>,
    on_ready: Option<Box<dyn Fn(bool) + Send + Sync + 'static>>,
    extension_msg_tx: tokio::sync::mpsc::UnboundedSender<Message>,
) -> Option<tokio::task::JoinHandle<()>> {
    if let Some(handle) = TASK.lock().unwrap_or_else(|e| e.into_inner()).take() {
        handle.abort();
    }
    *SHARED.lock().unwrap_or_else(|e| e.into_inner()) = None;

    let mut settings = crate::config::load();
    if !settings.extension.enabled {
        return None;
    }
    if settings.extension.secret.trim().is_empty() {
        settings.extension.secret = generate_secret();
        crate::config::save(&settings);
    }
    update_runtime_settings(&settings);
    let port = settings
        .extension
        .port
        .clamp(EXTENSION_API_MIN_PORT, EXTENSION_API_MAX_PORT);
    let shared = Arc::new(Shared {
        cmd_tx,
        stat_cache,
        on_dialog,
        extension_msg_tx,
    });
    *SHARED.lock().unwrap_or_else(|e| e.into_inner()) = Some(shared);
    let addr = format!("127.0.0.1:{port}");
    tracing::info!(%addr, "spawning extension API server");
    let handle = tokio::spawn(async move {
        let result = serve(addr).await;
        if let Some(on_ready) = on_ready {
            on_ready(result.is_ok());
        }
        if let Err(e) = result {
            tracing::error!(error = %e, "extension API server failed");
        }
    });
    *TASK.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
    None
}

async fn serve(addr: String) -> Result<(), String> {
    let acceptor = TcpListener::new(addr)
        .try_bind()
        .await
        .map_err(|e| format!("bind: {e}"))?;
    let router = Router::new()
        .push(Router::with_path("ping").get(ping))
        .push(Router::with_path("stat").get(stat))
        .push(Router::with_path("add").post(add))
        .push(Router::with_path("pause-all").post(pause_all))
        .push(Router::with_path("resume-all").post(resume_all))
        .push(Router::with_path("wake").get(wake));
    let cors = Cors::new()
        .allow_origin(AllowOrigin::dynamic(extension_origin))
        .allow_methods(vec![Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers(vec!["content-type", "authorization"])
        .allow_private_network(true)
        .into_handler();
    let service = Service::new(router).hoop(cors);
    Server::new(acceptor).serve(service).await;
    Ok(())
}

fn extension_origin(
    origin: Option<&HeaderValue>,
    _req: &Request,
    _depot: &Depot,
) -> Option<HeaderValue> {
    let origin = origin?.to_str().ok()?;
    if origin.starts_with("chrome-extension://") || origin.starts_with("moz-extension://") {
        HeaderValue::from_str(origin).ok()
    } else {
        None
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_authorized(req: &Request, secret: &str) -> bool {
    if secret.is_empty() {
        return false;
    }
    let Some(token) = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    else {
        return false;
    };
    ct_eq(token.as_bytes(), secret.as_bytes())
}

fn authorized(req: &Request) -> bool {
    is_authorized(req, &runtime_settings().secret)
}

fn deny(res: &mut Response) {
    res.status_code(StatusCode::UNAUTHORIZED);
    res.render(Json(
        serde_json::json!({ "status": "error", "error": "unauthorized" }),
    ));
}

#[handler]
async fn ping(req: &mut Request, res: &mut Response) {
    if !authorized(req) {
        deny(res);
        return;
    }
    let settings = runtime_settings();
    res.render(Json(serde_json::json!({
        "status": "ok",
        "product": "remotrix",
        "version": env!("CARGO_PKG_VERSION"),
        "remotrixProtocol": settings.register_remotrix,
    })));
}

#[handler]
async fn wake(req: &mut Request, res: &mut Response) {
    if !authorized(req) {
        deny(res);
        return;
    }
    let Some(shared) = SHARED.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        res.status_code(StatusCode::INTERNAL_SERVER_ERROR);
        return;
    };
    let _ = shared.extension_msg_tx.send(Message::ShowRequested);
    res.render(Json(serde_json::json!({ "status": "ok" })));
}

#[handler]
async fn stat(req: &mut Request, res: &mut Response) {
    if !authorized(req) {
        deny(res);
        return;
    }
    let Some(shared) = SHARED.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        res.status_code(StatusCode::INTERNAL_SERVER_ERROR);
        return;
    };
    let cache = shared.stat_cache.lock().unwrap_or_else(|e| e.into_inner());
    res.render(Json(cache.to_stat_response()));
}

#[handler]
async fn pause_all(req: &mut Request, res: &mut Response) {
    if !authorized(req) {
        deny(res);
        return;
    }
    if let Some(shared) = SHARED.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        let _ = shared.cmd_tx.send(EngineCmd::PauseAll);
    }
    res.render(Json(serde_json::json!({ "status": "ok" })));
}

#[handler]
async fn resume_all(req: &mut Request, res: &mut Response) {
    if !authorized(req) {
        deny(res);
        return;
    }
    if let Some(shared) = SHARED.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        let _ = shared.cmd_tx.send(EngineCmd::ResumeAll);
    }
    res.render(Json(serde_json::json!({ "status": "ok" })));
}

#[handler]
async fn add(req: &mut Request, res: &mut Response) {
    if !authorized(req) {
        deny(res);
        return;
    }
    let body = match req.parse_body::<AddDownloadRequest>().await {
        Ok(b) => b,
        Err(_) => {
            res.status_code(StatusCode::BAD_REQUEST);
            res.render(Json(serde_json::json!({
                "action": "error",
                "message": "invalid JSON body",
            })));
            return;
        }
    };
    if body.url.trim().is_empty() {
        res.status_code(StatusCode::BAD_REQUEST);
        res.render(Json(serde_json::json!({
            "action": "error",
            "message": "missing url",
        })));
        return;
    }
    let settings = runtime_settings();
    let allowed_roots = settings.allowed_save_roots();
    let Some(external) = ExternalDownload::from_request(&body, &allowed_roots) else {
        res.status_code(StatusCode::BAD_REQUEST);
        res.render(Json(serde_json::json!({
            "action": "error",
            "message": "unsupported URL scheme",
        })));
        return;
    };
    if !settings.auto_submit {
        if let Some(shared) = SHARED.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            if let Some(on_dialog) = shared.on_dialog.as_ref() {
                on_dialog(external);
                res.render(Json(serde_json::json!({ "action": "prompt" })));
                return;
            }
        }
    }

    let out = external
        .filename
        .clone()
        .or_else(|| external.out_basename.clone())
        .unwrap_or_default();
    let advanced = TaskAdvancedOptions {
        out,
        user_agent: external.user_agent.clone().unwrap_or_default(),
        referer: external.referer.clone().unwrap_or_default(),
        cookie: external.cookie.clone().unwrap_or_default(),
        ..Default::default()
    };
    let save_dir = external
        .dir
        .clone()
        .unwrap_or_else(|| settings.download_dir.clone());
    let request_headers = external.request_headers.clone();
    if let Some(shared) = SHARED.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        let _ = shared.cmd_tx.send(EngineCmd::AddExternalDownload {
            urls: external.urls,
            save_dir,
            split: settings.split,
            advanced,
            headers: request_headers,
            bt_metadata_only: false,
        });
    }
    res.render(Json(serde_json::json!({
        "action": "added",
        "received": {
            "dir": external.dir.is_some(),
            "filename": external.filename.is_some(),
            "referer": external.referer.is_some(),
            "cookie": external.cookie.is_some(),
            "userAgent": external.user_agent.is_some(),
            "requestHeaders": external.request_headers.len(),
        }
    })));
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn request_with_auth(secret: &str) -> Request {
        let mut req = Request::default();
        if !secret.is_empty() {
            let value = HeaderValue::from_str(&format!("Bearer {secret}")).unwrap();
            req.headers_mut().insert("authorization", value);
        }
        req
    }

    #[test]
    fn deserialize_add_request_camel_case() {
        let json = r#"{
            "url": "http://example.com/a.zip",
            "finalUrl": "http://cdn.example.com/a.zip",
            "referer": "http://example.com/",
            "cookie": "a=b",
            "filename": "a.zip",
            "userAgent": "Mozilla/5.0",
            "requestHeaders": [{"name": "X-Foo", "value": "bar"}]
        }"#;
        let body: AddDownloadRequest = serde_json::from_str(json).unwrap();
        assert_eq!(body.url, "http://example.com/a.zip");
        assert_eq!(
            body.final_url.as_deref(),
            Some("http://cdn.example.com/a.zip")
        );
        assert_eq!(body.user_agent.as_deref(), Some("Mozilla/5.0"));
        let headers = body.request_headers.unwrap();
        assert_eq!(headers.len(), 1);
        assert_eq!(headers[0].name, "X-Foo");
    }

    #[test]
    fn auth_rejects_when_secret_unconfigured() {
        assert!(!is_authorized(&request_with_auth(""), ""));
        assert!(!is_authorized(&request_with_auth("anything"), ""));
    }

    #[test]
    fn auth_checks_bearer() {
        assert!(!is_authorized(&request_with_auth(""), "s3cret"));
        assert!(is_authorized(&request_with_auth("s3cret"), "s3cret"));
        assert!(!is_authorized(&request_with_auth("wrong"), "s3cret"));
        assert!(!is_authorized(&request_with_auth(""), "s3cret"));
    }

    #[test]
    fn auth_rejects_malformed_header_and_compares_constant_time() {
        let mut req = Request::default();
        req.headers_mut()
            .insert("authorization", HeaderValue::from_static("Basic s3cret"));
        assert!(!is_authorized(&req, "s3cret"));
        assert!(ct_eq(b"same", b"same"));
        assert!(!ct_eq(b"same", b"diff"));
        assert!(!ct_eq(b"short", b"longer"));
    }

    #[test]
    fn external_from_request_uses_final_url_as_single_url() {
        let json = r#"{"url":"http://a.com/f","finalUrl":"http://cdn.a.com/f"}"#;
        let body: AddDownloadRequest = serde_json::from_str(json).unwrap();
        let ext = ExternalDownload::from_request(&body, &[]).unwrap();
        assert_eq!(ext.urls.len(), 1);
        assert_eq!(ext.urls[0], "http://cdn.a.com/f");
    }

    #[test]
    fn external_from_request_falls_back_to_url() {
        let json = r#"{"url":"http://a.com/f"}"#;
        let body: AddDownloadRequest = serde_json::from_str(json).unwrap();
        let ext = ExternalDownload::from_request(&body, &[]).unwrap();
        assert_eq!(ext.urls, vec!["http://a.com/f".to_string()]);
    }

    #[test]
    fn external_from_request_decodes_thunder_url() {
        let json = r#"{"url":"thunder://QUFodHRwOi8vZXhhbXBsZS5jb20vZi56aXBaWg=="}"#;
        let body: AddDownloadRequest = serde_json::from_str(json).unwrap();
        let ext = ExternalDownload::from_request(&body, &[]).unwrap();
        assert_eq!(ext.urls, vec!["http://example.com/f.zip".to_string()]);
    }

    #[test]
    fn external_from_request_rejects_invalid_thunder() {
        let body: AddDownloadRequest = serde_json::from_str(r#"{"url":"thunder://xxxx"}"#).unwrap();
        assert!(ExternalDownload::from_request(&body, &[]).is_none());
    }

    #[test]
    fn external_from_request_picks_dir_as_directory() {
        let root = tempdir().unwrap();
        let allowed = std::fs::canonicalize(root.path()).unwrap();
        let body: AddDownloadRequest = serde_json::from_str(&format!(
            r#"{{"url":"http://a.com/f","dir":"{}"}}"#,
            root.path().display()
        ))
        .unwrap();
        let ext = ExternalDownload::from_request(&body, std::slice::from_ref(&allowed)).unwrap();
        assert_eq!(ext.dir.as_deref(), Some(allowed.as_path()));
        assert_eq!(ext.out_basename, None);
    }

    #[test]
    fn external_from_request_picks_path_when_dir_missing() {
        let root = tempdir().unwrap();
        let allowed = std::fs::canonicalize(root.path()).unwrap();
        let file = root.path().join("x.bin");
        std::fs::write(&file, b"x").unwrap();
        let body: AddDownloadRequest = serde_json::from_str(&format!(
            r#"{{"url":"http://a.com/f","path":"{}"}}"#,
            file.display()
        ))
        .unwrap();
        let ext = ExternalDownload::from_request(&body, std::slice::from_ref(&allowed)).unwrap();
        assert_eq!(ext.dir.as_deref(), Some(allowed.as_path()));
        assert_eq!(ext.out_basename.as_deref(), Some("x.bin"));
    }

    #[test]
    fn external_from_request_treats_nonexistent_path_without_slash_as_file() {
        let root = tempdir().unwrap();
        let allowed = std::fs::canonicalize(root.path()).unwrap();
        let target = root.path().join("new.bin");
        let body: AddDownloadRequest = serde_json::from_str(&format!(
            r#"{{"url":"http://a.com/f","path":"{}"}}"#,
            target.display()
        ))
        .unwrap();
        let ext = ExternalDownload::from_request(&body, std::slice::from_ref(&allowed)).unwrap();
        assert_eq!(ext.dir.as_deref(), Some(allowed.as_path()));
        assert_eq!(ext.out_basename.as_deref(), Some("new.bin"));
    }

    #[test]
    fn external_from_request_treats_trailing_slash_path_as_directory() {
        let root = tempdir().unwrap();
        let allowed = std::fs::canonicalize(root.path()).unwrap();
        let target = format!("{}/future/", root.path().display());
        let body: AddDownloadRequest = serde_json::from_str(&format!(
            r#"{{"url":"http://a.com/f","path":"{}"}}"#,
            target.replace('\\', "\\\\")
        ))
        .unwrap();
        let ext = ExternalDownload::from_request(&body, std::slice::from_ref(&allowed)).unwrap();
        assert_eq!(ext.dir.as_deref(), Some(allowed.join("future").as_path()));
        assert_eq!(ext.out_basename, None);
    }

    #[test]
    fn external_from_request_rejects_relative_path() {
        let json = r#"{"url":"http://a.com/f","dir":"relative/x"}"#;
        let body: AddDownloadRequest = serde_json::from_str(json).unwrap();
        let ext = ExternalDownload::from_request(&body, &[std::env::temp_dir()]).unwrap();
        assert!(ext.dir.is_none());
        assert!(ext.out_basename.is_none());
    }

    #[test]
    fn external_from_request_rejects_path_outside_allow_list() {
        let allowed_root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let body: AddDownloadRequest = serde_json::from_str(&format!(
            r#"{{"url":"http://a.com/f","dir":"{}"}}"#,
            outside.path().display()
        ))
        .unwrap();
        let ext =
            ExternalDownload::from_request(&body, &[allowed_root.path().to_path_buf()]).unwrap();
        assert!(ext.dir.is_none());
        assert!(ext.out_basename.is_none());
    }

    #[test]
    fn external_from_request_rejects_parent_traversal_escape() {
        let root = tempdir().unwrap();
        let escape = root.path().join("..").join("escape");
        let body: AddDownloadRequest = serde_json::from_str(&format!(
            r#"{{"url":"http://a.com/f","dir":"{}"}}"#,
            escape.display()
        ))
        .unwrap();
        let ext = ExternalDownload::from_request(&body, &[root.path().to_path_buf()]).unwrap();
        assert!(ext.dir.is_none());
    }

    #[test]
    fn external_from_request_dir_preferred_over_path() {
        let root = tempdir().unwrap();
        let allowed = std::fs::canonicalize(root.path()).unwrap();
        let dir = root.path().join("subdir");
        std::fs::create_dir_all(&dir).unwrap();
        let file = root.path().join("y.bin");
        std::fs::write(&file, b"y").unwrap();
        let body: AddDownloadRequest = serde_json::from_str(&format!(
            r#"{{"url":"http://a.com/f","dir":"{}","path":"{}"}}"#,
            dir.display(),
            file.display()
        ))
        .unwrap();
        let ext = ExternalDownload::from_request(&body, std::slice::from_ref(&allowed)).unwrap();
        assert_eq!(
            ext.dir.as_deref(),
            Some(std::fs::canonicalize(&dir).unwrap().as_path())
        );
        assert_eq!(ext.out_basename, None);
    }

    #[test]
    fn normalize_download_url_handles_schemes() {
        assert_eq!(
            normalize_download_url("https://example.com/f").as_deref(),
            Some("https://example.com/f")
        );
        assert_eq!(
            normalize_download_url("magnet:?xt=urn:btih:abc").as_deref(),
            Some("magnet:?xt=urn:btih:abc")
        );
        assert_eq!(
            normalize_download_url("ed2k://|file|a|1|").as_deref(),
            Some("ed2k://|file|a|1|")
        );
        assert_eq!(
            normalize_download_url("thunder://QUFodHRwOi8vZXhhbXBsZS5jb20vZi56aXBaWg==").as_deref(),
            Some("http://example.com/f.zip")
        );
        assert!(normalize_download_url("thunder://xxxx").is_none());
        assert!(normalize_download_url("ftp://example.com/f").is_none());
        assert!(normalize_download_url("file:///etc/passwd").is_none());
        assert!(normalize_download_url("gopher://example.com").is_none());
        assert!(normalize_download_url("data:text/plain;base64,xx").is_none());
    }

    #[test]
    fn deserialize_add_request_accepts_dir_and_path() {
        let json = r#"{
            "url": "http://example.com/a.zip",
            "dir": "/home/u/Pictures",
            "path": "/home/u/Downloads/a.zip",
            "referer": "http://example.com/"
        }"#;
        let body: AddDownloadRequest = serde_json::from_str(json).unwrap();
        assert_eq!(body.dir.as_deref(), Some("/home/u/Pictures"));
        assert_eq!(body.path.as_deref(), Some("/home/u/Downloads/a.zip"));
        assert_eq!(body.referer.as_deref(), Some("http://example.com/"));
    }

    #[test]
    fn stat_serializes_to_camel_case_strings() {
        let resp = StatResponse {
            download_speed: "1024".into(),
            upload_speed: "512".into(),
            num_active: "2".into(),
            num_waiting: "3".into(),
            num_stopped: "4".into(),
            num_stopped_total: "9".into(),
        };
        let v: serde_json::Value = serde_json::to_value(resp).unwrap();
        assert_eq!(v["downloadSpeed"], "1024");
        assert_eq!(v["uploadSpeed"], "512");
        assert_eq!(v["numActive"], "2");
        assert_eq!(v["numWaiting"], "3");
        assert_eq!(v["numStopped"], "4");
        assert_eq!(v["numStoppedTotal"], "9");
    }

    #[test]
    fn add_response_shapes() {
        let added = serde_json::json!({ "action": "added" });
        assert_eq!(added["action"], "added");
        let paused = serde_json::json!({ "status": "ok" });
        assert_eq!(paused["status"], "ok");
    }

    #[test]
    fn add_response_received_map_reflects_fields() {
        let root = tempdir().unwrap();
        let allowed = std::fs::canonicalize(root.path()).unwrap();
        let json = format!(
            r#"{{
                "url":"http://a.com/f",
                "dir":"{}",
                "referer":"http://a.com/",
                "userAgent":"Mozilla/5.0",
                "requestHeaders":[{{"name":"X-Foo","value":"bar"}}]
            }}"#,
            root.path().display()
        );
        let body: AddDownloadRequest = serde_json::from_str(&json).unwrap();
        let ext = ExternalDownload::from_request(&body, std::slice::from_ref(&allowed)).unwrap();
        let resp = serde_json::json!({
            "action": "added",
            "received": {
                "dir": ext.dir.is_some(),
                "filename": ext.filename.is_some(),
                "referer": ext.referer.is_some(),
                "cookie": ext.cookie.is_some(),
                "userAgent": ext.user_agent.is_some(),
                "requestHeaders": ext.request_headers.len(),
            }
        });
        assert_eq!(resp["action"], "added");
        assert_eq!(resp["received"]["dir"], true);
        assert_eq!(resp["received"]["referer"], true);
        assert_eq!(resp["received"]["userAgent"], true);
        assert_eq!(resp["received"]["requestHeaders"], 1);
        assert_eq!(resp["received"]["cookie"], false);
        assert_eq!(resp["received"]["filename"], false);
    }

    #[test]
    fn runtime_allowed_roots_include_download_dir_and_extra_dirs() {
        let mut settings = crate::config::Settings::default();
        let download = tempdir().unwrap();
        let extra = tempdir().unwrap();
        settings.download_dir = download.path().to_path_buf();
        settings.extension.allowed_dirs = vec![extra.path().to_path_buf()];
        let roots = RuntimeSettings::from_settings(&settings).allowed_save_roots();
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[0], settings.download_dir);
        assert_eq!(roots[1], extra.path());
    }
}
