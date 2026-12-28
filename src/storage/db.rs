use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::Connection;

use crate::task::{DownloadTask, TaskStatus};

type FlushSnapshot = (u64, u64, u64, u64, u64, String);

pub struct Db {
    conn: std::sync::Mutex<Connection>,
    last_flushed: std::sync::Mutex<HashMap<String, FlushSnapshot>>,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create db dir: {e}"))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("open db: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA busy_timeout=5000;",
        )
        .map_err(|e| format!("db pragma: {e}"))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS tasks (
                gid TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                url TEXT NOT NULL DEFAULT '',
                dir TEXT NOT NULL DEFAULT '',
                downloaded INTEGER NOT NULL DEFAULT 0,
                total INTEGER NOT NULL DEFAULT 0,
                speed INTEGER NOT NULL DEFAULT 0,
                connections INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL,
                added_at INTEGER NOT NULL
            );",
        )
        .map_err(|e| format!("create table: {e}"))?;

        let has_col: bool = conn
            .prepare("PRAGMA table_info(tasks)")
            .map_err(|e| format!("pragma: {e}"))?
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| format!("query map: {e}"))?
            .filter_map(|r| r.ok())
            .any(|c| c == "upload_speed");
        if !has_col {
            conn.execute_batch(
                "ALTER TABLE tasks ADD COLUMN upload_speed INTEGER NOT NULL DEFAULT 0;",
            )
            .map_err(|e| format!("add column: {e}"))?;
        }
        let has_info_hash: bool = conn
            .prepare("PRAGMA table_info(tasks)")
            .map_err(|e| format!("pragma: {e}"))?
            .query_map([], |row| {
                Ok((row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            })
            .map_err(|e| format!("query map: {e}"))?
            .filter_map(|r| r.ok())
            .any(|(c, t)| c == "info_hash" && t.to_lowercase().contains("text"));
        if !has_info_hash {
            conn.execute_batch("ALTER TABLE tasks ADD COLUMN info_hash TEXT NOT NULL DEFAULT '';")
                .map_err(|e| format!("add column: {e}"))?;
        }
        let has_metadata_only: bool = conn
            .prepare("PRAGMA table_info(tasks)")
            .map_err(|e| format!("pragma: {e}"))?
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| format!("query map: {e}"))?
            .filter_map(|r| r.ok())
            .any(|c| c == "metadata_only");
        if !has_metadata_only {
            conn.execute_batch(
                "ALTER TABLE tasks ADD COLUMN metadata_only INTEGER NOT NULL DEFAULT 0;",
            )
            .map_err(|e| format!("add column: {e}"))?;
        }
        let advanced_cols = [
            "user_agent",
            "http_user",
            "http_passwd",
            "referer",
            "cookie",
            "proxy_server",
            "proxy_username",
            "proxy_password",
            "out",
        ];
        for col in advanced_cols {
            let has: bool = conn
                .prepare("PRAGMA table_info(tasks)")
                .map_err(|e| format!("pragma: {e}"))?
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(|e| format!("query map: {e}"))?
                .filter_map(|r| r.ok())
                .any(|c| c == col);
            if !has {
                conn.execute_batch(&format!(
                    "ALTER TABLE tasks ADD COLUMN {col} TEXT NOT NULL DEFAULT '';"
                ))
                .map_err(|e| format!("add column {col}: {e}"))?;
            }
        }
        Ok(Db {
            conn: std::sync::Mutex::new(conn),
            last_flushed: std::sync::Mutex::new(HashMap::new()),
        })
    }

    pub fn load_all(&self) -> Vec<DownloadTask> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = match conn.prepare(
            "SELECT gid, name, url, dir, downloaded, total, speed, upload_speed, connections, status, added_at, info_hash, metadata_only,
                   user_agent, http_user, http_passwd, referer, cookie, proxy_server, proxy_username, proxy_password, out
             FROM tasks ORDER BY added_at DESC",
        ) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!("load_all: prepare failed: {e}");
                return Vec::new();
            }
        };
        let rows = match stmt.query_map([], |row| {
            let status_str: String = row.get(9)?;
            let status = match status_str.as_str() {
                "waiting" => TaskStatus::Waiting,
                "active" => TaskStatus::Active,
                "paused" => TaskStatus::Paused,
                "complete" => TaskStatus::Completed,
                "error" => TaskStatus::Error,
                "removed" => TaskStatus::Removed,
                _ => TaskStatus::Waiting,
            };
            let info_hash: String = row.get(11)?;
            let advanced = crate::task::TaskAdvancedOptions {
                out: row.get(21)?,
                user_agent: row.get(13)?,
                http_user: row.get(14)?,
                http_passwd: row.get(15)?,
                referer: row.get(16)?,
                cookie: row.get(17)?,
                proxy_server: row.get(18)?,
                proxy_username: row.get(19)?,
                proxy_password: row.get(20)?,
            };
            Ok(DownloadTask {
                gid: row.get(0)?,
                name: row.get(1)?,
                url: row.get(2)?,
                save_dir: row.get::<_, String>(3)?.into(),
                downloaded: row.get(4)?,
                total: row.get(5)?,
                speed: row.get(6)?,
                upload_speed: row.get(7)?,
                connections: row.get(8)?,
                status,
                added_at: row.get(10)?,
                info_hash: if info_hash.is_empty() {
                    None
                } else {
                    Some(info_hash)
                },
                metadata_probe_size: None,
                is_seeding: false,
                metadata_only: row.get::<_, i64>(12)? != 0,
                advanced: if advanced.is_empty() {
                    None
                } else {
                    Some(advanced)
                },
            })
        }) {
            Ok(r) => r,
            Err(e) => {
                tracing::error!("load_all: query failed: {e}");
                return Vec::new();
            }
        };
        rows.filter_map(|r| match r {
            Ok(t) => Some(t),
            Err(e) => {
                tracing::error!("load_all: row decode failed: {e}");
                None
            }
        })
        .collect()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_meta(
        &self,
        gid: &str,
        name: &str,
        url: &str,
        dir: &str,
        status: &str,
        added_at: i64,
        info_hash: &str,
        advanced: Option<&crate::task::TaskAdvancedOptions>,
    ) {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let (
            out,
            user_agent,
            http_user,
            http_passwd,
            referer,
            cookie,
            proxy_server,
            proxy_username,
            proxy_password,
        ) = match advanced {
            Some(a) => (
                a.out.as_str(),
                a.user_agent.as_str(),
                a.http_user.as_str(),
                a.http_passwd.as_str(),
                a.referer.as_str(),
                a.cookie.as_str(),
                a.proxy_server.as_str(),
                a.proxy_username.as_str(),
                a.proxy_password.as_str(),
            ),
            None => ("", "", "", "", "", "", "", "", ""),
        };
        if let Err(e) = conn.execute(
            "INSERT INTO tasks (gid, name, url, dir, downloaded, total, speed, connections, status, added_at, info_hash,
                                user_agent, http_user, http_passwd, referer, cookie, proxy_server, proxy_username, proxy_password, out)
             VALUES (?1, ?2, ?3, ?4, 0, 0, 0, 0, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
             ON CONFLICT(gid) DO UPDATE SET
                name=excluded.name, url=excluded.url, dir=excluded.dir, status=excluded.status, info_hash=excluded.info_hash,
                user_agent=excluded.user_agent, http_user=excluded.http_user, http_passwd=excluded.http_passwd,
                referer=excluded.referer, cookie=excluded.cookie, proxy_server=excluded.proxy_server,
                proxy_username=excluded.proxy_username, proxy_password=excluded.proxy_password, out=excluded.out",
            rusqlite::params![
                gid, name, url, dir, status, added_at, info_hash,
                user_agent, http_user, http_passwd, referer, cookie,
                proxy_server, proxy_username, proxy_password, out
            ],
        ) {
            tracing::error!(?gid, error = %e, "db upsert_meta failed");
        }
        self.last_flushed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(gid);
    }

    pub fn flush(&self, dirty: &[(String, u64, u64, u64, u64, u64, String)]) {
        if dirty.is_empty() {
            return;
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut last = self.last_flushed.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = conn.execute_batch("BEGIN") {
            tracing::error!(error = %e, "db flush begin failed");
            return;
        }
        let mut stmt = match conn.prepare_cached(
            "UPDATE tasks SET downloaded=?1, total=?2, speed=?3, upload_speed=?4, connections=?5, status=?6 WHERE gid=?7",
        ) {
            Ok(s) => s,
            Err(e) => {
                tracing::error!(error = %e, "db flush prepare failed");
                let _ = conn.execute_batch("ROLLBACK");
                return;
            }
        };
        for (gid, downloaded, total, speed, upload_speed, connections, status) in dirty {
            let snapshot = (
                *downloaded,
                *total,
                *speed,
                *upload_speed,
                *connections,
                status.clone(),
            );
            if last.get(gid) == Some(&snapshot) {
                continue;
            }
            if let Err(e) = stmt.execute(rusqlite::params![
                downloaded,
                total,
                speed,
                upload_speed,
                connections,
                status,
                gid
            ]) {
                tracing::error!(?gid, error = %e, "db flush update failed");
            } else {
                last.insert(gid.clone(), snapshot);
            }
        }
        drop(stmt);
        if let Err(e) = conn.execute_batch("COMMIT") {
            tracing::error!(error = %e, "db flush commit failed");
        }
    }

    pub fn update_name(&self, gid: &str, name: &str, metadata_only: bool) {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = conn.execute(
            "UPDATE tasks SET name=?1, metadata_only=?2 WHERE gid=?3",
            rusqlite::params![name, metadata_only, gid],
        ) {
            tracing::error!(?gid, error = %e, "db update_name failed");
        }
    }

    /// Persist the output file name (`out`) resolved for a task so a
    /// re-download keeps using the same base name instead of drifting to
    /// `foo.zip.1.1`.
    pub fn update_out(&self, gid: &str, out: &str) {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = conn.execute(
            "UPDATE tasks SET out=?1 WHERE gid=?2",
            rusqlite::params![out, gid],
        ) {
            tracing::error!(?gid, error = %e, "db update_out failed");
        }
    }

    pub fn delete(&self, gid: &str) {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = conn.execute("DELETE FROM tasks WHERE gid=?1", rusqlite::params![gid]) {
            tracing::error!(?gid, error = %e, "db delete failed");
        }
        self.last_flushed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(gid);
    }

    pub fn delete_all(&self) {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = conn.execute_batch("DELETE FROM tasks") {
            tracing::error!(error = %e, "db delete_all failed");
        }
        self.last_flushed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub fn clear_completed(&self, gids: &[String]) {
        if gids.is_empty() {
            return;
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = conn.execute_batch("BEGIN") {
            tracing::error!(error = %e, "db clear_completed begin failed");
            return;
        }
        let mut stmt = match conn.prepare_cached("DELETE FROM tasks WHERE gid=?1") {
            Ok(s) => s,
            Err(e) => {
                tracing::error!(error = %e, "db clear_completed prepare failed");
                let _ = conn.execute_batch("ROLLBACK");
                return;
            }
        };
        for gid in gids {
            if let Err(e) = stmt.execute(rusqlite::params![gid]) {
                tracing::error!(?gid, error = %e, "db clear_completed failed");
            }
        }
        drop(stmt);
        if let Err(e) = conn.execute_batch("COMMIT") {
            tracing::error!(error = %e, "db clear_completed commit failed");
        }
        let mut last = self.last_flushed.lock().unwrap_or_else(|e| e.into_inner());
        for gid in gids {
            last.remove(gid);
        }
    }
}

/// Open a fresh, read-only SQLite connection against `path`. Intended for
/// one-shot lookups (e.g. engine spawn-time pruning) where we don't want to
/// contend with the main `Db` mutex.
fn open_readonly(path: &Path) -> Result<Connection, String> {
    let conn = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open db readonly: {e}"))?;
    conn.execute_batch("PRAGMA busy_timeout=5000;")
        .map_err(|e| format!("db pragma: {e}"))?;
    Ok(conn)
}

/// Return `true` iff the DB at `path` records `gid` with status="error".
/// Used by the engine on startup to decide which entries of aria2's
/// `session.txt` to strip so that previously-failed tasks are not
/// auto-restored on the next `--input-file` replay.
///
/// Any failure (missing DB, missing table, I/O error) collapses to `false`
/// so the caller can keep going without blocking the spawn path.
pub fn is_task_error(path: &Path, gid: &str) -> bool {
    let conn = match open_readonly(path) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "is_task_error: open failed");
            return false;
        }
    };
    let mut stmt = match conn.prepare("SELECT status FROM tasks WHERE gid = ?1 LIMIT 1") {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(error = %e, "is_task_error: prepare failed");
            return false;
        }
    };
    let status: Result<String, _> = stmt.query_row(rusqlite::params![gid], |row| row.get(0));
    match status {
        Ok(s) => s == "error",
        Err(rusqlite::Error::QueryReturnedNoRows) => false,
        Err(e) => {
            tracing::warn!(error = %e, "is_task_error: query failed");
            false
        }
    }
}

