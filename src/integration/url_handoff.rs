use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::clipboard_watch::{normalize_download_url, percent_decode};

const HANDOFF_DIR_NAME: &str = "url-handoff";
const MAX_HANDOFF_FILE_BYTES: u64 = 64 * 1024;
static HANDOFF_SEQ: AtomicU64 = AtomicU64::new(0);

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.get(..prefix.len())
        .filter(|p| p.eq_ignore_ascii_case(prefix))
        .map(|_| &s[prefix.len()..])
}

/// Parse one OS-delivered argument into normalized download URLs.
pub fn parse_os_arg(raw: &str) -> Vec<String> {
    let arg = raw.trim();
    if arg.is_empty() {
        return Vec::new();
    }
    if let Some(rest) = strip_prefix_ci(arg, "remotrix://") {
        return parse_remotrix_open(rest);
    }
    if strip_prefix_ci(arg, "magnet:").is_some()
        || strip_prefix_ci(arg, "ed2k://").is_some()
        || strip_prefix_ci(arg, "thunder://").is_some()
    {
        return normalize_download_url(arg).into_iter().collect();
    }
    Vec::new()
}

fn parse_remotrix_open(rest: &str) -> Vec<String> {
    let (route, query) = match rest.split_once('?') {
        Some((route, query)) => (route, Some(query)),
        None => (rest, None),
    };
    if !route.trim_end_matches('/').eq_ignore_ascii_case("open") {
        return Vec::new();
    }
    let Some(query) = query else {
        return Vec::new();
    };
    let query = query.split('#').next().unwrap_or(query);
    let mut urls = Vec::new();
    for part in query.split('&') {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        if !key.eq_ignore_ascii_case("url") {
            continue;
        }
        let decoded = percent_decode(value);
        if let Some(url) = normalize_download_url(&decoded) {
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
    }
    urls
}

/// Extract actionable download URLs from a process argument list (argv[1..]).
pub fn collect_os_urls(args: impl IntoIterator<Item = OsString>) -> Vec<String> {
    let mut urls = Vec::new();
    for arg in args {
        let Some(arg) = arg.to_str() else {
            continue;
        };
        for url in parse_os_arg(arg) {
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
    }
    urls
}

fn handoff_dir() -> Option<PathBuf> {
    crate::config::app_data_dir().map(|d| d.join(HANDOFF_DIR_NAME))
}

fn write_queue_entry(dir: &Path, url: &str) -> std::io::Result<()> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = HANDOFF_SEQ.fetch_add(1, Ordering::Relaxed);
    let name = format!("{nanos:020}-{}-{seq:08}.url", std::process::id());
    let tmp = dir.join(format!(".{name}.tmp"));
    let final_path = dir.join(name);
    std::fs::write(&tmp, url.as_bytes())?;
    match std::fs::rename(&tmp, &final_path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn queue_urls_in(dir: &Path, urls: &[String]) -> std::io::Result<usize> {
    if urls.is_empty() {
        return Ok(0);
    }
    std::fs::create_dir_all(dir)?;
    let mut queued = 0;
    for url in urls {
        match write_queue_entry(dir, url) {
            Ok(()) => queued += 1,
            Err(e) => {
                tracing::warn!(error = %e, dir = %dir.display(), "failed to write URL handoff");
            }
        }
    }
    Ok(queued)
}

fn pending_files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e == "url")
        })
        .collect();
    files.sort();
    files
}

fn take_pending_urls_in(dir: &Path) -> Vec<String> {
    let mut urls = Vec::new();
    for path in pending_files_in(dir) {
        let too_large = std::fs::metadata(&path)
            .map(|m| m.len() > MAX_HANDOFF_FILE_BYTES)
            .unwrap_or(true);
        if !too_large {
            if let Ok(content) = std::fs::read_to_string(&path) {
                if let Some(url) = normalize_download_url(&content) {
                    if !urls.contains(&url) {
                        urls.push(url);
                    }
                } else {
                    tracing::warn!(path = %path.display(), "ignoring invalid URL handoff payload");
                }
            }
        }
        let _ = std::fs::remove_file(&path);
    }
    urls
}

