//! The application core: owns the database, live transfers, settings and services.

use crate::db::Db;
use crate::engine::{self, RunError};
use crate::license::LicenseManager;
use crate::model::{Download, Secrets, Settings};
use crate::net::NetManager;
use crate::util;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, PartialEq)]
pub enum RunMode {
    Normal,
    SelfTest(PathBuf),
    Screenshot(PathBuf),
}

impl RunMode {
    pub fn is_test(&self) -> bool {
        !matches!(self, RunMode::Normal)
    }
}

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum StopReason {
    None = 0,
    Pause = 1,
    Delete = 2,
    Shutdown = 3,
}

/// Live state of one running transfer.
pub struct Live {
    pub cancel: CancellationToken,
    pub stop: AtomicU8,
    pub segs: Mutex<Vec<crate::model::Segment>>,
    pub downloaded: AtomicU64,
    pub active_workers: AtomicU32,
    pub iface_bytes: Mutex<HashMap<String, (String, u64, u64)>>,
    pub started: Instant,
    pub base_elapsed_ms: u64,
    speed: Mutex<(u64, Instant, f64)>,
    note: Mutex<Option<String>>,
    throttle_start: Mutex<(Instant, u64)>,
}

impl Live {
    pub fn new(already: u64, base_elapsed_ms: u64) -> Self {
        Live {
            cancel: CancellationToken::new(),
            stop: AtomicU8::new(0),
            segs: Mutex::new(vec![]),
            downloaded: AtomicU64::new(already),
            active_workers: AtomicU32::new(0),
            iface_bytes: Mutex::new(HashMap::new()),
            started: Instant::now(),
            base_elapsed_ms,
            speed: Mutex::new((already, Instant::now(), 0.0)),
            note: Mutex::new(None),
            throttle_start: Mutex::new((Instant::now(), 0)),
        }
    }
    pub fn set_note(&self, n: String) {
        *self.note.lock().unwrap() = Some(n);
    }
    pub fn take_note(&self) -> Option<String> {
        self.note.lock().unwrap().take()
    }
    pub fn add_iface_bytes(&self, iface: &str, kind: &str, n: u64) {
        let mut m = self.iface_bytes.lock().unwrap();
        let e = m.entry(iface.to_string()).or_insert((kind.to_string(), 0, 0));
        e.1 += n;
        e.2 += n;
    }
    pub(crate) fn stop_reason(&self) -> StopReason {
        match self.stop.load(Ordering::Relaxed) {
            1 => StopReason::Pause,
            2 => StopReason::Delete,
            3 => StopReason::Shutdown,
            _ => StopReason::None,
        }
    }
    /// Measured speed (bytes/s) with light smoothing; called once per tick.
    fn sample_speed(&self) -> f64 {
        let now_b = self.downloaded.load(Ordering::Relaxed);
        let mut s = self.speed.lock().unwrap();
        let dt = s.1.elapsed().as_secs_f64();
        if dt < 0.2 {
            return s.2;
        }
        let inst = now_b.saturating_sub(s.0) as f64 / dt;
        s.2 = if s.2 == 0.0 { inst } else { s.2 * 0.5 + inst * 0.5 };
        s.0 = now_b;
        s.1 = Instant::now();
        s.2
    }
}

pub struct AppPaths {
    pub data_dir: PathBuf,
    pub resource_dir: Option<PathBuf>,
}

