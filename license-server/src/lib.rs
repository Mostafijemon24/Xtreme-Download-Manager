//! XDM licensing backend.
//!
//! * [`LicenseServer`] — the HTTP licence server (device API under `/v1`,
//!   admin dashboard under `/admin`), backed by SQLite.
//! * [`client::LicenseClient`] — the signed-request client used by the
//!   desktop app.
//! * [`proto`] — wire types, entitlement verification and request signing.
//!
//! Product rule: one licence = one active device. This is enforced by
//! `BEGIN IMMEDIATE` transactions and by a partial unique index on
//! `activations(license_id) WHERE status = 'active'`.

#![forbid(unsafe_code)]

mod admin;
mod api;
mod db;
mod keys;
mod ratelimit;
mod service;
mod util;

pub mod client;
pub mod proto;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{bail, Context};
use base64::Engine;
use ed25519_dalek::SigningKey;
use rusqlite::{Connection, Transaction, TransactionBehavior};

pub use keys::license_key_is_well_formed;

/// File names inside the data directory.
const DB_FILE: &str = "license.db";
const SIGNING_KEY_FILE: &str = "server_signing.key";
const PEPPER_FILE: &str = "key_pepper.secret";

/// Server configuration.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Directory holding the database and the server secrets.
    pub data_dir: PathBuf,
    /// Requests per minute per client IP on `/v1/*` (0 disables the limit).
    pub rate_limit_per_minute: u32,
    /// Lifetime of issued entitlement tokens, in seconds.
    pub token_ttl_secs: i64,
}

impl ServerConfig {
    /// Defaults: 60 requests/minute, 3-day tokens.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self { data_dir: data_dir.into(), rate_limit_per_minute: 60, token_ttl_secs: 3 * 24 * 3600 }
    }
}

pub(crate) struct Inner {
    pub(crate) cfg: ServerConfig,
    pub(crate) db: Mutex<Connection>,
    pub(crate) signing_key: SigningKey,
    pub(crate) pepper: [u8; 32],
    pub(crate) limiter: ratelimit::RateLimiter,
    pub(crate) login_limiter: ratelimit::RateLimiter,
    pub(crate) nonce_counter: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Options {
    /// Take the client IP from `X-Forwarded-For` / `X-Real-IP` (only behind a trusted proxy).
    pub(crate) trust_proxy: bool,
    /// Mark admin cookies `Secure` (production behind HTTPS).
    pub(crate) secure_cookies: bool,
}

/// The licence server. Cheap to clone (shared state).
#[derive(Clone)]
pub struct LicenseServer {
    pub(crate) inner: Arc<Inner>,
    pub(crate) opts: Options,
}

impl LicenseServer {
    /// Open (or initialise) the data directory: database, server signing key
    /// (Ed25519, generated on first run, mode 0600) and key-hashing pepper.
    pub fn open(cfg: ServerConfig) -> anyhow::Result<Self> {
        if cfg.token_ttl_secs < 60 {
            bail!("token_ttl_secs must be at least 60");
        }
        std::fs::create_dir_all(&cfg.data_dir)
            .with_context(|| format!("creating data dir {}", cfg.data_dir.display()))?;
        util::set_mode(&cfg.data_dir, 0o700);
        let signing_key = SigningKey::from_bytes(&util::load_or_create_secret(&cfg.data_dir.join(SIGNING_KEY_FILE))?);
        let pepper = util::load_or_create_secret(&cfg.data_dir.join(PEPPER_FILE))?;
        let db_path = cfg.data_dir.join(DB_FILE);
        let conn = db::open(&db_path).with_context(|| format!("opening {}", db_path.display()))?;
        util::set_mode(&db_path, 0o600);
        let inner = Inner {
            limiter: ratelimit::RateLimiter::new(cfg.rate_limit_per_minute),
            login_limiter: ratelimit::RateLimiter::new(10),
            cfg,
            db: Mutex::new(conn),
            signing_key,
            pepper,
            nonce_counter: AtomicU64::new(0),
        };
        Ok(Self { inner: Arc::new(inner), opts: Options::default() })
    }

