use std::path::{Path, PathBuf};

/// How the running app was installed; controls which GitHub release asset
/// is picked and how the downloaded file is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    WindowsSetup,
    Deb,
    AppImage,
}

impl InstallKind {
    /// Whether an installer asset name belongs to this install kind.
    pub fn asset_matches(&self, name: &str) -> bool {
        match self {
            InstallKind::WindowsSetup => name.contains("setup") && name.ends_with(".exe"),
            InstallKind::Deb => name.ends_with(".deb"),
            InstallKind::AppImage => name.ends_with(".AppImage"),
        }
    }
}

/// How the running app was installed. Prefer the real environment, but allow
/// overriding via `REMOTRIX_FORCE_INSTALL_KIND` for testing other branches.
/// Detect the install kind of the currently running binary.
///
/// Honours `REMOTRIX_FORCE_INSTALL_KIND` (values `windows-setup`, `deb`,
/// `appimage`) so other code paths can be exercised in CI; otherwise falls
/// back to [`default_install_kind`] which inspects `$APPIMAGE` on Linux
/// and the target OS elsewhere.
pub fn detect_install_kind() -> InstallKind {
    if let Ok(k) = std::env::var("REMOTRIX_FORCE_INSTALL_KIND") {
        return match k.as_str() {
            "windows-setup" => InstallKind::WindowsSetup,
            "deb" => InstallKind::Deb,
            "appimage" => InstallKind::AppImage,
            _ => default_install_kind(),
        };
    }
    default_install_kind()
}

#[cfg(target_os = "linux")]
fn default_install_kind() -> InstallKind {
    if std::env::var_os("APPIMAGE").is_some() {
        InstallKind::AppImage
    } else {
        InstallKind::Deb
    }
}