#[derive(Deserialize, Default, Clone, Debug)]
pub struct AddRequest {
    pub url: String,
    pub file_name: Option<String>,
    pub save_dir: Option<String>,
    pub connections: Option<u32>,
    pub queue_id: Option<i64>,
    #[serde(default = "yes")]
    pub start: bool,
    pub referrer: Option<String>,
    pub cookies: Option<String>,
    pub user_agent: Option<String>,
    pub auth_user: Option<String>,
    pub auth_pass: Option<String>,
    pub net_mode: Option<String>,
    pub source: Option<String>,
    pub size: Option<u64>,
    pub mime: Option<String>,
    pub media: Option<serde_json::Value>,
}
fn yes() -> bool {
    true
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Stats {
    pub active: usize,
    pub total_speed: f64,
    pub downloaded_today: u64,
    pub completed: usize,
    pub failed: usize,
}

pub struct Core {
    pub paths: AppPaths,
    pub db: Db,
    settings: RwLock<Settings>,
    downloads: Mutex<BTreeMap<i64, Download>>,
    live: Mutex<HashMap<i64, Arc<Live>>>,
    secrets: Mutex<HashMap<i64, Secrets>>,
    pub net: NetManager,
    pub license: LicenseManager,
    pub mode: RunMode,
    notifier: Mutex<Option<Box<dyn Fn(&str, &str) + Send + Sync>>>,
    emitter: Mutex<Option<Box<dyn Fn(&str, serde_json::Value) + Send + Sync>>>,
    pub analyses: Mutex<HashMap<String, crate::analysis::Analysis>>,
    pub test_env: Mutex<Option<serde_json::Value>>,
    /// Shown once in the window when startup had to recover from a problem.
    pub startup_notice: Mutex<Option<String>>,
    /// Real BitTorrent engine (started on first use).
    pub torrents: crate::torrents::TorrentManager,
    /// Media and files the browser extension detected recently (newest first).
    pub detections: Mutex<std::collections::VecDeque<serde_json::Value>>,
    mobile_cache: Mutex<(Option<Instant>, u64)>,
}

impl Core {
    pub fn open(paths: AppPaths, mode: RunMode) -> anyhow::Result<Arc<Self>> {
        std::fs::create_dir_all(&paths.data_dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&paths.data_dir, std::fs::Permissions::from_mode(0o700));
        }
        let db = Db::open(&paths.data_dir.join("xdm.sqlite"))?;
        let mut settings = db.load_settings()?;
        if mode.is_test() {
            settings.download_dir = paths.data_dir.join("Downloads").to_string_lossy().into();
            settings.notifications = false;
        }
        let mut map = BTreeMap::new();
        for d in db.load_downloads()? {
            map.insert(d.id, d);
        }
        let license = LicenseManager::new(&paths.data_dir, mode.is_test());
        let torrents = crate::torrents::TorrentManager::new(&paths.data_dir, mode.is_test());
        let core = Arc::new(Core {
            paths,
            db,
            settings: RwLock::new(settings),
            downloads: Mutex::new(map),
            live: Mutex::new(HashMap::new()),
            secrets: Mutex::new(HashMap::new()),
            net: NetManager::default(),
            license,
            mode,
            notifier: Mutex::new(None),
            emitter: Mutex::new(None),
            analyses: Mutex::new(HashMap::new()),
            test_env: Mutex::new(None),
            startup_notice: Mutex::new(None),
            torrents,
            detections: Mutex::new(Default::default()),
            mobile_cache: Mutex::new((None, 0)),
        });
        core.license.load(&core.db);
        core.recover();
        Ok(core)
    }

    pub fn set_notifier(&self, f: Box<dyn Fn(&str, &str) + Send + Sync>) {
        *self.notifier.lock().unwrap() = Some(f);
    }

    pub fn set_emitter(&self, f: Box<dyn Fn(&str, serde_json::Value) + Send + Sync>) {
        *self.emitter.lock().unwrap() = Some(f);
    }

    /// Send an event to the interface (e.g. a link arriving from the browser).
    pub fn emit(&self, name: &str, payload: serde_json::Value) {
        if let Some(f) = self.emitter.lock().unwrap().as_ref() {
            f(name, payload);
        }
    }

    pub fn notify(&self, title: &str, body: &str) {
        if !self.settings().notifications {
            return;
        }
        if let Some(f) = self.notifier.lock().unwrap().as_ref() {
            f(title, body);
        }
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    pub fn save_settings(&self, mut s: Settings) -> anyhow::Result<()> {
        s.connections = s.connections.clamp(1, 32);
        s.max_active = s.max_active.clamp(1, 20);
        s.max_retries = s.max_retries.clamp(0, 50);
        for l in s.server_limits.iter_mut() {
            l.connections = l.connections.clamp(1, 32);
            l.host = l.host.trim().to_ascii_lowercase();
        }
        s.server_limits.retain(|l| !l.host.is_empty());
        if s.download_dir.trim().is_empty() || !std::path::Path::new(&s.download_dir).is_absolute() {
            anyhow::bail!("Choose a full folder path for downloads.");
        }
        self.db.save_settings(&s)?;
        crate::ipc::write_host_prefs(&self.paths.data_dir, s.browser_autostart);
        *self.settings.write().unwrap() = s;
        Ok(())
    }

    /// After a crash or restart: anything that was running is resumable from its saved segments.
    fn recover(self: &Arc<Self>) {
        let mut map = self.downloads.lock().unwrap();
        for d in map.values_mut() {
            if matches!(d.status.as_str(), "downloading" | "processing" | "verifying") {
                d.status = if self.settings().auto_resume { "queued".into() } else { "paused".into() };
                d.note = Some("Restored after XDM restarted.".into());
                d.stage = None;
                let _ = self.db.save_download(d);
            }
        }
    }

    pub fn get(&self, id: i64) -> Option<Download> {
        self.downloads.lock().unwrap().get(&id).cloned()
    }

    pub fn all(&self) -> Vec<Download> {
        let live = self.live.lock().unwrap();
        let mut v: Vec<Download> = self.downloads.lock().unwrap().values().cloned().collect();
        for d in v.iter_mut() {
            if let Some(l) = live.get(&d.id) {
                d.active_segments = l.active_workers.load(Ordering::Relaxed);
                d.networks = l.iface_bytes.lock().unwrap().keys().cloned().collect();
            }
        }
        v
    }

    pub fn update<F: FnOnce(&mut Download)>(&self, id: i64, f: F) -> Option<Download> {
        let mut map = self.downloads.lock().unwrap();
        let d = map.get_mut(&id)?;
        f(d);
        let _ = self.db.save_download(d);
        Some(d.clone())
    }

    pub fn set_stage(&self, id: i64, stage: &str, progress: Option<f64>) {
        let mut map = self.downloads.lock().unwrap();
        if let Some(d) = map.get_mut(&id) {
            d.stage = Some(stage.to_string());
            d.stage_progress = progress;
        }
    }

    pub fn secrets_for(&self, id: i64) -> Secrets {
        self.secrets.lock().unwrap().get(&id).cloned().unwrap_or_default()
    }

    pub fn live_of(&self, id: i64) -> Option<Arc<Live>> {
        self.live.lock().unwrap().get(&id).cloned()
    }

    pub fn is_running(&self, id: i64) -> bool {
        self.live.lock().unwrap().contains_key(&id)
    }

    pub fn running_count(&self) -> usize {
        self.live.lock().unwrap().len()
    }

    /// Mobile data used this month vs the limit.
    pub fn mobile_limit_reached(&self) -> bool {
        let limit = self.settings().mobile_limit_mb * 1024 * 1024;
        if limit == 0 {
            return false;
        }
        let mut c = self.mobile_cache.lock().unwrap();
        if c.0.map(|t| t.elapsed().as_secs() > 2).unwrap_or(true) {
            c.1 = self.mobile_used_this_month();
            c.0 = Some(Instant::now());
        }
        c.1 >= limit
    }

    pub fn mobile_used_this_month(&self) -> u64 {
        let first = chrono::Local::now().format("%Y-%m-01").to_string();
        let flushed: u64 = self.db.usage_by_kind_since(&first).unwrap_or_default().into_iter().filter(|(k, _)| k == "mobile").map(|(_, b)| b).sum();
        let pending: u64 = self
            .live
            .lock()
            .unwrap()
            .values()
            .map(|l| l.iface_bytes.lock().unwrap().values().filter(|(k, _, _)| k == "mobile").map(|(_, p, _)| *p).sum::<u64>())
            .sum();
        flushed + pending
    }

    /// Optional speed limit (per download), as a simple pacing delay.
    pub async fn throttle(&self, live: &Live) {
        let limit = self.settings().speed_limit_kbps;
        if limit == 0 {
            return;
        }
        let wait = {
            let mut t = live.throttle_start.lock().unwrap();
            let now_b = live.downloaded.load(Ordering::Relaxed);
            if t.1 == 0 {
                *t = (Instant::now(), now_b.max(1));
            }
            let sent = now_b.saturating_sub(t.1) as f64;
            let expected = sent / (limit as f64 * 1024.0);
            let actual = t.0.elapsed().as_secs_f64();
            if expected > actual {
                Some(std::time::Duration::from_secs_f64((expected - actual).min(2.0)))
            } else {
                None
            }
        };
        if let Some(w) = wait {
            tokio::time::sleep(w).await;
        }
    }

    // ------------------------------------------------------------------ add / control

    /// Connections for a URL: the download's own count, capped by a per-server limit
    /// (exact host or any parent domain), as in the original's per-server exceptions.
    pub fn connections_for(&self, url: &str, requested: u32) -> u32 {
        let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase())).unwrap_or_default();
        let limit = self
            .settings()
            .server_limits
            .iter()
            .filter(|l| {
                let h = l.host.trim().trim_start_matches("*.").to_ascii_lowercase();
                !h.is_empty() && (host == h || host.ends_with(&format!(".{h}")))
            })
            .map(|l| l.connections.max(1))
            .min();
        // Built-in polite limits for public media archives that throttle many connections
        // (Wikimedia answers 429 Too Many Requests); a person's own rule always wins.
        let builtin = [("upload.wikimedia.org", 2u32), ("archive.org", 4)]
            .iter()
            .find(|(h, _)| host == *h || host.ends_with(&format!(".{h}")))
            .map(|(_, n)| *n);
        limit.or(builtin).map(|l| requested.min(l)).unwrap_or(requested).max(1)
    }

    pub fn find_duplicate(&self, url: &str) -> Option<Download> {
        self.downloads.lock().unwrap().values().find(|d| d.url == url && d.status != "cancelled").cloned()
    }

    pub fn default_dir_for(&self, category: &str) -> String {
        let s = self.settings();
        let base = PathBuf::from(&s.download_dir);
        if s.organize_by_category {
            base.join(util::category_folder(category)).to_string_lossy().into()
        } else {
            base.to_string_lossy().into()
        }
    }

    pub fn add(self: &Arc<Self>, req: AddRequest) -> Result<i64, String> {
        let parsed = url::Url::parse(req.url.trim()).map_err(|_| "That doesn't look like a valid web address. Check the link and try again.".to_string())?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(format!("{} links aren't supported. XDM downloads http and https links.", parsed.scheme().to_uppercase()));
        }
        let mut d = engine::new_download(parsed.as_str());
        let name = req.file_name.clone().map(|n| util::sanitize_file_name(&n)).or_else(|| util::filename_from_url(&parsed).map(|n| util::sanitize_file_name(&n))).unwrap_or_else(|| "download".into());
        d.file_name = name;
        d.mime = req.mime.clone();
        d.size = req.size;
        d.category = util::category_for(&d.file_name, d.mime.as_deref()).to_string();
        if let Some(m) = &req.media {
            d.kind = "media".into();
            d.media = Some(m.clone());
            if let Some(c) = m.get("category").and_then(|c| c.as_str()) {
                d.category = c.to_string();
            }
        }
        let dir = match &req.save_dir {
            Some(s) if !s.trim().is_empty() => {
                let p = PathBuf::from(s);
                if !p.is_absolute() {
                    return Err("Choose a full folder path.".into());
                }
                s.clone()
            }
            _ => self.default_dir_for(&d.category),
        };
        d.save_dir = dir;
        d.connections = req.connections.unwrap_or(self.settings().connections).clamp(1, 32);
        d.queue_id = req.queue_id;
        d.referrer = req.referrer.clone();
        d.user_agent = req.user_agent.clone();
        d.net_mode = req.net_mode.clone().filter(|m| !m.is_empty());
        d.source = req.source.clone();
        d.status = if req.start { "queued".into() } else { "paused".into() };
        if req.queue_id.is_some() && req.start {
            d.status = "queued".into();
        }
        d.queue_pos = util::now_ms() as i64;
        let id = self.db.insert_download(&d).map_err(|e| e.to_string())?;
        d.id = id;
        self.downloads.lock().unwrap().insert(id, d.clone());
        self.secrets.lock().unwrap().insert(
            id,
            Secrets { cookies: req.cookies.clone(), auth_user: req.auth_user.clone(), auth_pass: req.auth_pass.clone(), extra_headers: vec![] },
        );
        self.db.log_event("added", Some(id), &format!("Added {}", d.file_name));
        if req.start {
            self.dispatch();
        }
        Ok(id)
    }

    /// Start or resume. Requires an active licence.
    pub fn start(self: &Arc<Self>, id: i64) -> Result<(), String> {
        self.license.require_entitled()?;
        let d = self.get(id).ok_or("Download not found")?;
        if self.is_running(id) || d.status == "completed" {
            return Ok(());
        }
        let live = Arc::new(Live::new(d.downloaded, d.elapsed_ms));
        self.live.lock().unwrap().insert(id, live.clone());
        self.update(id, |x| {
            x.status = "downloading".into();
            x.error = None;
            x.stage = Some("Starting".into());
        });
        let me = self.clone();
        tokio::spawn(async move {
            let res = if me.get(id).map(|d| d.kind == "media").unwrap_or(false) {
                me.run_media(id, live.clone()).await
            } else {
                me.run_file(id, live.clone()).await
            };
            me.finish_run(id, live, res);
        });
        Ok(())
    }

    fn finish_run(self: &Arc<Self>, id: i64, live: Arc<Live>, res: Result<(), RunError>) {
        self.flush_live(id, &live);
        self.live.lock().unwrap().remove(&id);
        let reason = live.stop_reason();
        match res {
            Ok(()) => {
                let d = self.update(id, |x| {
                    x.status = "completed".into();
                    x.completed_at = Some(util::now());
                    x.stage = None;
                    x.stage_progress = None;
                    x.error = None;
                    if let Some(sz) = std::fs::metadata(x.full_path()).ok().map(|m| m.len()) {
                        x.size = Some(sz);
                        x.downloaded = sz;
                    }
                    x.segments.iter_mut().for_each(|s| s.busy = false);
                });
                if let Some(d) = d {
                    self.db.log_event("completed", Some(id), &format!("Completed {}", d.file_name));
                    self.notify("Download complete", &d.file_name);
                    if self.settings().auto_magnet && d.category == "video" {
                        let me = self.clone();
                        tokio::spawn(async move {
                            let _ = me.create_magnet(id, true).await;
                        });
                    }
                }
                self.secrets.lock().unwrap().remove(&id);
            }
            Err(RunError::Stopped) => match reason {
                StopReason::Delete => {}
                StopReason::Shutdown => {
                    self.update(id, |x| {
                        x.status = "queued".into();
                        x.stage = None;
                    });
                }
                _ => {
                    self.update(id, |x| {
                        x.status = "paused".into();
                        x.stage = None;
                    });
                }
            },
            Err(RunError::Failed(msg)) => {
                let d = self.update(id, |x| {
                    x.status = "failed".into();
                    x.error = Some(msg.clone());
                    x.stage = None;
                    x.stage_progress = None;
                });
                self.db.log_event("failed", Some(id), &msg);
                if let Some(d) = d {
                    self.notify("Download failed", &format!("{}: {msg}", d.file_name));
                }
            }
        }
    }

    pub fn pause(&self, id: i64) {
        if let Some(l) = self.live_of(id) {
            l.stop.store(StopReason::Pause as u8, Ordering::Relaxed);
            l.cancel.cancel();
        } else {
            self.update(id, |x| {
                if matches!(x.status.as_str(), "queued" | "failed") {
                    x.status = "paused".into();
                }
            });
        }
    }

    pub fn delete(&self, id: i64, delete_file: bool) -> Result<(), String> {
        if let Some(l) = self.live_of(id) {
            l.stop.store(StopReason::Delete as u8, Ordering::Relaxed);
            l.cancel.cancel();
        }
        let d = self.get(id).ok_or("Download not found")?;
        let _ = std::fs::remove_file(d.temp_path());
        for p in crate::media::temp_files(&d) {
            let _ = std::fs::remove_file(p);
        }
        if delete_file && d.status == "completed" {
            let p = d.full_path();
            if util::is_within(std::path::Path::new(&d.save_dir), &p) {
                let _ = std::fs::remove_file(p);
            }
        }
        self.downloads.lock().unwrap().remove(&id);
        self.secrets.lock().unwrap().remove(&id);
        self.db.delete_download(id).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn start_all(self: &Arc<Self>) -> Result<usize, String> {
        self.license.require_entitled()?;
        let ids: Vec<i64> = self.all().into_iter().filter(|d| matches!(d.status.as_str(), "paused" | "failed")).map(|d| d.id).collect();
        for &id in &ids {
            self.update(id, |x| x.status = "queued".into());
        }
        Ok(ids.len())
    }

    pub fn pause_all(&self) -> usize {
        let ids: Vec<i64> = self.all().into_iter().filter(|d| d.is_active() || d.status == "queued").map(|d| d.id).collect();
        for &id in &ids {
            self.pause(id);
        }
        ids.len()
    }

    pub fn shutdown(&self) {
        let lives: Vec<(i64, Arc<Live>)> = self.live.lock().unwrap().iter().map(|(k, v)| (*k, v.clone())).collect();
        for (id, l) in lives {
            l.stop.store(StopReason::Shutdown as u8, Ordering::Relaxed);
            l.cancel.cancel();
            self.flush_live(id, &l);
            self.update(id, |x| x.status = "queued".into());
        }
    }

    // ------------------------------------------------------------------ tick

    fn flush_live(&self, id: i64, live: &Live) {
        let usage: Vec<(String, String, u64)> = {
            let mut m = live.iface_bytes.lock().unwrap();
            m.iter_mut().map(|(k, v)| (k.clone(), v.0.clone(), std::mem::take(&mut v.1))).collect()
        };
        for (iface, kind, b) in usage {
            let _ = self.db.add_net_usage(id, &iface, &kind, b);
        }
        let segs = live.segs.lock().unwrap().clone();
        let dl = live.downloaded.load(Ordering::Relaxed);
        let elapsed = live.base_elapsed_ms + live.started.elapsed().as_millis() as u64;
        let mut map = self.downloads.lock().unwrap();
        if let Some(d) = map.get_mut(&id) {
            if !segs.is_empty() {
                d.segments = segs;
            }
            if d.kind == "file" || d.stage.as_deref() == Some("Downloading") {
                d.downloaded = dl;
            }
            d.elapsed_ms = elapsed;
            if elapsed > 0 && dl > 0 {
                d.avg_speed = dl as f64 / (elapsed as f64 / 1000.0);
            }
            let _ = self.db.save_download(d);
        }
    }

    /// Called ~twice a second: measure speeds and ETAs, persist progress every few ticks.
    pub fn tick(&self, persist: bool) {
        self.net.sample();
        let lives: Vec<(i64, Arc<Live>)> = self.live.lock().unwrap().iter().map(|(k, v)| (*k, v.clone())).collect();
        for (id, l) in lives {
            let speed = l.sample_speed();
            let note = l.take_note();
            let segs = l.segs.lock().unwrap().clone();
            {
                let mut map = self.downloads.lock().unwrap();
                if let Some(d) = map.get_mut(&id) {
                    let dl = l.downloaded.load(Ordering::Relaxed);
                    if d.kind == "file" || d.stage.as_deref() == Some("Downloading") {
                        d.downloaded = dl;
                    }
                    d.speed = speed;
                    if speed > d.peak_speed {
                        d.peak_speed = speed;
                    }
                    d.eta_secs = match (d.size, speed > 1.0) {
                        (Some(sz), true) if d.kind == "file" || d.stage.as_deref() == Some("Downloading") => Some(((sz.saturating_sub(dl)) as f64 / speed) as u64),
                        _ => None,
                    };
                    if !segs.is_empty() {
                        d.segments = segs;
                    }
                    if let Some(n) = note {
                        d.note = Some(n);
                    }
                }
            }
            if persist {
                self.flush_live(id, &l);
            }
        }
    }

    pub fn stats(&self) -> Stats {
        let all = self.all();
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let today_bytes: u64 = self.db.usage_by_kind_since(&today).unwrap_or_default().iter().map(|x| x.1).sum();
        Stats {
            active: all.iter().filter(|d| d.is_active()).count(),
            total_speed: all.iter().filter(|d| d.is_active()).map(|d| d.speed).sum(),
            downloaded_today: today_bytes,
            completed: all.iter().filter(|d| d.status == "completed").count(),
            failed: all.iter().filter(|d| d.status == "failed").count(),
        }
    }
}
