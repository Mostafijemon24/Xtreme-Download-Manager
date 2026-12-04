//! SQLite persistence (WAL, transactional updates).

use crate::model::{Download, Queue, Schedule, Segment, Settings};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::Mutex;

pub struct Db {
    conn: Mutex<Connection>,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS downloads (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  url TEXT NOT NULL,
  final_url TEXT,
  file_name TEXT NOT NULL,
  save_dir TEXT NOT NULL,
  category TEXT NOT NULL,
  mime TEXT,
  size INTEGER,
  downloaded INTEGER NOT NULL DEFAULT 0,
  status TEXT NOT NULL,
  error TEXT,
  resumable INTEGER NOT NULL DEFAULT 0,
  etag TEXT,
  last_modified TEXT,
  sha256 TEXT,
  created_at INTEGER NOT NULL,
  completed_at INTEGER,
  queue_id INTEGER,
  queue_pos INTEGER NOT NULL DEFAULT 0,
  kind TEXT NOT NULL DEFAULT 'file',
  media TEXT,
  referrer TEXT,
  user_agent TEXT,
  connections INTEGER NOT NULL DEFAULT 8,
  net_mode TEXT,
  magnet TEXT,
  torrent_path TEXT,
  info_hash TEXT,
  avg_speed REAL NOT NULL DEFAULT 0,
  peak_speed REAL NOT NULL DEFAULT 0,
  elapsed_ms INTEGER NOT NULL DEFAULT 0,
  verification TEXT NOT NULL DEFAULT 'pending',
  stage TEXT,
  stage_progress REAL,
  segments TEXT NOT NULL DEFAULT '[]',
  source TEXT,
  note TEXT,
  deleted INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS downloads_status ON downloads(status);
CREATE INDEX IF NOT EXISTS downloads_url ON downloads(url);
CREATE TABLE IF NOT EXISTS net_usage (
  download_id INTEGER NOT NULL,
  iface TEXT NOT NULL,
  kind TEXT NOT NULL,
  day TEXT NOT NULL,
  bytes INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (download_id, iface, day)
);
CREATE TABLE IF NOT EXISTS queues (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  priority INTEGER NOT NULL DEFAULT 0,
  max_concurrent INTEGER NOT NULL DEFAULT 2,
  sequential INTEGER NOT NULL DEFAULT 0,
  net_mode TEXT,
  schedule TEXT NOT NULL DEFAULT '{}',
  running INTEGER NOT NULL DEFAULT 0,
  last_started INTEGER
);
CREATE TABLE IF NOT EXISTS settings (id INTEGER PRIMARY KEY CHECK (id = 1), json TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS license_state (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  activation_id TEXT,
  entitlement TEXT,
  state TEXT NOT NULL,
  last_validated INTEGER,
  last_seen_clock INTEGER,
  message TEXT
);
CREATE TABLE IF NOT EXISTS browser_status (
  id TEXT PRIMARY KEY,
  last_seen INTEGER,
  extension_version TEXT
);
CREATE TABLE IF NOT EXISTS events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  at INTEGER NOT NULL,
  kind TEXT NOT NULL,
  download_id INTEGER,
  message TEXT NOT NULL
);
"#;

const COLS: &str = "id,url,final_url,file_name,save_dir,category,mime,size,downloaded,status,error,resumable,etag,last_modified,sha256,created_at,completed_at,queue_id,queue_pos,kind,media,referrer,user_agent,connections,net_mode,magnet,torrent_path,info_hash,avg_speed,peak_speed,elapsed_ms,verification,stage,stage_progress,segments,source,note";

fn row_to_download(r: &rusqlite::Row) -> rusqlite::Result<Download> {
    let media: Option<String> = r.get(20)?;
    let segs: String = r.get(34)?;
    Ok(Download {
        id: r.get(0)?,
        url: r.get(1)?,
        final_url: r.get(2)?,
        file_name: r.get(3)?,
        save_dir: r.get(4)?,
        category: r.get(5)?,
        mime: r.get(6)?,
        size: r.get::<_, Option<i64>>(7)?.map(|v| v as u64),
        downloaded: r.get::<_, i64>(8)? as u64,
        status: r.get(9)?,
        error: r.get(10)?,
        resumable: r.get::<_, i64>(11)? != 0,
        etag: r.get(12)?,
        last_modified: r.get(13)?,
        sha256: r.get(14)?,
        created_at: r.get(15)?,
        completed_at: r.get(16)?,
        queue_id: r.get(17)?,
        queue_pos: r.get(18)?,
        kind: r.get(19)?,
        media: media.and_then(|m| serde_json::from_str(&m).ok()),
        referrer: r.get(21)?,
        user_agent: r.get(22)?,
        connections: r.get::<_, i64>(23)? as u32,
        net_mode: r.get(24)?,
        magnet: r.get(25)?,
        torrent_path: r.get(26)?,
        info_hash: r.get(27)?,
        avg_speed: r.get(28)?,
        peak_speed: r.get(29)?,
        elapsed_ms: r.get::<_, i64>(30)? as u64,
        verification: r.get(31)?,
        stage: r.get(32)?,
        stage_progress: r.get(33)?,
        segments: serde_json::from_str::<Vec<Segment>>(&segs).unwrap_or_default(),
        source: r.get(35)?,
        note: r.get(36)?,
        ..Default::default()
    })
}

/// Earlier builds stored each download as a JSON blob. `CREATE TABLE IF NOT EXISTS`
/// leaves that table in place, and the new index on `downloads(url)` then aborts startup.
fn is_legacy_schema(conn: &Connection) -> Result<bool> {
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='downloads'",
        [],
        |r| r.get(0),
    )?;
    if exists == 0 {
        return Ok(false);
    }
    Ok(!column_exists(conn, "downloads", "url")?)
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt.query_map([], |r| r.get::<_, String>(1))?;
    for name in cols {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn json_u64(v: &serde_json::Value, key: &str) -> Option<u64> {
    v.get(key).and_then(|n| n.as_u64().or_else(|| n.as_f64().map(|f| f as u64)))
}

/// Pulls url, name and progress out of a version-1 download or history blob.
fn legacy_download(json: &str, save_dir: &str) -> Option<Download> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let url = v.get("url").and_then(|u| u.as_str()).unwrap_or("").trim().to_string();
    if url.is_empty() {
        return None;
    }
    let started = v.get("startedAt").and_then(|n| n.as_f64());
    let completed = v.get("completedAt").and_then(|n| n.as_f64());
    let raw_status = v.get("status").and_then(|s| s.as_str()).unwrap_or("");
    let status = match raw_status {
        "queued" | "downloading" | "paused" | "processing" | "verifying" | "completed" | "failed" | "cancelled" => raw_status,
        "complete" | "done" => "completed",
        _ if completed.is_some() => "completed",
        _ => "failed",
    };
    Some(Download {
        url,
        file_name: v.get("name").and_then(|s| s.as_str()).filter(|s| !s.is_empty()).unwrap_or("download").to_string(),
        save_dir: save_dir.to_string(),
        category: v.get("category").and_then(|s| s.as_str()).filter(|s| !s.is_empty()).unwrap_or("other").to_string(),
        size: json_u64(&v, "totalBytes"),
        downloaded: json_u64(&v, "downloadedBytes").unwrap_or(0),
        status: status.to_string(),
        created_at: started.unwrap_or(0.0) as i64,
        completed_at: completed.map(|t| t as i64),
        avg_speed: v.get("averageSpeed").and_then(|n| n.as_f64()).unwrap_or(0.0),
        peak_speed: v.get("maxSpeed").and_then(|n| n.as_f64()).unwrap_or(0.0),
        elapsed_ms: match (started, completed) {
            (Some(a), Some(b)) if b >= a => ((b - a) * 1000.0).round() as u64,
            _ => 0,
        },
        kind: "file".into(),
        connections: 8,
        verification: "pending".into(),
        source: Some("legacy".into()),
        ..Default::default()
    })
}

fn salvage_legacy(conn: &Connection, save_dir: &str) -> Result<Vec<Download>> {
    let mut kept = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for table in ["downloads", "history"] {
        if !column_exists(conn, table, "json")? {
            continue;
        }
        let mut stmt = conn.prepare(&format!("SELECT json FROM {table}"))?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for json in rows {
            let Some(item) = legacy_download(&json?, save_dir) else { continue };
            let key = format!("{}|{}|{}", item.url, item.file_name, item.created_at);
            if seen.insert(key) {
                kept.push(item);
            }
        }
    }
    Ok(kept)
}

const DROP_LEGACY: &str = "
DROP INDEX IF EXISTS downloads_status;
DROP INDEX IF EXISTS downloads_url;
DROP TABLE IF EXISTS segments;
DROP TABLE IF EXISTS history;
DROP TABLE IF EXISTS network_usage;
DROP TABLE IF EXISTS bonding_sessions;
DROP TABLE IF EXISTS schema_version;
DROP TABLE IF EXISTS events;
DROP TABLE IF EXISTS net_usage;
DROP TABLE IF EXISTS browser_status;
DROP TABLE IF EXISTS license_state;
DROP TABLE IF EXISTS meta;
DROP TABLE IF EXISTS downloads;
DROP TABLE IF EXISTS queues;
DROP TABLE IF EXISTS settings;
";

fn insert_download_on(c: &Connection, d: &Download) -> Result<i64> {
    c.execute(
        "INSERT INTO downloads(url,final_url,file_name,save_dir,category,mime,size,downloaded,status,error,resumable,etag,last_modified,sha256,created_at,completed_at,queue_id,queue_pos,kind,media,referrer,user_agent,connections,net_mode,magnet,torrent_path,info_hash,avg_speed,peak_speed,elapsed_ms,verification,stage,stage_progress,segments,source,note)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36)",
        params![
            d.url, d.final_url, d.file_name, d.save_dir, d.category, d.mime, d.size.map(|v| v as i64), d.downloaded as i64, d.status, d.error,
            d.resumable as i64, d.etag, d.last_modified, d.sha256, d.created_at, d.completed_at, d.queue_id, d.queue_pos, d.kind,
            d.media.as_ref().map(|m| m.to_string()), d.referrer, d.user_agent, d.connections as i64, d.net_mode, d.magnet, d.torrent_path, d.info_hash,
            d.avg_speed, d.peak_speed, d.elapsed_ms as i64, d.verification, d.stage, d.stage_progress, serde_json::to_string(&d.segments)?, d.source, d.note
        ],
    )?;
    Ok(c.last_insert_rowid())
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        // A quick integrity check protects against starting on a damaged file.
        let ok: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if ok != "ok" {
            anyhow::bail!("The download database is damaged ({ok}).");
        }
        let imported = if is_legacy_schema(&conn)? {
            let save_dir = path.parent().unwrap_or(path).to_string_lossy().into_owned();
            let rows = salvage_legacy(&conn, &save_dir)?;
            // Flush the WAL so the copy is the full pre-upgrade file.
            conn.execute_batch("PRAGMA wal_checkpoint(FULL);")?;
            let stamp = crate::util::now();
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("xdm.sqlite");
            std::fs::copy(path, path.with_file_name(format!("{name}.v1-{stamp}.bak")))?;
            // Foreign keys are still off, so the old tables can be replaced together.
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(DROP_LEGACY)?;
            tx.execute_batch(SCHEMA)?;
            for item in &rows {
                insert_download_on(&tx, item)?;
            }
            tx.commit()?;
            Some(rows.len())
        } else {
            conn.execute_batch(SCHEMA)?;
            None
        };
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let db = Db { conn: Mutex::new(conn) };
        db.ensure_default_queue()?;
        if let Some(n) = imported {
            db.log_event("database", None, &format!("Upgraded the download database from the previous version ({n} downloads kept)."));
        }
        Ok(db)
    }

    fn c(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn ensure_default_queue(&self) -> Result<()> {
        let c = self.c();
        let n: i64 = c.query_row("SELECT COUNT(*) FROM queues", [], |r| r.get(0))?;
        if n == 0 {
            c.execute(
                "INSERT INTO queues(name, priority, max_concurrent, sequential, schedule) VALUES ('Main queue', 0, 2, 0, ?1)",
                params![serde_json::to_string(&Schedule { repeat: "daily".into(), ..Default::default() })?],
            )?;
        }
        Ok(())
    }

    pub fn insert_download(&self, d: &Download) -> Result<i64> {
        let c = self.c();
        insert_download_on(&c, d)
    }

    /// Writes every persistent field in one statement (atomic per row).
    pub fn save_download(&self, d: &Download) -> Result<()> {
        let c = self.c();
        c.execute(
            "UPDATE downloads SET url=?2,final_url=?3,file_name=?4,save_dir=?5,category=?6,mime=?7,size=?8,downloaded=?9,status=?10,error=?11,resumable=?12,etag=?13,last_modified=?14,sha256=?15,completed_at=?16,queue_id=?17,queue_pos=?18,kind=?19,media=?20,referrer=?21,user_agent=?22,connections=?23,net_mode=?24,magnet=?25,torrent_path=?26,info_hash=?27,avg_speed=?28,peak_speed=?29,elapsed_ms=?30,verification=?31,stage=?32,stage_progress=?33,segments=?34,source=?35,note=?36 WHERE id=?1",
            params![
                d.id, d.url, d.final_url, d.file_name, d.save_dir, d.category, d.mime, d.size.map(|v| v as i64), d.downloaded as i64, d.status, d.error,
                d.resumable as i64, d.etag, d.last_modified, d.sha256, d.completed_at, d.queue_id, d.queue_pos, d.kind,
                d.media.as_ref().map(|m| m.to_string()), d.referrer, d.user_agent, d.connections as i64, d.net_mode, d.magnet, d.torrent_path, d.info_hash,
                d.avg_speed, d.peak_speed, d.elapsed_ms as i64, d.verification, d.stage, d.stage_progress, serde_json::to_string(&d.segments)?, d.source, d.note
            ],
        )?;
        Ok(())
    }

    pub fn delete_download(&self, id: i64) -> Result<()> {
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM downloads WHERE id=?1", params![id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn load_downloads(&self) -> Result<Vec<Download>> {
        let c = self.c();
        let mut st = c.prepare(&format!("SELECT {COLS} FROM downloads WHERE deleted=0 ORDER BY id"))?;
        let rows = st.query_map([], row_to_download)?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn add_net_usage(&self, download_id: i64, iface: &str, kind: &str, bytes: u64) -> Result<()> {
        if bytes == 0 {
            return Ok(());
        }
        let day = chrono::Local::now().format("%Y-%m-%d").to_string();
        self.c().execute(
            "INSERT INTO net_usage(download_id, iface, kind, day, bytes) VALUES (?1,?2,?3,?4,?5)
             ON CONFLICT(download_id, iface, day) DO UPDATE SET bytes = bytes + excluded.bytes",
            params![download_id, iface, kind, day, bytes as i64],
        )?;
        Ok(())
    }

    /// (iface, kind, bytes) for one download.
    pub fn net_usage_for(&self, download_id: i64) -> Result<Vec<(String, String, u64)>> {
        let c = self.c();
        let mut st = c.prepare("SELECT iface, kind, SUM(bytes) FROM net_usage WHERE download_id=?1 GROUP BY iface, kind")?;
        let rows = st.query_map(params![download_id], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as u64)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Bytes by network kind since `since_day` (YYYY-MM-DD).
    pub fn usage_by_kind_since(&self, since_day: &str) -> Result<Vec<(String, u64)>> {
        let c = self.c();
        let mut st = c.prepare("SELECT kind, SUM(bytes) FROM net_usage WHERE day >= ?1 GROUP BY kind")?;
        let rows = st.query_map(params![since_day], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn usage_by_day(&self, days: i64) -> Result<Vec<(String, String, u64)>> {
        let since = (chrono::Local::now() - chrono::Duration::days(days)).format("%Y-%m-%d").to_string();
        let c = self.c();
        let mut st = c.prepare("SELECT day, kind, SUM(bytes) FROM net_usage WHERE day >= ?1 GROUP BY day, kind ORDER BY day")?;
        let rows = st.query_map(params![since], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as u64)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn load_settings(&self) -> Result<Settings> {
        let c = self.c();
        let s: Option<String> = c.query_row("SELECT json FROM settings WHERE id=1", [], |r| r.get(0)).optional()?;
        Ok(s.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
    }

    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        self.c().execute(
            "INSERT INTO settings(id, json) VALUES (1, ?1) ON CONFLICT(id) DO UPDATE SET json=excluded.json",
            params![serde_json::to_string(s)?],
        )?;
        Ok(())
    }

    pub fn load_queues(&self) -> Result<Vec<Queue>> {
        let c = self.c();
        let mut st = c.prepare("SELECT id,name,priority,max_concurrent,sequential,net_mode,schedule,running,last_started FROM queues ORDER BY priority DESC, id")?;
        let rows = st.query_map([], |r| {
            let sched: String = r.get(6)?;
            Ok(Queue {
                id: r.get(0)?,
                name: r.get(1)?,
                priority: r.get(2)?,
                max_concurrent: r.get::<_, i64>(3)? as u32,
                sequential: r.get::<_, i64>(4)? != 0,
                net_mode: r.get(5)?,
                schedule: serde_json::from_str(&sched).unwrap_or_default(),
                running: r.get::<_, i64>(7)? != 0,
                last_started: r.get(8)?,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn save_queue(&self, q: &Queue) -> Result<i64> {
        let c = self.c();
        let sched = serde_json::to_string(&q.schedule)?;
        if q.id == 0 {
            c.execute(
                "INSERT INTO queues(name,priority,max_concurrent,sequential,net_mode,schedule,running,last_started) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![q.name, q.priority, q.max_concurrent as i64, q.sequential as i64, q.net_mode, sched, q.running as i64, q.last_started],
            )?;
            Ok(c.last_insert_rowid())
        } else {
            c.execute(
                "UPDATE queues SET name=?2,priority=?3,max_concurrent=?4,sequential=?5,net_mode=?6,schedule=?7,running=?8,last_started=?9 WHERE id=?1",
                params![q.id, q.name, q.priority, q.max_concurrent as i64, q.sequential as i64, q.net_mode, sched, q.running as i64, q.last_started],
            )?;
            Ok(q.id)
        }
    }

    pub fn delete_queue(&self, id: i64) -> Result<()> {
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute("UPDATE downloads SET queue_id=NULL WHERE queue_id=?1", params![id])?;
        tx.execute("DELETE FROM queues WHERE id=?1", params![id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn log_event(&self, kind: &str, download_id: Option<i64>, message: &str) {
        let _ = self.c().execute(
            "INSERT INTO events(at, kind, download_id, message) VALUES (?1,?2,?3,?4)",
            params![crate::util::now(), kind, download_id, message],
        );
    }

    pub fn recent_events(&self, limit: i64) -> Result<Vec<serde_json::Value>> {
        let c = self.c();
        let mut st = c.prepare("SELECT at, kind, download_id, message FROM events ORDER BY id DESC LIMIT ?1")?;
        let rows = st.query_map(params![limit], |r| {
            Ok(serde_json::json!({"at": r.get::<_, i64>(0)?, "kind": r.get::<_, String>(1)?, "download_id": r.get::<_, Option<i64>>(2)?, "message": r.get::<_, String>(3)?}))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    // --- licence state (entitlement is signed; secrets live in the OS keychain) ---
    pub fn load_license(&self) -> Result<Option<(Option<String>, Option<String>, String, Option<i64>, Option<i64>, Option<String>)>> {
        let c = self.c();
        Ok(c.query_row(
            "SELECT activation_id, entitlement, state, last_validated, last_seen_clock, message FROM license_state WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .optional()?)
    }

    pub fn save_license(&self, activation_id: Option<&str>, entitlement: Option<&str>, state: &str, last_validated: Option<i64>, last_seen_clock: Option<i64>, message: Option<&str>) -> Result<()> {
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO license_state(id, activation_id, entitlement, state, last_validated, last_seen_clock, message) VALUES (1,?1,?2,?3,?4,?5,?6)
             ON CONFLICT(id) DO UPDATE SET activation_id=excluded.activation_id, entitlement=excluded.entitlement, state=excluded.state,
             last_validated=excluded.last_validated, last_seen_clock=excluded.last_seen_clock, message=excluded.message",
            params![activation_id, entitlement, state, last_validated, last_seen_clock, message],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn touch_browser(&self, id: &str, version: Option<&str>) -> Result<()> {
        self.c().execute(
            "INSERT INTO browser_status(id, last_seen, extension_version) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET last_seen=excluded.last_seen, extension_version=COALESCE(excluded.extension_version, extension_version)",
            params![id, crate::util::now(), version],
        )?;
        Ok(())
    }

    pub fn browser_seen(&self) -> Result<Vec<(String, Option<i64>, Option<String>)>> {
        let c = self.c();
        let mut st = c.prepare("SELECT id, last_seen, extension_version FROM browser_status")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn meta_get(&self, key: &str) -> Option<String> {
        self.c().query_row("SELECT value FROM meta WHERE key=?1", params![key], |r| r.get(0)).optional().ok().flatten()
    }

    pub fn meta_set(&self, key: &str, value: &str) -> Result<()> {
        self.c().execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("xdm-db-test-{}-{}", std::process::id(), nanos));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("xdm.sqlite")
    }

    #[test]
    fn upgrades_legacy_json_database_without_dropping_history() {
        let path = temp_db();
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE downloads (
                    id TEXT PRIMARY KEY, json TEXT NOT NULL, status TEXT NOT NULL,
                    queue_id TEXT, created REAL NOT NULL, updated REAL NOT NULL);
                 CREATE TABLE history (id TEXT PRIMARY KEY, json TEXT NOT NULL, completed REAL);
                 CREATE TABLE schema_version (version INTEGER NOT NULL);
                 INSERT INTO schema_version(version) VALUES (1);
                 INSERT INTO history(id, json, completed) VALUES (
                    'abc',
                    '{\"url\":\"https://example.com/a.bin\",\"name\":\"a.bin\",\"category\":\"documents\",\"status\":\"completed\",\"totalBytes\":10,\"downloadedBytes\":10,\"startedAt\":100.4,\"completedAt\":102.5,\"averageSpeed\":5.0,\"maxSpeed\":9.0}',
                    102.5);
                 INSERT INTO downloads(id, json, status, created, updated) VALUES (
                    'def',
                    '{\"url\":\"https://example.com/b.bin\",\"name\":\"b.bin\",\"status\":\"paused\",\"downloadedBytes\":4,\"totalBytes\":20,\"startedAt\":50}',
                    'paused', 50, 60);",
            )
            .unwrap();
        }

        let db = Db::open(&path).unwrap();
        let mut rows = db.load_downloads().unwrap();
        rows.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].file_name, "a.bin");
        assert_eq!(rows[0].url, "https://example.com/a.bin");
        assert_eq!(rows[0].status, "completed");
        assert_eq!(rows[0].size, Some(10));
        assert_eq!(rows[0].created_at, 100);
        assert_eq!(rows[0].completed_at, Some(102));
        assert_eq!(rows[0].elapsed_ms, 2100);
        assert_eq!(rows[1].file_name, "b.bin");
        assert_eq!(rows[1].status, "paused");
        assert_eq!(rows[1].downloaded, 4);

        let again = Db::open(&path).unwrap();
        assert_eq!(again.load_downloads().unwrap().len(), 2, "opening again must not import twice");
        assert!(path.parent().unwrap().read_dir().unwrap().any(|e| {
            e.unwrap().file_name().to_string_lossy().contains(".v1-")
        }));
    }

    #[test]
    fn fresh_database_stays_on_the_current_schema() {
        let path = temp_db();
        let db = Db::open(&path).unwrap();
        db.insert_download(&Download {
            url: "https://example.com/new.bin".into(),
            file_name: "new.bin".into(),
            save_dir: "/tmp".into(),
            category: "other".into(),
            status: "queued".into(),
            created_at: 10,
            kind: "file".into(),
            connections: 8,
            ..Default::default()
        })
        .unwrap();
        drop(db);
        let db = Db::open(&path).unwrap();
        let rows = db.load_downloads().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].url, "https://example.com/new.bin");
    }
}