/// Persist this process's OS-delivered URLs so the primary instance can consume
/// them after being woken (or so our own startup init can consume them).
pub fn queue_urls(urls: &[String]) -> usize {
    let Some(dir) = handoff_dir() else {
        return 0;
    };
    queue_urls_in(&dir, urls).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "failed to queue URL handoff");
        0
    })
}

/// Consume and remove all currently pending handoff payloads.
pub fn take_pending_urls() -> Vec<String> {
    handoff_dir()
        .map(|dir| take_pending_urls_in(&dir))
        .unwrap_or_default()
}

pub fn has_pending_urls() -> bool {
    handoff_dir()
        .map(|dir| !pending_files_in(&dir).is_empty())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parses_direct_schemes() {
        assert_eq!(
            parse_os_arg("magnet:?xt=urn:btih:abc"),
            vec!["magnet:?xt=urn:btih:abc".to_string()]
        );
        assert_eq!(
            parse_os_arg("ed2k://|file|a|1|"),
            vec!["ed2k://|file|a|1|".to_string()]
        );
        assert_eq!(
            parse_os_arg("thunder://QUFodHRwOi8vZXhhbXBsZS5jb20vZi56aXBaWg=="),
            vec!["http://example.com/f.zip".to_string()]
        );
    }

    #[test]
    fn rejects_invalid_or_unrelated_arguments() {
        assert!(parse_os_arg("thunder://xxxx").is_empty());
        assert!(parse_os_arg("http://example.com/f.zip").is_empty());
        assert!(parse_os_arg("file:///etc/passwd").is_empty());
        assert!(parse_os_arg("--some-flag").is_empty());
        assert!(parse_os_arg("remotrix://other?url=http%3A%2F%2Fa.com%2Ff").is_empty());
        assert!(parse_os_arg("remotrix://open").is_empty());
    }

    #[test]
    fn decodes_remotrix_open_query() {
        assert_eq!(
            parse_os_arg("remotrix://open?url=https%3A%2F%2Fexample.com%2Fa%20b.zip"),
            vec!["https://example.com/a b.zip".to_string()]
        );
        assert_eq!(
            parse_os_arg("remotrix://open?url=magnet%3A%3Fxt%3Durn%3Abtih%3Aabc"),
            vec!["magnet:?xt=urn:btih:abc".to_string()]
        );
        assert_eq!(
            parse_os_arg("REMOTRIX://OPEN/?foo=1&url=thunder%3A%2F%2FQUFodHRwOi8vZXhhbXBsZS5jb20vZi56aXBaWg%3D%3D"),
            vec!["http://example.com/f.zip".to_string()]
        );
    }

    #[test]
    fn collects_unique_urls_from_argv() {
        let args = vec![
            OsString::from("--flag"),
            OsString::from("magnet:?xt=urn:btih:abc"),
            OsString::from("ed2k://|file|a|1|"),
            OsString::from("magnet:?xt=urn:btih:abc"),
        ];
        assert_eq!(
            collect_os_urls(args),
            vec![
                "magnet:?xt=urn:btih:abc".to_string(),
                "ed2k://|file|a|1|".to_string()
            ]
        );
    }

    #[test]
    fn queues_and_consumes_in_order_dropping_invalid_files() {
        let dir = tempdir().unwrap();
        let urls = vec![
            "magnet:?xt=urn:btih:abc".to_string(),
            "https://example.com/f.zip".to_string(),
        ];
        assert_eq!(queue_urls_in(dir.path(), &urls).unwrap(), 2);
        std::fs::write(dir.path().join("99999999999999999999-0-0.url"), "bad://x").unwrap();
        std::fs::write(dir.path().join("ignored.tmp"), "magnet:?xt=urn:btih:zzz").unwrap();
        assert!(has_pending_urls_in(dir.path()));
        assert_eq!(take_pending_urls_in(dir.path()), urls);
        assert!(!has_pending_urls_in(dir.path()));
        assert!(take_pending_urls_in(dir.path()).is_empty());
    }

    fn has_pending_urls_in(dir: &Path) -> bool {
        !pending_files_in(dir).is_empty()
    }

    #[test]
    fn queue_without_urls_is_noop() {
        let dir = tempdir().unwrap();
        let nested = dir.path().join("missing");
        assert_eq!(queue_urls_in(&nested, &[]).unwrap(), 0);
        assert!(!nested.exists());
    }
}
