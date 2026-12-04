//! Licence activation on this device: a device key pair kept in the OS keychain,
//! signed short-lived entitlements from the licence server, periodic revalidation,
//! transfer and deactivation. The desktop app never holds a licence database.

use crate::db::Db;
use crate::util;
use base64::Engine;
use ed25519_dalek::SigningKey;
use license_server::client::{ActivateRequest, ClientError, LicenseClient, TransferRequest, TrialRequest};
use license_server::proto::{self, Entitlement, SignedEntitlement};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const BUILD_CONFIG: &str = include_str!("../config/license.json");
const KEYRING_SERVICE: &str = "XDM";

#[derive(Deserialize, Clone, Debug, Default)]
pub struct LicenseConfig {
    /// Master switch. `false` = open-access mode: no licence UI, no keychain use, no
    /// network requests, every feature available. (config/license.json)
    #[serde(default)]
    pub license_system_enabled: bool,
    /// The 14-day trial. Only takes effect when the licence system is enabled.
    #[serde(default)]
    pub free_trial_enabled: bool,
    /// Whether downloads need an active licence. Only takes effect when enabled.
    #[serde(default)]
    pub license_required: bool,
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub public_key: String,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct LicenseSummary {
    /// unlicensed | active | expired | transferred | revoked | deactivated | needs_online | misconfigured
    pub state: String,
    pub licensed: bool,
    pub license_type: Option<String>,
    pub key_hint: Option<String>,
    pub device_name: String,
    pub device_id: String,
    pub license_expires_at: Option<i64>,
    pub token_expires_at: Option<i64>,
    pub last_validated: Option<i64>,
    pub message: Option<String>,
    pub server_url: String,
    pub features: Vec<String>,
}

#[derive(Default, Clone)]
struct State {
    state: String,
    activation_id: Option<String>,
    signed: Option<SignedEntitlement>,
    ent: Option<Entitlement>,
    last_validated: Option<i64>,
    last_seen_clock: Option<i64>,
    message: Option<String>,
}

pub struct LicenseManager {
    data_dir: PathBuf,
    test_mode: bool,
    st: Mutex<State>,
    cfg_override: Mutex<Option<LicenseConfig>>,
    server_url_setting: Mutex<String>,
    key: Mutex<Option<SigningKey>>,
    requests: std::sync::atomic::AtomicU64,
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

pub fn device_name() -> String {
    #[cfg(target_os = "macos")]
    {
        if let Ok(o) = std::process::Command::new("/usr/sbin/scutil").args(["--get", "ComputerName"]).output() {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if !s.is_empty() {
                return s;
            }
        }
    }
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "This computer".into())
}

pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

fn client_error_text(e: &ClientError) -> (String, String) {
    match e {
        ClientError::Network(_) => ("network".into(), "Couldn't reach the licence server. Check your internet connection and try again.".into()),
        ClientError::Server { code, message, .. } => (code.clone(), message.clone()),
    }
}

impl LicenseManager {
    pub fn new(data_dir: &Path, test_mode: bool) -> Self {
        LicenseManager {
            data_dir: data_dir.to_path_buf(),
            test_mode,
            st: Mutex::new(State { state: "unlicensed".into(), ..Default::default() }),
            cfg_override: Mutex::new(None),
            server_url_setting: Mutex::new(String::new()),
            key: Mutex::new(None),
            requests: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub fn config(&self) -> LicenseConfig {
        if let Some(c) = self.cfg_override.lock().unwrap().clone() {
            return c;
        }
        let mut c: LicenseConfig = serde_json::from_str(BUILD_CONFIG).unwrap_or_default();
        if let Ok(env) = std::env::var("XDM_LICENSE_SERVER") {
            if !env.is_empty() {
                c.server_url = env;
            }
        }
        let s = self.server_url_setting.lock().unwrap().clone();
        if !s.trim().is_empty() {
            c.server_url = s;
        }
        c
    }

    /// Used by the built-in self-test only (temporary data folder, in-process server).
    pub fn set_test_config(&self, cfg: LicenseConfig) {
        *self.cfg_override.lock().unwrap() = Some(cfg);
    }

    pub fn set_server_url(&self, url: &str) {
        *self.server_url_setting.lock().unwrap() = url.trim().to_string();
    }

    /// Is the licence system switched on in this build?
    pub fn enabled(&self) -> bool {
        self.config().license_system_enabled
    }

    /// Number of requests made to a licence server since start (0 in open-access mode).
    pub fn requests_made(&self) -> u64 {
        self.requests.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn client(&self) -> LicenseClient {
        self.requests.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        LicenseClient::new(self.config().server_url.trim_end_matches('/'))
    }

    // ---------------------------------------------------------------- device key

    fn secret_file(&self, name: &str) -> PathBuf {
        self.data_dir.join(format!("{name}.secret"))
    }

    fn store_secret(&self, name: &str, value: &str) -> Result<(), String> {
        if !self.test_mode {
            if let Ok(e) = keyring::Entry::new(KEYRING_SERVICE, name) {
                if e.set_password(value).is_ok() {
                    return Ok(());
                }
            }
        }
        // Fallback (no keychain available, or the isolated self-test): owner-only file.
        let p = self.secret_file(name);
        std::fs::write(&p, value).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    fn load_secret(&self, name: &str) -> Option<String> {
        if !self.test_mode {
            if let Ok(e) = keyring::Entry::new(KEYRING_SERVICE, name) {
                if let Ok(v) = e.get_password() {
                    return Some(v);
                }
            }
        }
        std::fs::read_to_string(self.secret_file(name)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    fn delete_secret(&self, name: &str) {
        if !self.test_mode {
            if let Ok(e) = keyring::Entry::new(KEYRING_SERVICE, name) {
                let _ = e.delete_credential();
            }
        }
        let _ = std::fs::remove_file(self.secret_file(name));
    }

    /// The device's Ed25519 key, created on first use and kept in the keychain.
    pub fn device_key(&self) -> SigningKey {
        if let Some(k) = self.key.lock().unwrap().clone() {
            return k;
        }
        let k = self
            .load_secret("device-signing-key")
            .and_then(|s| b64().decode(s).ok())
            .and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok())
            .map(|b| SigningKey::from_bytes(&b))
            .unwrap_or_else(|| {
                let k = SigningKey::generate(&mut rand::rngs::OsRng);
                let _ = self.store_secret("device-signing-key", &b64().encode(k.to_bytes()));
                k
            });
        *self.key.lock().unwrap() = Some(k.clone());
        k
    }

    pub fn device_id(&self) -> String {
        proto::device_id_from_public_key(&self.device_key().verifying_key())
    }

    // ---------------------------------------------------------------- state

    pub fn load(&self, db: &Db) {
        if let Ok(Some((activation_id, ent, state, last_validated, last_seen, message))) = db.load_license() {
            let signed: Option<SignedEntitlement> = ent.and_then(|e| serde_json::from_str(&e).ok());
            let mut st = self.st.lock().unwrap();
            st.activation_id = activation_id;
            st.state = state;
            st.last_validated = last_validated;
            st.last_seen_clock = last_seen;
            st.message = message;
            st.ent = None;
            if let Some(s) = &signed {
                match self.verify(s) {
                    Ok(e) => st.ent = Some(e),
                    Err(m) => {
                        st.state = "unlicensed".into();
                        st.message = Some(m);
                    }
                }
            }
            st.signed = signed;
        }
    }

    fn verify(&self, s: &SignedEntitlement) -> Result<Entitlement, String> {
        let cfg = self.config();
        if cfg.public_key.is_empty() {
            return Err("This copy of XDM has no licence server configured.".into());
        }
        let e = proto::verify_entitlement(&cfg.public_key, s).map_err(|_| "The licence data on this computer isn't valid. Activate again.".to_string())?;
        if e.device_id != self.device_id() {
            return Err("This licence belongs to a different device. Activate or transfer your licence.".into());
        }
        Ok(e)
    }

    fn persist(&self, db: &Db) {
        let st = self.st.lock().unwrap().clone();
        let ent = st.signed.as_ref().and_then(|s| serde_json::to_string(s).ok());
        let _ = db.save_license(st.activation_id.as_deref(), ent.as_deref(), &st.state, st.last_validated, st.last_seen_clock, st.message.as_deref());
    }

    fn accept(&self, db: &Db, s: SignedEntitlement) -> Result<(), String> {
        let e = self.verify(&s)?;
        {
            let mut st = self.st.lock().unwrap();
            st.activation_id = Some(e.activation_id.clone());
            st.ent = Some(e);
            st.signed = Some(s);
            st.state = "active".into();
            st.last_validated = Some(util::now());
            st.last_seen_clock = Some(util::now());
            st.message = None;
        }
        self.persist(db);
        Ok(())
    }

    fn set_state(&self, db: &Db, state: &str, message: &str, keep_activation: bool) {
        {
            let mut st = self.st.lock().unwrap();
            st.state = state.into();
            st.message = Some(message.into());
            if !keep_activation {
                st.activation_id = None;
                st.signed = None;
                st.ent = None;
            }
        }
        self.persist(db);
    }

    pub fn summary(&self) -> LicenseSummary {
        if !self.enabled() {
            // Open-access mode: nothing to check, nothing stored, no device key created.
            return LicenseSummary { state: "open".into(), licensed: true, device_name: device_name(), ..Default::default() };
        }
        let st = self.st.lock().unwrap().clone();
        let entitled = self.check(&st).is_ok();
        let mut state = st.state.clone();
        let mut message = st.message.clone();
        if state == "active" && !entitled {
            if let Err((s, m)) = self.check(&st) {
                state = s;
                message = Some(m);
            }
        }
        if self.config().public_key.is_empty() {
            state = "misconfigured".into();
            message = Some("This build has no licence server configured. See the licensing guide.".into());
        }
        LicenseSummary {
            state,
            licensed: entitled,
            license_type: st.ent.as_ref().map(|e| e.license_type.clone()),
            key_hint: st.ent.as_ref().map(|e| e.license_key_hint.clone()),
            device_name: device_name(),
            device_id: self.device_id(),
            license_expires_at: st.ent.as_ref().and_then(|e| e.license_expires_at),
            token_expires_at: st.ent.as_ref().map(|e| e.token_expires_at),
            last_validated: st.last_validated,
            message,
            server_url: self.config().server_url,
            features: st.ent.as_ref().map(|e| e.features.clone()).unwrap_or_default(),
        }
    }

    fn check(&self, st: &State) -> Result<(), (String, String)> {
        if st.state != "active" {
            return Err((st.state.clone(), st.message.clone().unwrap_or_else(|| "Activate a licence to download.".into())));
        }
        let Some(e) = &st.ent else {
            return Err(("unlicensed".into(), "Activate a licence to download.".into()));
        };
        let now = util::now();
        if let Some(seen) = st.last_seen_clock {
            if now + 3600 < seen {
                return Err(("needs_online".into(), "Your computer's clock looks wrong. Connect to the internet so XDM can verify your licence.".into()));
            }
        }
        if let Some(x) = e.license_expires_at {
            if now >= x {
                return Err(("expired".into(), "Your licence has expired. Renew it to keep downloading.".into()));
            }
        }
        if now >= e.token_expires_at {
            return Err(("needs_online".into(), "XDM needs to check your licence online. Connect to the internet and it will continue automatically.".into()));
        }
        Ok(())
    }

    pub fn require_entitled(&self) -> Result<(), String> {
        let cfg = self.config();
        if !cfg.license_system_enabled || !cfg.license_required {
            return Ok(());
        }
        let st = self.st.lock().unwrap().clone();
        if self.config().public_key.is_empty() {
            return Err("This copy of XDM has no licence server configured.".into());
        }
        self.check(&st).map_err(|(_, m)| m)
    }

    /// Remember the time we last saw, to notice the clock being wound back.
    pub fn touch_clock(&self, db: &Db) {
        if !self.enabled() {
            return;
        }
        let changed = {
            let mut st = self.st.lock().unwrap();
            let now = util::now();
            if st.last_seen_clock.map(|s| now > s + 600).unwrap_or(true) && st.last_seen_clock.map(|s| now >= s).unwrap_or(true) {
                st.last_seen_clock = Some(now);
                true
            } else {
                false
            }
        };
        if changed {
            self.persist(db);
        }
    }

    // ---------------------------------------------------------------- server calls

    pub async fn activate(&self, db: &Db, license_key: &str) -> Result<LicenseSummary, String> {
        if !self.enabled() {
            return Err("Licensing is switched off in this version of XDM, so every feature is already available without a key.".into());
        }
        let key = license_key.trim().to_ascii_uppercase();
        if !license_server::license_key_is_well_formed(&key) {
            return Err("That licence key isn't valid. Check for typos — keys look like XDMM-XXXXX-XXXXX-XXXXX-XXXXX.".into());
        }
        let req = ActivateRequest { license_key: key.clone(), device_name: device_name(), platform: platform(), app_version: env!("CARGO_PKG_VERSION").into() };
        match self.client().activate(&self.device_key(), &req).await {
            Ok(s) => {
                self.accept(db, s)?;
                let _ = self.store_secret("license-key", &key);
                Ok(self.summary())
            }
            Err(e) => Err(client_error_text(&e).1),
        }
    }

    pub async fn transfer(&self, db: &Db, license_key: &str, email: &str) -> Result<(LicenseSummary, Option<String>), String> {
        if !self.enabled() {
            return Err("Licensing is switched off in this version of XDM, so every feature is already available without a key.".into());
        }
        let key = license_key.trim().to_ascii_uppercase();
        if !license_server::license_key_is_well_formed(&key) {
            return Err("That licence key isn't valid. Check for typos.".into());
        }
        let req = TransferRequest { license_key: key.clone(), email: email.trim().into(), device_name: device_name(), platform: platform(), app_version: env!("CARGO_PKG_VERSION").into() };
        match self.client().transfer(&self.device_key(), &req).await {
            Ok(r) => {
                self.accept(db, r.entitlement)?;
                let _ = self.store_secret("license-key", &key);
                Ok((self.summary(), r.previous_device))
            }
            Err(e) => {
                let (_, m) = client_error_text(&e);
                Err(format!("License transfer failed: {m}"))
            }
        }
    }

    pub async fn start_trial(&self, db: &Db, email: Option<String>) -> Result<LicenseSummary, String> {
        let cfg = self.config();
        if !cfg.license_system_enabled || !cfg.free_trial_enabled {
            return Err("The free trial isn't active in this version of XDM; everything is already available.".into());
        }
        let req = TrialRequest { device_name: device_name(), platform: platform(), app_version: env!("CARGO_PKG_VERSION").into(), email };
        match self.client().start_trial(&self.device_key(), &req).await {
            Ok(r) => {
                self.accept(db, r.entitlement)?;
                let _ = self.store_secret("license-key", &r.license_key);
                Ok(self.summary())
            }
            Err(e) => Err(client_error_text(&e).1),
        }
    }

    /// Ask the server whether this activation is still ours. Handles transfer/revocation.
    pub async fn validate(&self, db: &Db) -> Result<LicenseSummary, String> {
        if !self.enabled() {
            return Ok(self.summary());
        }
        let Some(aid) = self.st.lock().unwrap().activation_id.clone() else {
            return Ok(self.summary());
        };
        match self.client().validate(&self.device_key(), &aid).await {
            Ok(s) => {
                self.accept(db, s)?;
                Ok(self.summary())
            }
            Err(ClientError::Network(_)) => {
                // Offline: keep the current entitlement until its short expiry.
                Ok(self.summary())
            }
            Err(ClientError::Server { code, message, .. }) => {
                let text = match code.as_str() {
                    "transferred" => "License Transferred. This licence is now active on another device, so downloads are turned off here. Activate a licence to continue.".to_string(),
                    "revoked" => "This licence was revoked. Contact support if you think this is a mistake.".to_string(),
                    "expired" => "Your licence has expired. Renew it to keep downloading.".to_string(),
                    "deactivated" => "This device was deactivated.".to_string(),
                    _ => message.clone(),
                };
                let state = match code.as_str() {
                    "transferred" | "revoked" | "expired" | "deactivated" => code.clone(),
                    _ => self.st.lock().unwrap().state.clone(),
                };
                let keep = !matches!(state.as_str(), "transferred" | "revoked" | "deactivated");
                self.set_state(db, &state, &text, keep);
                Ok(self.summary())
            }
        }
    }

    pub async fn deactivate(&self, db: &Db) -> Result<LicenseSummary, String> {
        if !self.enabled() {
            return Err("Licensing is switched off in this version of XDM, so every feature is already available without a key.".into());
        }
        let aid = self.st.lock().unwrap().activation_id.clone();
        if let Some(aid) = aid {
            if let Err(e) = self.client().deactivate(&self.device_key(), &aid).await {
                return Err(format!("Couldn't deactivate: {}", client_error_text(&e).1));
            }
        }
        self.set_state(db, "deactivated", "This device was deactivated. Your licence can now be activated on another device.", false);
        self.delete_secret("license-key");
        Ok(self.summary())
    }

    pub async fn history(&self) -> Result<Vec<proto::ActivationRecord>, String> {
        if !self.enabled() {
            return Ok(vec![]);
        }
        let Some(aid) = self.st.lock().unwrap().activation_id.clone() else { return Ok(vec![]) };
        self.client().history(&self.device_key(), &aid).await.map_err(|e| client_error_text(&e).1)
    }

    pub fn saved_key(&self) -> Option<String> {
        self.load_secret("license-key")
    }
}
