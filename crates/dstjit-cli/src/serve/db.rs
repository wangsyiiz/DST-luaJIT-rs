//! serve 专属 SQLite3 持久化（`<lib>/serve.sqlite3`）。
//!
//! 与 CLI 配置 `dstjit.json` 分开：API token、serve 级设置（全局 git 配置、
//! active_cluster）、cron 定时任务、模组队列与图标缓存全部落在这里。
//! 启动时幂等建表 / 迁移，并把旧散 JSON 与 `modicons/*.png` 一次性导入。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};
use serde_json::Value;

use crate::serve::error::ApiError;
use crate::util::ServerPaths;

pub const DB_FILE: &str = "serve.sqlite3";
pub const SCHEMA_VERSION: i64 = 1;
pub const BUSY_TIMEOUT_MS: i64 = 5000;

const LEGACY_CONSOLE: &str = "console.json";
const LEGACY_SCHEDULES: &str = "schedules.json";
const LEGACY_MODQUEUE: &str = "modqueue.json";
const LEGACY_MODICONS: &str = "modicons";

pub fn db_path(dir: &Path) -> PathBuf {
    ServerPaths::new(dir).lib.join(DB_FILE)
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Unix 秒（与 API 契约及其它 serve 接口的时间戳单位一致）。
pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

pub fn sqlite_err(error: rusqlite::Error) -> ApiError {
    ApiError::internal(format!("serve.sqlite3 操作失败: {error}"))
}

fn ensure_file(path: &Path) -> Result<(), ApiError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            ApiError::internal(format!("创建目录 {} 失败: {error}", parent.display()))
        })?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)
            .map_err(|error| {
                ApiError::internal(format!("创建 {} 失败: {error}", path.display()))
            })?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|error| {
            ApiError::internal(format!("设置 {} 权限失败: {error}", path.display()))
        })?;
    }
    #[cfg(not(unix))]
    {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|error| {
                ApiError::internal(format!("创建 {} 失败: {error}", path.display()))
            })?;
    }
    Ok(())
}

fn tighten_sidecar_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for suffix in ["-wal", "-shm"] {
            let mut side = path.as_os_str().to_os_string();
            side.push(suffix);
            let side = PathBuf::from(side);
            if side.exists() {
                let _ = fs::set_permissions(&side, fs::Permissions::from_mode(0o600));
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// 打开数据库连接：确保 0600 权限、WAL、busy_timeout，并幂等执行迁移。
pub fn connect(dir: &Path) -> Result<Connection, ApiError> {
    let path = db_path(dir);
    ensure_file(&path)?;
    let conn = Connection::open(&path)
        .map_err(|error| ApiError::internal(format!("打开 {} 失败: {error}", path.display())))?;
    conn.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS as u64))
        .map_err(sqlite_err)?;
    let _: String = conn
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .map_err(sqlite_err)?;
    migrate_schema(&conn)?;
    tighten_sidecar_permissions(&path);
    Ok(conn)
}

/// 首次启动建库 / 迁移 + 旧散文件一次性导入。幂等。
pub fn init(dir: &Path) -> Result<(), ApiError> {
    let conn = connect(dir)?;
    let path = db_path(dir);
    migrate_legacy(&conn, dir)?;
    tighten_sidecar_permissions(&path);
    Ok(())
}