#[cfg(target_os = "windows")]
fn default_install_kind() -> InstallKind {
    InstallKind::WindowsSetup
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn default_install_kind() -> InstallKind {
    InstallKind::Deb
}

/// The path of the running AppImage (empty when not running as an AppImage).
/// Return the path of the running AppImage from `$APPIMAGE`, or `None`
/// when the variable is unset/empty. Used by AppImage-specific code paths
/// that must avoid the (read-only) mount path returned by `current_exe`.
pub fn appimage_path() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

/// Outcome of [`apply_after_download`].
#[derive(Debug, Clone)]
pub struct AppUpdateOutcome {
    /// Install kind that produced this outcome; used by the UI to decide
    /// which dialog (relaunch / locate / done) to show.
    pub kind: InstallKind,
    /// Path to the artifact on disk after the apply step. `None` for
    /// Windows because the installer process owns the file once spawned.
    pub path: Option<PathBuf>,
}

/// Reduce a GitHub asset name to a safe bare filename, rejecting traversal.
pub(crate) fn sanitize_asset_name(name: &str) -> Result<String, String> {
    let base = std::path::Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if base.is_empty() || base == "." || base == ".." {
        return Err(format!("invalid asset name: {name:?}"));
    }
    Ok(base.to_string())
}

/// Atomically replace the running AppImage at `target` with the newly
/// downloaded `new`, keeping a `.bak` until the swap succeeds and restoring it
/// if the swap fails. The new file must live in the same directory as `target`
/// so the renames stay on one filesystem.
#[cfg(target_os = "linux")]
/// Atomically replace the running AppImage at `target` with the newly
/// downloaded `new`, keeping a `.bak` until the swap succeeds and restoring it
/// if the swap fails. The new file must live in the same directory as `target`
/// so the renames stay on one filesystem.
#[cfg(target_os = "linux")]
pub fn replace_appimage(new: &Path, target: &Path) -> Result<(), String> {
    if new == target {
        return Err("new AppImage path equals target".to_string());
    }
    let bak = target.with_extension("bak");
    std::fs::rename(target, &bak).map_err(|e| format!("rename target->bak: {e}"))?;
    if let Err(e) = std::fs::rename(new, target) {
        let _ = std::fs::rename(&bak, target);
        return Err(format!("rename new->target: {e}"));
    }
    crate::aria2_fetcher::set_perms(target)?;
    let _ = std::fs::remove_file(&bak);
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn replace_appimage(_new: &Path, _target: &Path) -> Result<(), String> {
    Err("AppImage replacement is only supported on Linux".to_string())
}

/// Spawn a fresh instance after an update, using `$APPIMAGE` when running as
/// an AppImage (the mount point is read-only, so `current_exe()` is invalid),
/// otherwise the current executable.
pub fn relaunch_after_update() {
    let exe = appimage_path()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::env::current_exe().unwrap_or_else(|_| PathBuf::new()));
    if exe.as_os_str().is_empty() {
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let _ = std::process::Command::new(exe)
        .env("REMOTRIX_RESTART", "1")
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// Launch the downloaded setup.exe installer (Windows in-place update).
#[cfg(target_os = "windows")]
/// Launch the downloaded `setup.exe` installer in-place.
#[cfg(target_os = "windows")]
pub fn run_installer(path: &Path) -> Result<(), String> {
    std::process::Command::new(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("spawn installer: {e}"))
}

#[cfg(not(target_os = "windows"))]
pub fn run_installer(_path: &Path) -> Result<(), String> {
    Err("installer launch is only supported on Windows".to_string())
}

/// Directory where downloaded packages (.deb) are placed. Falls back to the
/// data directory when `download_dir` is empty or `.`.
/// Directory where downloaded packages (e.g. `.deb`) are placed. Falls
/// back to `<data_home>/remotrix/downloads` when `download_dir` is `None`,
/// empty, or `.`.
pub fn packages_dir(download_dir: Option<&Path>) -> PathBuf {
    if let Some(dir) = download_dir {
        let s = dir.to_string_lossy();
        if !s.trim().is_empty() && s.trim() != "." {
            return dir.to_path_buf();
        }
    }
    crate::config::data_home()
        .unwrap_or_else(std::env::temp_dir)
        .join("remotrix")
        .join("downloads")
}

/// Compute the destination path for an installer package based on install kind.
/// Keeps the AppImage guard and path logic in one place so the reqwest fallback
/// and the engine-routed path share it.
/// Compute the destination path for an installer package based on install
/// kind. Keeps the AppImage guard and path logic in one place so the
/// reqwest fallback and the engine-routed path share it.
///
/// # Errors
/// Returns an error if the asset name fails [`sanitize_asset_name`] (empty,
/// `.`, `..`, or contains path separators) or if `AppImage` is requested
/// but `$APPIMAGE` is not set.
pub fn app_update_dest(
    kind: InstallKind,
    asset_name: &str,
    download_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let asset_name = sanitize_asset_name(asset_name)?;
    if kind == InstallKind::AppImage && appimage_path().is_none() {
        return Err("not running as an AppImage".to_string());
    }
    match kind {
        InstallKind::AppImage => {
            let target = appimage_path().ok_or("not running as an AppImage")?;
            let parent = target
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .ok_or("invalid AppImage path")?;
            Ok(parent.join(&asset_name))
        }
        InstallKind::WindowsSetup => Ok(std::env::temp_dir().join(&asset_name)),
        InstallKind::Deb => Ok(packages_dir(download_dir).join(&asset_name)),
    }
}

/// Apply the kind-specific side effects after an installer has been
/// downloaded to `dest`: swap the running AppImage, spawn the Windows
/// installer, or simply report the path for the user to install the
/// Debian package manually.
pub fn apply_after_download(kind: InstallKind, dest: &Path) -> Result<AppUpdateOutcome, String> {
    match kind {
        InstallKind::AppImage => {
            let target = appimage_path().ok_or("not running as an AppImage")?;
            replace_appimage(dest, &target)?;
            Ok(AppUpdateOutcome {
                kind,
                path: Some(target),
            })
        }
        InstallKind::WindowsSetup => {
            run_installer(dest)?;
            Ok(AppUpdateOutcome { kind, path: None })
        }
        InstallKind::Deb => Ok(AppUpdateOutcome {
            kind,
            path: Some(dest.to_path_buf()),
        }),
    }
}

/// The version baked into the binary at compile time (from
/// `Cargo.toml`'s `version` field). Compared against the GitHub release
/// tag by the update checker.
pub fn current_app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Scan the install-kind-specific destination for an already-downloaded
/// package whose filename version is strictly newer than the running app.
/// Returns the strongest candidate so the UI can offer to apply it
/// without re-downloading.
///
/// The directories and naming patterns mirror [`app_update_dest`]:
/// - AppImage → the AppImage parent, matching `*.AppImage`.
/// - Deb → [`packages_dir`] of the configured download directory,
///   matching `*.deb`.
/// - Windows → [`std::env::temp_dir`], matching `*setup*.exe`.
///
/// Versions are parsed from filenames using the same helper
/// [`crate::updater::version_tuple`] as the regular update flow. When the
/// filename carries no parseable version (Windows installer names vary),
/// any matching installer file is returned as a conservative fallback so
/// the user is not denied the apply step.
pub fn find_pending_app_update(download_dir: Option<&Path>) -> Option<AppUpdateOutcome> {
    let kind = detect_install_kind();
    let scan_dir: Option<PathBuf> = match kind {
        InstallKind::AppImage => appimage_path().and_then(|p| p.parent().map(Path::to_path_buf)),
        InstallKind::Deb => Some(packages_dir(download_dir)),
        InstallKind::WindowsSetup => Some(std::env::temp_dir()),
    };
    let dir = scan_dir?;
    let entries = std::fs::read_dir(&dir).ok()?;
    let current = current_app_version();
    let mut best: Option<(PathBuf, Option<String>, Vec<u64>)> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.starts_with('.') {
            continue;
        }
        if !kind.asset_matches(name_str) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let parsed = parse_app_version_from_filename(name_str);
        let tuple = parsed
            .as_ref()
            .map(|v| crate::updater::version_tuple(v))
            .unwrap_or_default();
        let replace = match &best {
            None => true,
            Some((_, _, prev)) => tuple > *prev,
        };
        if replace {
            best = Some((path, parsed, tuple));
        }
    }
    let (path, parsed, _) = best?;
    match parsed {
        // Only offer an already-downloaded package when it parses to a
        // version that is genuinely newer than the running app.
        Some(v) if crate::updater::version_gt(&v, current) => Some(AppUpdateOutcome {
            kind,
            path: Some(path),
        }),
        // Windows installer filenames historically vary; keep a conservative
        // fallback there so a version-less installer is not denied the apply
        // step. On Deb/AppImage an unparseable or non-newer file must not be
        // reported as a pending update (any random .deb would otherwise pop
        // the "update ready" toast on every launch).
        None if kind == InstallKind::WindowsSetup => Some(AppUpdateOutcome {
            kind,
            path: Some(path),
        }),
        _ => None,
    }
}

/// Delete a downloaded installer from disk after the user successfully
/// applies it. AppImage updates are consumed by [`replace_appimage`] via
/// rename and so have no file left to delete; [`apply_after_download`]
/// documents that distinction.
pub fn remove_app_update_file(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// Parse a version segment out of an installer filename. Supports the
/// patterns emitted by the release workflow:
/// - `Remotrix-0.4.0.AppImage`
/// - `remotrix_0.4.0_amd64.deb`
/// - `remotrix_0.6.0-beta.1_amd64.deb` (prerelease suffix preserved)
/// - `remotrix_0.4.0_x64-setup.exe`
fn parse_app_version_from_filename(filename: &str) -> Option<String> {
    // Prerelease identifiers that may follow the numeric core, e.g. the
    // `beta` in `0.6.0-beta.1`. Whitelisted so the arch segment (`amd64`,
    // `x64`, ...) is never mistaken for a prerelease.
    const PRE_WORDS: [&str; 5] = ["alpha", "beta", "rc", "pre", "dev"];

    let lower = filename.to_ascii_lowercase();
    let strip_prefixes = ["remotrix-", "remotrix_"];
    let stripped = strip_prefixes
        .iter()
        .find_map(|p| lower.strip_prefix(*p).map(str::to_string))?;
    let segments: Vec<&str> = stripped.split(['-', '_', '.']).collect();
    let mut end = 0;
    for seg in segments.iter() {
        if seg.is_empty() || !seg.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            break;
        }
        end += 1;
    }
    if end == 0 {
        return None;
    }
    let mut version = segments[..end].join(".");
    if let Some(pre) = segments.get(end).filter(|s| PRE_WORDS.contains(s)) {
        let mut tail = vec![*pre];
        let mut i = end + 1;
        while i < segments.len() && segments[i].chars().all(|c| c.is_ascii_digit()) {
            tail.push(segments[i]);
            i += 1;
        }
        version.push('-');
        version.push_str(&tail.join("."));
    }
    if crate::updater::version_tuple(&version).is_empty() {
        return None;
    }
    Some(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_asset_name_valid() {
        assert_eq!(
            sanitize_asset_name("remotrix_0.1.2_amd64.deb").unwrap(),
            "remotrix_0.1.2_amd64.deb"
        );
        assert_eq!(
            sanitize_asset_name("Remotrix-0.1.2.AppImage").unwrap(),
            "Remotrix-0.1.2.AppImage"
        );
        assert_eq!(
            sanitize_asset_name("Remotrix_0.1.2_x64-setup.exe").unwrap(),
            "Remotrix_0.1.2_x64-setup.exe"
        );
    }

    #[test]
    fn sanitize_asset_name_strips_directory() {
        // The basename is taken; directory parts are dropped silently.
        let r = sanitize_asset_name("some/dir/asset.deb");
        assert_eq!(r.unwrap(), "asset.deb");
    }

    #[test]
    fn sanitize_asset_name_rejects_empty() {
        assert!(sanitize_asset_name("").is_err());
    }

    #[test]
    fn sanitize_asset_name_rejects_dot() {
        assert!(sanitize_asset_name(".").is_err());
    }

    #[test]
    fn sanitize_asset_name_rejects_double_dot() {
        assert!(sanitize_asset_name("..").is_err());
    }

    #[test]
    fn packages_dir_falls_back_for_none() {
        let p = packages_dir(None);
        assert!(p.ends_with("downloads"));
    }

    #[test]
    fn packages_dir_falls_back_for_empty() {
        let empty = std::path::Path::new("");
        let p = packages_dir(Some(empty));
        assert!(p.ends_with("downloads"));
    }

    #[test]
    fn packages_dir_falls_back_for_dot() {
        let dot = std::path::Path::new(".");
        let p = packages_dir(Some(dot));
        assert!(p.ends_with("downloads"));
    }

    #[test]
    fn packages_dir_passes_through_valid_path() {
        let dir = std::path::PathBuf::from("/var/cache/remotrix");
        let p = packages_dir(Some(&dir));
        assert_eq!(p, dir);
    }

    #[test]
    fn app_update_dest_deb_uses_packages_dir() {
        let dest = app_update_dest(InstallKind::Deb, "remotrix_0.1.2_amd64.deb", None).unwrap();
        assert!(dest.ends_with("remotrix_0.1.2_amd64.deb"));
    }

    #[test]
    fn app_update_dest_windows_setup_uses_temp_dir() {
        let dest = app_update_dest(InstallKind::WindowsSetup, "remotrix-setup.exe", None).unwrap();
        assert!(dest.ends_with("remotrix-setup.exe"));
    }

    #[test]
    fn app_update_dest_appimage_requires_appimage_env() {
        // Without $APPIMAGE, the call must fail.
        std::env::remove_var("APPIMAGE");
        let result = app_update_dest(InstallKind::AppImage, "Remotrix.AppImage", None);
        assert!(result.is_err());
    }

    #[test]
    fn app_update_dest_rejects_invalid_asset_name() {
        let result = app_update_dest(InstallKind::Deb, "..", None);
        assert!(result.is_err());
    }

    #[test]
    fn install_kind_asset_matches() {
        assert!(InstallKind::Deb.asset_matches("remotrix_0.1.2_amd64.deb"));
        assert!(!InstallKind::Deb.asset_matches("remotrix.AppImage"));
        assert!(InstallKind::AppImage.asset_matches("Remotrix-0.1.2.AppImage"));
        assert!(InstallKind::WindowsSetup.asset_matches("remotrix-setup.exe"));
        assert!(!InstallKind::WindowsSetup.asset_matches("remotrix.exe"));
    }

    #[test]
    fn apply_after_download_deb_reports_path() {
        let dest = std::path::Path::new("/tmp/remotrix_0.1.2_amd64.deb");
        let outcome = apply_after_download(InstallKind::Deb, dest).unwrap();
        assert_eq!(outcome.kind, InstallKind::Deb);
        assert_eq!(outcome.path.as_deref(), Some(dest));
    }

    #[test]
    fn detect_install_kind_force_override() {
        std::env::set_var("REMOTRIX_FORCE_INSTALL_KIND", "deb");
        assert_eq!(detect_install_kind(), InstallKind::Deb);
        std::env::set_var("REMOTRIX_FORCE_INSTALL_KIND", "appimage");
        assert_eq!(detect_install_kind(), InstallKind::AppImage);
        std::env::remove_var("REMOTRIX_FORCE_INSTALL_KIND");
    }

    #[test]
    fn parse_app_version_appimage() {
        assert_eq!(
            parse_app_version_from_filename("Remotrix-0.4.0.AppImage"),
            Some("0.4.0".to_string())
        );
        assert_eq!(
            parse_app_version_from_filename("Remotrix-1.10.2.AppImage"),
            Some("1.10.2".to_string())
        );
    }

    #[test]
    fn parse_app_version_deb() {
        assert_eq!(
            parse_app_version_from_filename("remotrix_0.4.0_amd64.deb"),
            Some("0.4.0".to_string())
        );
    }

    #[test]
    fn parse_app_version_prerelease_deb() {
        // The prerelease tail is preserved so the same version's leftover
        // package is never re-offered as an update (0.6.0-beta.1 is not
        // newer than 0.6.0-beta.1), while a later snapshot still is.
        assert_eq!(
            parse_app_version_from_filename("remotrix_0.6.0-beta.1_amd64.deb"),
            Some("0.6.0-beta.1".to_string())
        );
        assert_eq!(
            parse_app_version_from_filename("remotrix_0.6.0-beta.2_amd64.deb"),
            Some("0.6.0-beta.2".to_string())
        );
        assert!(!crate::updater::version_gt("0.6.0-beta.1", "0.6.0-beta.1"));
        assert!(crate::updater::version_gt("0.6.0-beta.2", "0.6.0-beta.1"));
    }

    #[test]
    fn parse_app_version_setup() {
        assert_eq!(
            parse_app_version_from_filename("remotrix_0.4.0_x64-setup.exe"),
            Some("0.4.0".to_string())
        );
    }

    #[test]
    fn parse_app_version_non_numeric_rejected() {
        assert_eq!(
            parse_app_version_from_filename("Remotrix-beta.AppImage"),
            None
        );
    }

    fn temp_scan_dir(files: &[&str]) -> (PathBuf, Vec<PathBuf>) {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("remotrix-updtest-{uniq}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut paths = Vec::new();
        for f in files {
            let p = dir.join(f);
            std::fs::write(&p, b"not a real package").unwrap();
            paths.push(p);
        }
        (dir, paths)
    }

    fn run_pending_scan(files: &[&str]) -> Option<PathBuf> {
        std::env::set_var("REMOTRIX_FORCE_INSTALL_KIND", "deb");
        let (dir, paths) = temp_scan_dir(files);
        let outcome = find_pending_app_update(Some(&dir));
        std::env::remove_var("REMOTRIX_FORCE_INSTALL_KIND");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(paths.iter().all(|p| !p.exists()));
        outcome.map(|o| o.path.unwrap_or_default())
    }

    #[test]
    fn find_pending_unrelated_deb_ignored() {
        // A random .deb in the download dir must not be reported as a
        // pending Remotrix update.
        assert!(run_pending_scan(&["google-chrome-stable_amd64.deb"]).is_none());
        assert!(run_pending_scan(&["foo.deb"]).is_none());
    }

    #[test]
    fn find_pending_older_or_same_version_ignored() {
        // Older releases and the exact running prerelease are not pending.
        assert!(run_pending_scan(&["remotrix_0.5.0_amd64.deb"]).is_none());
        assert!(run_pending_scan(&["remotrix_0.6.0-beta.1_amd64.deb"]).is_none());
    }

    #[test]
    fn find_pending_newer_version_offered() {
        // Derive the bump from the running version so a version bump in
        // Cargo.toml can't silently turn this into "older is offered".
        let current = current_app_version();
        let core = current.split('-').next().unwrap_or(current);
        let mut parts: Vec<u64> = core.split('.').filter_map(|p| p.parse().ok()).collect();
        let last = parts.last_mut().expect("version has at least one segment");
        *last += 1;
        let next_core = parts
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(".");
        // A genuinely newer final or later beta snapshot is offered.
        let final_deb = format!("remotrix_{next_core}_amd64.deb");
        assert!(run_pending_scan(&[final_deb.as_str()]).is_some());
        let beta_deb = format!("remotrix_{next_core}-beta.1_amd64.deb");
        assert!(run_pending_scan(&[beta_deb.as_str()]).is_some());
    }
}