    /// Trust `X-Forwarded-For` / `X-Real-IP` for the client IP. Enable only
    /// when the server is reachable exclusively through your reverse proxy.
    pub fn with_trusted_proxy(mut self, trust: bool) -> Self {
        self.opts.trust_proxy = trust;
        self
    }

    /// Mark admin cookies `Secure` (requires HTTPS in front of the server).
    pub fn with_secure_cookies(mut self, secure: bool) -> Self {
        self.opts.secure_cookies = secure;
        self
    }

    /// Server entitlement-signing public key, base64 (standard) of 32 bytes.
    /// Put this in the desktop app's `config/license.json`.
    pub fn public_key_b64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(self.inner.signing_key.verifying_key().as_bytes())
    }

    /// Path of the SQLite database.
    pub fn database_path(&self) -> PathBuf {
        self.inner.cfg.data_dir.join(DB_FILE)
    }

    /// The complete HTTP application (device API, updates, admin dashboard).
    /// Serve it with `into_make_service_with_connect_info::<SocketAddr>()`.
    pub fn router(&self) -> axum::Router {
        api::build_router(self.clone())
    }

    /// Create a licence and return its plaintext key (shown only this once;
    /// the database keeps a peppered hash). `days_valid = None` uses the type's
    /// default (lifetime: never; annual 365; monthly/subscription 30; trial 14).
    pub fn create_license(&self, license_type: &str, email: &str, days_valid: Option<i64>) -> anyhow::Result<String> {
        let (_, key) = self.svc_create_license(license_type, email, "", days_valid, "", "cli", None)?;
        Ok(key)
    }

    /// Create an admin user. Roles: `owner`, `admin` (full access) or `support` (read-only).
    pub fn create_admin(&self, username: &str, password: &str, role: &str) -> anyhow::Result<()> {
        admin::create_admin(self, username, password, role)
    }

    /// Licence id for a plaintext key, if it exists.
    pub fn license_id_for_key(&self, license_key: &str) -> anyhow::Result<Option<String>> {
        let Some(canonical) = keys::normalize(license_key) else { return Ok(None) };
        let hash = keys::hash_key(&self.inner.pepper, &canonical);
        Ok(db::license_by_hash(&self.db(), &hash)?.map(|l| l.id))
    }

    /// Revoke a licence (and its active activation).
    pub fn revoke_license(&self, license_id: &str, reason: &str) -> anyhow::Result<()> {
        self.svc_revoke(license_id, reason, "cli", None)
    }

    /// Set a licence's subscription status: `active`, `inactive` (validation
    /// fails with `expired`) or `cancelled` (validation fails with `revoked`).
    pub fn set_subscription_status(&self, license_id: &str, status: &str) -> anyhow::Result<()> {
        self.svc_set_subscription_status(license_id, status, "cli", None)
    }

    /// Publish an update for `/v1/updates/{target}/{arch}/{current_version}`.
    pub fn add_release(
        &self,
        version: &str,
        target: &str,
        arch: &str,
        url: &str,
        signature: &str,
        notes: &str,
    ) -> anyhow::Result<()> {
        self.svc_add_release(version, target, arch, url, signature, notes, "cli", None)
    }

    /// Bind `addr` (port 0 picks a free port) and serve in a background task.
    /// Returns the bound address and the task handle (abort it to stop).
    pub async fn serve(self, addr: SocketAddr) -> anyhow::Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
        let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("binding {addr}"))?;
        let local = listener.local_addr()?;
        let app = self.router();
        let handle = tokio::spawn(async move {
            let svc = app.into_make_service_with_connect_info::<SocketAddr>();
            if let Err(e) = axum::serve(listener, svc).await {
                eprintln!("license-server: server error: {e}");
            }
        });
        Ok((local, handle))
    }

    pub(crate) fn db(&self) -> MutexGuard<'_, Connection> {
        self.inner.db.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Run `f` inside a `BEGIN IMMEDIATE` transaction; commit on `Ok`, roll back on `Err`.
    pub(crate) fn write_tx<R, E: From<rusqlite::Error>>(
        &self,
        f: impl FnOnce(&Transaction<'_>) -> Result<R, E>,
    ) -> Result<R, E> {
        let mut conn = self.db();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let r = f(&tx)?;
        tx.commit()?;
        Ok(r)
    }
}