fn migrate_schema(conn: &Connection) -> Result<(), ApiError> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(sqlite_err)?;
    if version >= SCHEMA_VERSION {
        return Ok(());
    }
    conn.execute_batch(
        "BEGIN IMMEDIATE;
         CREATE TABLE IF NOT EXISTS api_tokens (
           id TEXT PRIMARY KEY,
           name TEXT NOT NULL,
           hash TEXT NOT NULL UNIQUE,
           created_at INTEGER NOT NULL,
           last_used_at INTEGER
         );
         CREATE TABLE IF NOT EXISTS serve_settings (
           key TEXT PRIMARY KEY,
           value TEXT NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS serve_migrations (
           name TEXT PRIMARY KEY,
           applied_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS schedules (
           id TEXT PRIMARY KEY,
           record TEXT NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS modqueue_pending (
           seq INTEGER PRIMARY KEY,
           id TEXT NOT NULL,
           action TEXT NOT NULL,
           attempts INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS modqueue_running (
           seq INTEGER PRIMARY KEY,
           id TEXT NOT NULL,
           action TEXT NOT NULL,
           percent REAL,
           started_at INTEGER NOT NULL,
           last_progress_at INTEGER NOT NULL,
           deadline INTEGER
         );
         CREATE TABLE IF NOT EXISTS modqueue_recent (
           seq INTEGER PRIMARY KEY,
           id TEXT NOT NULL,
           action TEXT NOT NULL,
           state TEXT NOT NULL,
           error TEXT,
           ended_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS modqueue_stats (
           id INTEGER PRIMARY KEY CHECK (id = 1),
           done INTEGER NOT NULL,
           failed INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS mod_icons (
           id TEXT PRIMARY KEY,
           png BLOB NOT NULL,
           source_mtime INTEGER NOT NULL,
           source_size INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         PRAGMA user_version = 1;
         COMMIT;",
    )
    .map_err(sqlite_err)?;
    Ok(())
}

fn table_count(conn: &Connection, table: &str) -> Result<i64, ApiError> {
    let sql = format!("SELECT COUNT(*) FROM {table}");
    conn.query_row(&sql, [], |row| row.get(0))
        .map_err(sqlite_err)
}

fn migration_done(conn: &Connection, name: &str) -> Result<bool, ApiError> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM serve_migrations WHERE name = ?1",
            params![name],
            |row| row.get(0),
        )
        .ok();
    Ok(found.is_some())
}

fn mark_migration(conn: &Connection, name: &str) -> Result<(), ApiError> {
    conn.execute(
        "INSERT OR IGNORE INTO serve_migrations(name, applied_at) VALUES (?1, ?2)",
        params![name, now_ms()],
    )
    .map_err(sqlite_err)?;
    Ok(())
}

fn migrate_legacy(conn: &Connection, dir: &Path) -> Result<(), ApiError> {
    let lib = ServerPaths::new(dir).lib;
    conn.execute_batch("BEGIN IMMEDIATE").map_err(sqlite_err)?;
    let result = (|| -> Result<(), ApiError> {
        migrate_console_json(conn, &lib)?;
        migrate_schedules_json(conn, &lib)?;
        migrate_modqueue_json(conn, &lib)?;
        migrate_modicons(conn, dir, &lib)?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            conn.execute_batch("COMMIT").map_err(sqlite_err)?;
            Ok(())
        }
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(error)
        }
    }
}

fn migrate_console_json(conn: &Connection, lib: &Path) -> Result<(), ApiError> {
    if migration_done(conn, LEGACY_CONSOLE)? {
        return Ok(());
    }
    let path = lib.join(LEGACY_CONSOLE);
    if table_count(conn, "serve_settings")? == 0
        && let Ok(text) = fs::read_to_string(&path)
        && let Ok(value) = serde_json::from_str::<Value>(&text)
        && let Some(active) = value
            .get("active_cluster")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
    {
        conn.execute(
            "INSERT OR IGNORE INTO serve_settings(key, value, updated_at) VALUES ('active_cluster', ?1, ?2)",
            params![active, now_ms()],
        )
        .map_err(sqlite_err)?;
    }
    mark_migration(conn, LEGACY_CONSOLE)
}

fn migrate_schedules_json(conn: &Connection, lib: &Path) -> Result<(), ApiError> {
    if migration_done(conn, LEGACY_SCHEDULES)? {
        return Ok(());
    }
    let path = lib.join(LEGACY_SCHEDULES);
    if table_count(conn, "schedules")? == 0
        && let Ok(text) = fs::read_to_string(&path)
        && let Ok(value) = serde_json::from_str::<Value>(&text)
    {
        let records = if let Some(array) = value.as_array() {
            Some(array.clone())
        } else {
            value.get("schedules").and_then(Value::as_array).cloned()
        };
        if let Some(records) = records {
            let now = now_ms();
            for record in records {
                if !record.is_object() {
                    continue;
                }
                let Some(id) = record.get("id").and_then(Value::as_str) else {
                    continue;
                };
                conn.execute(
                    "INSERT OR REPLACE INTO schedules(id, record, updated_at) VALUES (?1, ?2, ?3)",
                    params![id, record.to_string(), now],
                )
                .map_err(sqlite_err)?;
            }
        }
    }
    mark_migration(conn, LEGACY_SCHEDULES)
}

fn migrate_modqueue_json(conn: &Connection, lib: &Path) -> Result<(), ApiError> {
    if migration_done(conn, LEGACY_MODQUEUE)? {
        return Ok(());
    }
    let path = lib.join(LEGACY_MODQUEUE);
    let empty = table_count(conn, "modqueue_pending")? == 0
        && table_count(conn, "modqueue_running")? == 0
        && table_count(conn, "modqueue_recent")? == 0
        && table_count(conn, "modqueue_stats")? == 0;
    if empty
        && let Ok(text) = fs::read_to_string(&path)
        && let Ok(value) = serde_json::from_str::<Value>(&text)
    {
        if let Some(pending) = value.get("pending").and_then(Value::as_array) {
            for (seq, item) in pending.iter().enumerate() {
                let Some(id) = item.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(action) = item.get("action").and_then(Value::as_str) else {
                    continue;
                };
                let attempts = item.get("attempts").and_then(Value::as_u64).unwrap_or(0) as i64;
                conn.execute(
                    "INSERT INTO modqueue_pending(seq, id, action, attempts) VALUES (?1, ?2, ?3, ?4)",
                    params![seq as i64, id, action, attempts],
                )
                .map_err(sqlite_err)?;
            }
        }
        if let Some(recent) = value.get("recent").and_then(Value::as_array) {
            for (seq, item) in recent.iter().enumerate() {
                let Some(id) = item.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(action) = item.get("action").and_then(Value::as_str) else {
                    continue;
                };
                let state = item
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("failed");
                let error = item.get("error").and_then(Value::as_str);
                let ended_at = item.get("ended_at").and_then(Value::as_i64).unwrap_or(0);
                conn.execute(
                    "INSERT INTO modqueue_recent(seq, id, action, state, error, ended_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![seq as i64, id, action, state, error, ended_at],
                )
                .map_err(sqlite_err)?;
            }
        }
        if let Some(stats) = value.get("stats").and_then(Value::as_object) {
            let done = stats.get("done").and_then(Value::as_u64).unwrap_or(0) as i64;
            let failed = stats.get("failed").and_then(Value::as_u64).unwrap_or(0) as i64;
            conn.execute(
                "INSERT OR REPLACE INTO modqueue_stats(id, done, failed) VALUES (1, ?1, ?2)",
                params![done, failed],
            )
            .map_err(sqlite_err)?;
        }
    }
    mark_migration(conn, LEGACY_MODQUEUE)
}

fn source_meta_ns_size(path: &Path) -> (i64, i64) {
    let Ok(meta) = fs::metadata(path) else {
        return (0, 0);
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos() as i64)
        .unwrap_or(0);
    (mtime, meta.len() as i64)
}

fn migrate_modicons(conn: &Connection, dir: &Path, lib: &Path) -> Result<(), ApiError> {
    if migration_done(conn, LEGACY_MODICONS)? {
        return Ok(());
    }
    let legacy_dir = lib.join(LEGACY_MODICONS);
    if table_count(conn, "mod_icons")? == 0
        && let Ok(entries) = fs::read_dir(&legacy_dir)
    {
        let now = now_ms();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(id) = name.strip_suffix(".png").filter(|id| !id.is_empty()) else {
                continue;
            };
            let Ok(png) = fs::read(&path) else {
                continue;
            };
            if png.is_empty() {
                continue;
            }
            let tex = dir.join("mods").join(id).join("modicon.tex");
            let (source_mtime, source_size) = source_meta_ns_size(&tex);
            conn.execute(
                "INSERT OR REPLACE INTO mod_icons(id, png, source_mtime, source_size, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, png, source_mtime, source_size, now],
            )
            .map_err(sqlite_err)?;
        }
    }
    mark_migration(conn, LEGACY_MODICONS)
}

/// serve_settings 读取：未设置返回 None。
pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>, ApiError> {
    conn.query_row(
        "SELECT value FROM serve_settings WHERE key = ?1",
        params![key],
        |row| row.get(0),
    )
    .map(Some)
    .or_else(|error| match error {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        other => Err(sqlite_err(other)),
    })
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<(), ApiError> {
    conn.execute(
        "INSERT INTO serve_settings(key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![key, value, now_ms()],
    )
    .map_err(sqlite_err)?;
    Ok(())
}

pub fn delete_setting(conn: &Connection, key: &str) -> Result<(), ApiError> {
    conn.execute("DELETE FROM serve_settings WHERE key = ?1", params![key])
        .map_err(sqlite_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp(label: &str) -> Temp {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "dstjit-db-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Temp(path)
    }

    #[test]
    fn init_creates_schema_and_is_idempotent() {
        let temp = temp("init");
        init(&temp.0).unwrap();
        let conn = connect(&temp.0).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let journal: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal.to_ascii_lowercase(), "wal");
        let timeout: i64 = conn
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .unwrap();
        assert_eq!(timeout, BUSY_TIMEOUT_MS);
        for table in [
            "api_tokens",
            "serve_settings",
            "schedules",
            "modqueue_pending",
            "modqueue_recent",
            "modqueue_stats",
            "mod_icons",
        ] {
            assert_eq!(table_count(&conn, table).unwrap(), 0, "{table}");
        }
        drop(conn);
        init(&temp.0).unwrap();
        let conn = connect(&temp.0).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[cfg(unix)]
    #[test]
    fn database_file_mode_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let temp = temp("perm");
        init(&temp.0).unwrap();
        let meta = fs::metadata(db_path(&temp.0)).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn settings_roundtrip() {
        let temp = temp("settings");
        let conn = connect(&temp.0).unwrap();
        assert_eq!(get_setting(&conn, "git.user_name").unwrap(), None);
        set_setting(&conn, "git.user_name", "Alice").unwrap();
        assert_eq!(
            get_setting(&conn, "git.user_name").unwrap(),
            Some("Alice".to_string())
        );
        set_setting(&conn, "git.user_name", "Bob").unwrap();
        assert_eq!(
            get_setting(&conn, "git.user_name").unwrap(),
            Some("Bob".to_string())
        );
        delete_setting(&conn, "git.user_name").unwrap();
        assert_eq!(get_setting(&conn, "git.user_name").unwrap(), None);
    }

    #[test]
    fn legacy_files_are_imported_once() {
        let temp = temp("legacy");
        let server = temp.0.join("server");
        let lib = server.join("bin64/lib64/dstjit");
        fs::create_dir_all(lib.join("modicons")).unwrap();
        fs::create_dir_all(server.join("mods/5001")).unwrap();
        fs::write(lib.join("console.json"), r#"{"active_cluster":"Cluster_Old"}"#).unwrap();
        fs::write(
            lib.join("schedules.json"),
            r#"{"schedules":[{"id":"sch_00000001","name":"legacy","type":"lua","cron":"0 4 * * *","enabled":true,"target":{"shard":"master"},"script":"c_save()","created_at":1,"updated_at":1,"next_run":null,"last_run":null}]}"#,
        )
        .unwrap();
        fs::write(
            lib.join("modqueue.json"),
            r#"{"pending":[{"id":"101","action":"download","attempts":1}],"recent":[{"id":"102","action":"download","state":"failed","error":"boom","ended_at":123}],"stats":{"done":4,"failed":2}}"#,
        )
        .unwrap();
        fs::write(lib.join("modicons/5001.png"), [1u8, 2, 3, 4]).unwrap();
        fs::write(server.join("mods/5001/modicon.tex"), [9u8; 16]).unwrap();

        init(&server).unwrap();
        let conn = connect(&server).unwrap();
        assert_eq!(
            get_setting(&conn, "active_cluster").unwrap().as_deref(),
            Some("Cluster_Old")
        );
        let record: String = conn
            .query_row("SELECT record FROM schedules WHERE id = 'sch_00000001'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(record.contains("\"legacy\""), "{record}");
        let pending: String = conn
            .query_row(
                "SELECT id FROM modqueue_pending WHERE seq = 0",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pending, "101");
        let (done, failed): (i64, i64) = conn
            .query_row("SELECT done, failed FROM modqueue_stats WHERE id = 1", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!((done, failed), (4, 2));
        let png: Vec<u8> = conn
            .query_row("SELECT png FROM mod_icons WHERE id = '5001'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(png, vec![1, 2, 3, 4]);
        let (mtime, size): (i64, i64) = conn
            .query_row(
                "SELECT source_mtime, source_size FROM mod_icons WHERE id = '5001'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(mtime > 0);
        assert_eq!(size, 16);
        drop(conn);

        // 修改 DB 与旧文件，再启动：不得重复导入/覆盖新数据，也不改写旧文件。
        let conn = connect(&server).unwrap();
        set_setting(&conn, "active_cluster", "Cluster_New").unwrap();
        drop(conn);
        let legacy_console = r#"{"active_cluster":"Cluster_Legacy2"}"#;
        fs::write(lib.join("console.json"), legacy_console).unwrap();
        let legacy_sched_bytes = fs::read(lib.join("schedules.json")).unwrap();
        init(&server).unwrap();
        let conn = connect(&server).unwrap();
        assert_eq!(
            get_setting(&conn, "active_cluster").unwrap().as_deref(),
            Some("Cluster_New")
        );
        assert_eq!(table_count(&conn, "schedules").unwrap(), 1);
        assert_eq!(
            fs::read_to_string(lib.join("console.json")).unwrap(),
            legacy_console
        );
        assert_eq!(fs::read(lib.join("schedules.json")).unwrap(), legacy_sched_bytes);
    }
}