/// Return every GID in the `tasks` table whose status is `error`. Used by
/// the engine on startup to decide which entries of aria2's `session.txt`
/// to strip before the next `--input-file` replay.
///
/// Any failure (missing DB, missing table, I/O error) collapses to an
/// empty set so the caller can keep going without blocking the spawn path.
pub fn error_gids(path: &Path) -> HashSet<String> {
    let conn = match open_readonly(path) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "error_gids: open failed");
            return HashSet::new();
        }
    };
    let mut stmt = match conn.prepare("SELECT gid FROM tasks WHERE status = 'error'") {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(error = %e, "error_gids: prepare failed");
            return HashSet::new();
        }
    };
    let rows = match stmt.query_map([], |row| row.get::<_, String>(0)) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, "error_gids: query failed");
            return HashSet::new();
        }
    };
    rows.filter_map(|r| r.ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        p.push(format!("remotrix_is_task_error_{nonce}.db"));
        p
    }

    #[test]
    fn returns_false_when_db_missing() {
        let mut p = std::env::temp_dir();
        p.push("definitely_does_not_exist_xyz.db");
        let _ = std::fs::remove_file(&p);
        assert!(!is_task_error(&p, "anything"));
    }

    #[test]
    fn detects_error_status_and_skips_other_statuses() {
        let path = temp_db();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE tasks (
                gid TEXT PRIMARY KEY,
                status TEXT NOT NULL,
                name TEXT NOT NULL DEFAULT ''
             );",
        )
        .unwrap();
        conn.execute("INSERT INTO tasks(gid, status) VALUES ('err1','error')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO tasks(gid, status) VALUES ('paused1','paused')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks(gid, status) VALUES ('done1','complete')",
            [],
        )
        .unwrap();

        assert!(is_task_error(&path, "err1"));
        assert!(!is_task_error(&path, "paused1"));
        assert!(!is_task_error(&path, "done1"));
        assert!(!is_task_error(&path, "nope"));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn error_gids_returns_only_error_rows() {
        let path = temp_db();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE tasks (
                gid TEXT PRIMARY KEY,
                status TEXT NOT NULL,
                name TEXT NOT NULL DEFAULT ''
             );",
        )
        .unwrap();
        conn.execute("INSERT INTO tasks(gid, status) VALUES ('e1','error')", [])
            .unwrap();
        conn.execute("INSERT INTO tasks(gid, status) VALUES ('e2','error')", [])
            .unwrap();
        conn.execute("INSERT INTO tasks(gid, status) VALUES ('p1','paused')", [])
            .unwrap();
        conn.execute(
            "INSERT INTO tasks(gid, status) VALUES ('c1','complete')",
            [],
        )
        .unwrap();

        let gids = error_gids(&path);
        assert_eq!(gids.len(), 2);
        assert!(gids.contains("e1"));
        assert!(gids.contains("e2"));
        assert!(!gids.contains("p1"));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn error_gids_missing_db_returns_empty() {
        let mut p = std::env::temp_dir();
        p.push("definitely_does_not_exist_xyz_gids.db");
        let _ = std::fs::remove_file(&p);
        assert!(error_gids(&p).is_empty());
    }

    #[test]
    fn out_column_round_trips() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let path = dir.path().join("tasks.db");
        let db = Db::open(&path).expect("open db");
        let advanced = crate::task::TaskAdvancedOptions {
            out: "custom.zip".to_string(),
            user_agent: "ua".to_string(),
            ..Default::default()
        };
        db.upsert_meta(
            "gid1",
            "custom.zip",
            "https://example.com/a.bin",
            "/tmp",
            "complete",
            1,
            "",
            Some(&advanced),
        );

        let loaded = db.load_all();
        assert_eq!(loaded.len(), 1);
        let adv = loaded[0].advanced.as_ref().expect("advanced");
        assert_eq!(adv.out, "custom.zip");
        assert_eq!(adv.user_agent, "ua");

        db.update_out("gid1", "renamed.bin");
        let loaded = db.load_all();
        let adv = loaded[0].advanced.as_ref().expect("advanced");
        assert_eq!(adv.out, "renamed.bin");
    }

    #[test]
    fn out_column_added_to_existing_table() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let path = dir.path().join("legacy.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE tasks (
                    gid TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    url TEXT NOT NULL DEFAULT '',
                    dir TEXT NOT NULL DEFAULT '',
                    downloaded INTEGER NOT NULL DEFAULT 0,
                    total INTEGER NOT NULL DEFAULT 0,
                    speed INTEGER NOT NULL DEFAULT 0,
                    connections INTEGER NOT NULL DEFAULT 0,
                    status TEXT NOT NULL,
                    added_at INTEGER NOT NULL
                );",
            )
            .unwrap();
        }
        let db = Db::open(&path).expect("open db");
        let loaded = db.load_all();
        assert!(loaded.is_empty());
        db.upsert_meta(
            "gid1",
            "a.bin",
            "https://example.com/a.bin",
            "/tmp",
            "complete",
            1,
            "",
            None,
        );
        let loaded = db.load_all();
        assert_eq!(loaded.len(), 1);
        assert!(loaded[0].advanced.is_none());
    }

    #[test]
    fn flush_skips_unchanged_rows_and_clear_completed_batches() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("tasks.db");
        let db = Db::open(&path).expect("open db");
        db.upsert_meta(
            "g1",
            "a.bin",
            "https://example.com/a",
            "/tmp",
            "active",
            1,
            "",
            None,
        );
        db.upsert_meta(
            "g2",
            "b.bin",
            "https://example.com/b",
            "/tmp",
            "complete",
            2,
            "",
            None,
        );
        db.flush(&[("g1".to_string(), 10, 100, 5, 1, 2, "active".to_string())]);
        let loaded = db.load_all();
        let g1 = loaded.iter().find(|t| t.gid == "g1").unwrap();
        assert_eq!(g1.downloaded, 10);

        let changes_after_first = db.conn.lock().unwrap().total_changes();
        db.flush(&[("g1".to_string(), 10, 100, 5, 1, 2, "active".to_string())]);
        assert_eq!(db.conn.lock().unwrap().total_changes(), changes_after_first);
        db.flush(&[("g1".to_string(), 25, 100, 5, 1, 2, "active".to_string())]);
        assert!(db.conn.lock().unwrap().total_changes() > changes_after_first);
        let loaded = db.load_all();
        let g1 = loaded.iter().find(|t| t.gid == "g1").unwrap();
        assert_eq!(g1.downloaded, 25);

        db.clear_completed(&["g2".to_string()]);
        let loaded = db.load_all();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].gid, "g1");
    }
}
