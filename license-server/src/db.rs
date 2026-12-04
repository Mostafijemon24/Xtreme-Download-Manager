//! SQLite schema, row types and queries.

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension, Row};

const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS customers (
    id          TEXT PRIMARY KEY,
    email       TEXT NOT NULL UNIQUE,
    name        TEXT NOT NULL DEFAULT '',
    created_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS licenses (
    id                  TEXT PRIMARY KEY,
    key_hash            TEXT NOT NULL UNIQUE,
    key_hint            TEXT NOT NULL,
    license_type        TEXT NOT NULL
                        CHECK (license_type IN ('lifetime','annual','monthly','trial','subscription')),
    customer_id         TEXT REFERENCES customers(id),
    status              TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','revoked')),
    subscription_status TEXT CHECK (subscription_status IN ('active','inactive','cancelled')),
    features            TEXT NOT NULL,
    notes               TEXT NOT NULL DEFAULT '',
    created_at          INTEGER NOT NULL,
    expires_at          INTEGER,
    revoked_at          INTEGER,
    revoked_reason      TEXT
);
CREATE INDEX IF NOT EXISTS idx_licenses_customer ON licenses(customer_id);
CREATE INDEX IF NOT EXISTS idx_licenses_created ON licenses(created_at);

CREATE TABLE IF NOT EXISTS activations (
    id                 TEXT PRIMARY KEY,
    license_id         TEXT NOT NULL REFERENCES licenses(id),
    device_id          TEXT NOT NULL,
    device_public_key  TEXT NOT NULL,
    device_name        TEXT NOT NULL,
    platform           TEXT NOT NULL,
    app_version        TEXT NOT NULL,
    status             TEXT NOT NULL
                       CHECK (status IN ('active','transferred','deactivated','revoked')),
    activated_at       INTEGER NOT NULL,
    last_validated_at  INTEGER,
    deactivated_at     INTEGER,
    reason             TEXT,
    ip                 TEXT
);
-- ONE LICENSE = ONE ACTIVE DEVICE, enforced by the database itself.
CREATE UNIQUE INDEX IF NOT EXISTS ux_activations_one_active
    ON activations(license_id) WHERE status = 'active';
CREATE INDEX IF NOT EXISTS idx_activations_license ON activations(license_id);
CREATE INDEX IF NOT EXISTS idx_activations_device ON activations(device_id);

CREATE TABLE IF NOT EXISTS transfers (
    id                  TEXT PRIMARY KEY,
    license_id          TEXT NOT NULL REFERENCES licenses(id),
    from_activation_id  TEXT,
    to_activation_id    TEXT,
    from_device_name    TEXT,
    to_device_name      TEXT,
    initiated_by        TEXT NOT NULL,
    ip                  TEXT,
    created_at          INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_transfers_license ON transfers(license_id, created_at);

CREATE TABLE IF NOT EXISTS trials (
    device_id   TEXT PRIMARY KEY,
    license_id  TEXT NOT NULL REFERENCES licenses(id),
    created_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS audit_logs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    ts          INTEGER NOT NULL,
    event       TEXT NOT NULL,
    actor       TEXT NOT NULL,
    license_id  TEXT,
    device_id   TEXT,
    ip          TEXT,
    details     TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX IF NOT EXISTS idx_audit_ts ON audit_logs(ts);
CREATE INDEX IF NOT EXISTS idx_audit_license ON audit_logs(license_id);

CREATE TABLE IF NOT EXISTS admins (
    id             TEXT PRIMARY KEY,
    username       TEXT NOT NULL UNIQUE COLLATE NOCASE,
    password_hash  TEXT NOT NULL,
    role           TEXT NOT NULL CHECK (role IN ('owner','admin','support')),
    created_at     INTEGER NOT NULL,
    last_login_at  INTEGER
);

CREATE TABLE IF NOT EXISTS admin_sessions (
    token_hash  TEXT PRIMARY KEY,
    admin_id    TEXT NOT NULL REFERENCES admins(id) ON DELETE CASCADE,
    csrf_token  TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL,
    ip          TEXT
);

CREATE TABLE IF NOT EXISTS releases (
    id         TEXT PRIMARY KEY,
    version    TEXT NOT NULL,
    target     TEXT NOT NULL,
    arch       TEXT NOT NULL,
    url        TEXT NOT NULL,
    signature  TEXT NOT NULL,
    notes      TEXT NOT NULL DEFAULT '',
    pub_date   INTEGER NOT NULL,
    published  INTEGER NOT NULL DEFAULT 1,
    UNIQUE (version, target, arch)
);

CREATE TABLE IF NOT EXISTS diagnostics (
    id           TEXT PRIMARY KEY,
    received_at  INTEGER NOT NULL,
    app_version  TEXT NOT NULL,
    platform     TEXT NOT NULL,
    report       TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS request_nonces (
    nonce    TEXT PRIMARY KEY,
    seen_at  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_nonces_seen ON request_nonces(seen_at);
"#;

pub(crate) fn open(path: &Path) -> anyhow::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;",
    )?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        anyhow::bail!("database schema version {version} is newer than this server supports ({SCHEMA_VERSION})");
    }
    conn.execute_batch(SCHEMA)?;
    conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
    Ok(conn)
}

#[derive(Debug, Clone)]
pub(crate) struct LicenseRow {
    pub id: String,
    pub key_hint: String,
    pub license_type: String,
    pub customer_email: Option<String>,
    pub customer_name: Option<String>,
    pub status: String,
    pub subscription_status: Option<String>,
    pub features: Vec<String>,
    pub notes: String,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub revoked_at: Option<i64>,
    pub revoked_reason: Option<String>,
}

const LICENSE_SELECT: &str = "SELECT l.id, l.key_hint, l.license_type, c.email, c.name, l.status, \
    l.subscription_status, l.features, l.notes, l.created_at, l.expires_at, l.revoked_at, l.revoked_reason \
    FROM licenses l LEFT JOIN customers c ON c.id = l.customer_id";

fn map_license(r: &Row<'_>) -> rusqlite::Result<LicenseRow> {
    let features: String = r.get(7)?;
    Ok(LicenseRow {
        id: r.get(0)?,
        key_hint: r.get(1)?,
        license_type: r.get(2)?,
        customer_email: r.get(3)?,
        customer_name: r.get(4)?,
        status: r.get(5)?,
        subscription_status: r.get(6)?,
        features: serde_json::from_str(&features).unwrap_or_default(),
        notes: r.get(8)?,
        created_at: r.get(9)?,
        expires_at: r.get(10)?,
        revoked_at: r.get(11)?,
        revoked_reason: r.get(12)?,
    })
}

pub(crate) fn license_by_hash(conn: &Connection, hash: &str) -> rusqlite::Result<Option<LicenseRow>> {
    conn.query_row(&format!("{LICENSE_SELECT} WHERE l.key_hash = ?1"), [hash], map_license).optional()
}

pub(crate) fn license_by_id(conn: &Connection, id: &str) -> rusqlite::Result<Option<LicenseRow>> {
    conn.query_row(&format!("{LICENSE_SELECT} WHERE l.id = ?1"), [id], map_license).optional()
}

#[derive(Debug, Clone)]
pub(crate) struct ActivationRow {
    pub id: String,
    pub license_id: String,
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub app_version: String,
    pub status: String,
    pub activated_at: i64,
    pub last_validated_at: Option<i64>,
    pub deactivated_at: Option<i64>,
    pub reason: Option<String>,
    pub ip: Option<String>,
}

const ACTIVATION_SELECT: &str = "SELECT id, license_id, device_id, device_name, platform, app_version, \
    status, activated_at, last_validated_at, deactivated_at, reason, ip FROM activations";

fn map_activation(r: &Row<'_>) -> rusqlite::Result<ActivationRow> {
    Ok(ActivationRow {
        id: r.get(0)?,
        license_id: r.get(1)?,
        device_id: r.get(2)?,
        device_name: r.get(3)?,
        platform: r.get(4)?,
        app_version: r.get(5)?,
        status: r.get(6)?,
        activated_at: r.get(7)?,
        last_validated_at: r.get(8)?,
        deactivated_at: r.get(9)?,
        reason: r.get(10)?,
        ip: r.get(11)?,
    })
}

pub(crate) fn active_activation(conn: &Connection, license_id: &str) -> rusqlite::Result<Option<ActivationRow>> {
    conn.query_row(
        &format!("{ACTIVATION_SELECT} WHERE license_id = ?1 AND status = 'active'"),
        [license_id],
        map_activation,
    )
    .optional()
}

/// The activation `id` only if it belongs to `device_id` (any status).
pub(crate) fn activation_for_device(
    conn: &Connection,
    id: &str,
    device_id: &str,
) -> rusqlite::Result<Option<ActivationRow>> {
    conn.query_row(&format!("{ACTIVATION_SELECT} WHERE id = ?1 AND device_id = ?2"), [id, device_id], map_activation)
        .optional()
}

pub(crate) fn activations_for_license(conn: &Connection, license_id: &str) -> rusqlite::Result<Vec<ActivationRow>> {
    let mut stmt = conn.prepare(&format!("{ACTIVATION_SELECT} WHERE license_id = ?1 ORDER BY activated_at, rowid"))?;
    let rows = stmt.query_map([license_id], map_activation)?;
    rows.collect()
}

pub(crate) struct NewActivation<'a> {
    pub license_id: &'a str,
    pub device_id: &'a str,
    pub device_public_key: &'a str,
    pub device_name: &'a str,
    pub platform: &'a str,
    pub app_version: &'a str,
    pub ip: &'a str,
    pub now: i64,
}

pub(crate) fn insert_activation(conn: &Connection, a: &NewActivation<'_>) -> rusqlite::Result<ActivationRow> {
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO activations (id, license_id, device_id, device_public_key, device_name, platform, \
         app_version, status, activated_at, last_validated_at, ip) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'active', ?8, ?8, ?9)",
        params![
            id,
            a.license_id,
            a.device_id,
            a.device_public_key,
            a.device_name,
            a.platform,
            a.app_version,
            a.now,
            a.ip
        ],
    )?;
    Ok(ActivationRow {
        id,
        license_id: a.license_id.to_string(),
        device_id: a.device_id.to_string(),
        device_name: a.device_name.to_string(),
        platform: a.platform.to_string(),
        app_version: a.app_version.to_string(),
        status: "active".into(),
        activated_at: a.now,
        last_validated_at: Some(a.now),
        deactivated_at: None,
        reason: None,
        ip: Some(a.ip.to_string()),
    })
}

