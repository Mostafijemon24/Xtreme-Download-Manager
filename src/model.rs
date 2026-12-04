//! Data types shared by the engine, the database and the interface.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Segment {
    pub idx: u32,
    pub start: u64,
    /// Inclusive end byte.
    pub end: u64,
    /// Bytes written from `start`.
    pub pos: u64,
    #[serde(default)]
    pub iface: Option<String>,
    #[serde(skip)]
    pub busy: bool,
}

impl Segment {
    pub fn len(&self) -> u64 {
        self.end + 1 - self.start
    }
    pub fn done(&self) -> bool {
        self.start + self.pos > self.end
    }
    pub fn remaining(&self) -> u64 {
        self.len().saturating_sub(self.pos)
    }
}

/// A download as the interface sees it. Runtime-only fields are filled from the
/// live state while a transfer runs.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Download {
    pub id: i64,
    pub url: String,
    pub final_url: Option<String>,
    pub file_name: String,
    pub save_dir: String,
    pub category: String,
    pub mime: Option<String>,
    pub size: Option<u64>,
    pub downloaded: u64,
    /// queued | downloading | paused | processing | verifying | completed | failed | cancelled
    pub status: String,
    pub error: Option<String>,
    pub resumable: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub sha256: Option<String>,
    pub created_at: i64,
    pub completed_at: Option<i64>,
    pub queue_id: Option<i64>,
    pub queue_pos: i64,
    /// "file" or "media"
    pub kind: String,
    pub media: Option<serde_json::Value>,
    pub referrer: Option<String>,
    pub user_agent: Option<String>,
    pub connections: u32,
    pub net_mode: Option<String>,
    pub magnet: Option<String>,
    pub torrent_path: Option<String>,
    pub info_hash: Option<String>,
    pub avg_speed: f64,
    pub peak_speed: f64,
    pub elapsed_ms: u64,
    /// pending | size_ok | verified | media_ok | failed
    pub verification: String,
    pub stage: Option<String>,
    pub stage_progress: Option<f64>,
    pub segments: Vec<Segment>,
    pub source: Option<String>,
    pub note: Option<String>,
    // Runtime only.
    #[serde(default)]
    pub speed: f64,
    #[serde(default)]
    pub eta_secs: Option<u64>,
    #[serde(default)]
    pub active_segments: u32,
    #[serde(default)]
    pub networks: Vec<String>,
}

impl Download {
    pub fn full_path(&self) -> std::path::PathBuf {
        std::path::Path::new(&self.save_dir).join(&self.file_name)
    }
    pub fn temp_path(&self) -> std::path::PathBuf {
        std::path::Path::new(&self.save_dir).join(format!(".{}.dpart", self.file_name))
    }
    pub fn is_active(&self) -> bool {
        matches!(self.status.as_str(), "downloading" | "processing" | "verifying")
    }
}

/// Secrets for one download that are kept in memory only (never written to disk).
#[derive(Clone, Debug, Default)]
pub struct Secrets {
    pub cookies: Option<String>,
    pub auth_user: Option<String>,
    pub auth_pass: Option<String>,
    pub extra_headers: Vec<(String, String)>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub download_dir: String,
    pub organize_by_category: bool,
    pub connections: u32,
    pub max_active: u32,
    pub max_retries: u32,
    pub speed_limit_kbps: u64,
    pub network_mode: String,
    pub mobile_limit_mb: u64,
    pub theme: String,
    pub density: String,
    pub notifications: bool,
    pub start_at_login: bool,
    pub auto_resume: bool,
    pub intercept_enabled: bool,
    pub intercept_min_size_kb: u64,
    pub intercept_extensions: Vec<String>,
    pub ffmpeg_path: String,
    pub auto_magnet: bool,
    pub magnet_trackers: Vec<String>,
    pub verify_media: bool,
    pub license_server_url: String,
    /// Per-server connection limits, like the original's exceptions list
    /// (registry key Software\\DownloadManager\\MCN\\<server>, IDMan.exe 0x731d24).
    pub server_limits: Vec<ServerLimit>,
    /// Open the download dialog by itself when the browser detects media (otherwise a notice).
    pub prompt_on_detect: bool,
    /// Location of a yt-dlp program to use instead of the copy XDM installs. Empty = automatic.
    pub ytdlp_path: String,
    /// Browser whose sign-in cookies yt-dlp may read for links added by hand
    /// (chrome, firefox, safari, edge, brave, chromium, opera, vivaldi). Empty = none.
    pub ytdlp_cookies_browser: String,
    /// Let a browser start XDM (in the background) when its extension connects and the
    /// app isn't open, so the two are connected with nothing to open by hand.
    pub browser_autostart: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ServerLimit {
    pub host: String,
    pub connections: u32,
}

impl Default for Settings {
    fn default() -> Self {
        let dl = dirs::download_dir()
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Downloads"))
            .join("XDM");
        #[cfg(target_os = "android")]
        let dl = crate::android::env().map(|e| e.download_dir.clone()).unwrap_or(dl);
        Settings {
            download_dir: dl.to_string_lossy().into(),
            organize_by_category: true,
            connections: crate::engine::DEFAULT_CONNECTIONS,
            max_active: 3,
            max_retries: 8,
            speed_limit_kbps: 0,
            network_mode: "automatic".into(),
            mobile_limit_mb: 2048,
            theme: "system".into(),
            density: "comfortable".into(),
            notifications: true,
            start_at_login: false,
            auto_resume: true,
            intercept_enabled: true,
            intercept_min_size_kb: 1024,
            intercept_extensions: "zip rar 7z tar gz bz2 xz iso dmg pkg exe msi deb rpm appimage apk mp4 mkv webm mov avi m4v mp3 m4a flac wav ogg opus pdf epub"
                .split(' ')
                .map(String::from)
                .collect(),
            ffmpeg_path: String::new(),
            auto_magnet: false,
            magnet_trackers: vec![],
            verify_media: true,
            license_server_url: String::new(),
            server_limits: vec![],
            prompt_on_detect: false,
            ytdlp_path: String::new(),
            ytdlp_cookies_browser: String::new(),
            browser_autostart: true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Schedule {
    pub enabled: bool,
    /// "HH:MM" local time.
    pub start: Option<String>,
    pub stop: Option<String>,
    /// 0 = Sunday ... 6 = Saturday. Empty = every day.
    pub days: Vec<u8>,
    /// "daily" | "weekly" | "once"
    pub repeat: String,
    pub once_date: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Queue {
    pub id: i64,
    pub name: String,
    pub priority: i64,
    pub max_concurrent: u32,
    pub sequential: bool,
    pub net_mode: Option<String>,
    pub schedule: Schedule,
    pub running: bool,
    pub last_started: Option<i64>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct BrowserStatus {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub host_registered: bool,
    pub connected: bool,
    pub last_seen: Option<i64>,
    pub extension_version: Option<String>,
    pub supported: bool,
    pub note: Option<String>,
}