/// Find or create the customer for a (lower-cased) email; fills an empty name.
pub(crate) fn upsert_customer(conn: &Connection, email: &str, name: &str, now: i64) -> rusqlite::Result<String> {
    if let Some(id) =
        conn.query_row("SELECT id FROM customers WHERE email = ?1", [email], |r| r.get::<_, String>(0)).optional()?
    {
        if !name.is_empty() {
            conn.execute("UPDATE customers SET name = ?1 WHERE id = ?2 AND name = ''", params![name, id])?;
        }
        return Ok(id);
    }
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO customers (id, email, name, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![id, email, name, now],
    )?;
    Ok(id)
}

/// Append an audit event.
pub(crate) fn audit(
    conn: &Connection,
    event: &str,
    actor: &str,
    license_id: Option<&str>,
    device_id: Option<&str>,
    ip: Option<&str>,
    details: &serde_json::Value,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO audit_logs (ts, event, actor, license_id, device_id, ip, details) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![crate::util::now(), event, actor, license_id, device_id, ip, details.to_string()],
    )?;
    Ok(())
}

#[derive(Debug, Clone)]
pub(crate) struct AuditRow {
    pub ts: i64,
    pub event: String,
    pub actor: String,
    pub license_id: Option<String>,
    pub device_id: Option<String>,
    pub ip: Option<String>,
    pub details: String,
}

pub(crate) fn audit_rows(
    conn: &Connection,
    license_id: Option<&str>,
    filter: &str,
    limit: i64,
) -> rusqlite::Result<Vec<AuditRow>> {
    let like = like_pattern(filter);
    let mut stmt = conn.prepare(
        "SELECT ts, event, actor, license_id, device_id, ip, details FROM audit_logs \
         WHERE (?1 IS NULL OR license_id = ?1) \
           AND (?2 = '' OR event LIKE ?3 ESCAPE '\\' OR actor LIKE ?3 ESCAPE '\\' \
                OR device_id LIKE ?3 ESCAPE '\\' OR ip LIKE ?3 ESCAPE '\\' OR license_id LIKE ?3 ESCAPE '\\') \
         ORDER BY id DESC LIMIT ?4",
    )?;
    let rows = stmt.query_map(params![license_id, filter, like, limit], |r| {
        Ok(AuditRow {
            ts: r.get(0)?,
            event: r.get(1)?,
            actor: r.get(2)?,
            license_id: r.get(3)?,
            device_id: r.get(4)?,
            ip: r.get(5)?,
            details: r.get(6)?,
        })
    })?;
    rows.collect()
}

/// `%text%` with LIKE wildcards escaped (escape char `\`).
pub(crate) fn like_pattern(s: &str) -> String {
    let mut out = String::from("%");
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

pub(crate) fn count(conn: &Connection, sql: &str, p: impl rusqlite::Params) -> rusqlite::Result<i64> {
    conn.query_row(sql, p, |r| r.get(0))
}

pub(crate) fn is_constraint_violation(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation)
}
