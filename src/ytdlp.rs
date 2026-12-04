//! The yt-dlp engine: video and audio from sites that don't publish plain media files
//! (YouTube, Vimeo, TikTok, Instagram, X, Twitch, SoundCloud and the other sites the
//! open-source yt-dlp project supports).
//!
//! XDM runs the official yt-dlp program as a separate process:
//! - `install` downloads the official release and checks it against the release's
//!   published SHA-256 list before it is ever run;
//! - `analyze` asks it what a link contains (formats, or the entries of a playlist);
//! - `fetch` downloads one chosen format into a hidden temporary file, which the normal
//!   media pipeline (FFmpeg plan → verify → SHA-256 → move into place) then finishes.
//!
//! DRM-protected formats are never offered and live streams are refused, as everywhere
//! else in XDM. Sign-in cookies are handed over in an owner-only file, never on the
//! command line.

use crate::analysis::{self, MediaInfo, Variant};
use crate::core::{Core, Live, StopReason};
use crate::engine::RunError;
use crate::media::{self, MediaInput};
use crate::model::{Download, Secrets, Settings};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncBufReadExt;

const RELEASE_BASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
const CHECKSUMS: &str = "SHA2-256SUMS";
/// Entries read from one playlist or channel.
pub const PLAYLIST_LIMIT: usize = 500;

/// Browsers yt-dlp can read sign-in cookies from.
pub const COOKIE_BROWSERS: [&str; 8] = ["chrome", "firefox", "safari", "edge", "brave", "chromium", "opera", "vivaldi"];

/// The official release file for this computer: (asset name, program name once installed,
/// whether the asset is a zipped folder).
fn release_asset() -> Option<(&'static str, &'static str, bool)> {
    if cfg!(target_os = "android") {
        // The official Python program itself; the Python that ships inside XDM runs it.
        Some(("yt-dlp", "yt-dlp", false))
    } else if cfg!(target_os = "macos") {
        // The folder build starts in a fraction of a second; the single-file build
        // unpacks itself on every start, which takes several seconds on macOS.
        Some(("yt-dlp_macos.zip", "yt-dlp_macos", true))
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some(("yt-dlp.exe", "yt-dlp.exe", false))
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        Some(("yt-dlp_arm64.exe", "yt-dlp.exe", false))
    } else if cfg!(all(target_os = "windows", target_arch = "x86")) {
        Some(("yt-dlp_x86.exe", "yt-dlp.exe", false))
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(("yt-dlp_linux", "yt-dlp", false))
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some(("yt-dlp_linux_aarch64", "yt-dlp", false))
    } else {
        None
    }
}

fn tools_root(data_dir: &Path) -> PathBuf {
    data_dir.join("tools")
}

/// Where XDM keeps its own copy of yt-dlp.
pub fn managed_path(data_dir: &Path) -> Option<PathBuf> {
    release_asset().map(|(_, program, _)| tools_root(data_dir).join("yt-dlp").join(program))
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = vec![];
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    for d in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        dirs.push(PathBuf::from(d));
    }
    if let Some(home) = dirs::home_dir() {
        for d in [".deno/bin", ".bun/bin", ".volta/bin", ".local/bin"] {
            dirs.push(home.join(d));
        }
        // Node installed with nvm: newest version first.
        if let Ok(rd) = std::fs::read_dir(home.join(".nvm/versions/node")) {
            let mut versions: Vec<(Vec<u32>, PathBuf)> = rd
                .filter_map(|e| e.ok())
                .map(|e| (e.file_name().to_string_lossy().trim_start_matches('v').split('.').filter_map(|p| p.parse().ok()).collect(), e.path().join("bin")))
                .collect();
            versions.sort_by(|a, b| b.0.cmp(&a.0));
            dirs.extend(versions.into_iter().map(|v| v.1));
        }
    }
    dirs
}

/// The yt-dlp program to use: the person's own choice, then XDM's copy, then one found
/// on the computer. During self-tests only an explicitly set or XDM-installed copy counts,
/// so test results don't depend on what happens to be installed.
pub fn find(core: &Core) -> Option<PathBuf> {
    let s = core.settings();
    let custom = s.ytdlp_path.trim();
    if !custom.is_empty() {
        let p = PathBuf::from(custom);
        if p.is_file() {
            return Some(p);
        }
        if p.is_dir() {
            for n in ["yt-dlp", "yt-dlp_macos", "yt-dlp_linux"] {
                let c = p.join(exe(n));
                if c.is_file() {
                    return Some(c);
                }
            }
        }
    }
    if let Some(p) = managed_path(&core.paths.data_dir).filter(|p| p.is_file()) {
        return Some(p);
    }
    if core.mode.is_test() || cfg!(target_os = "android") {
        return None;
    }
    search_dirs().into_iter().map(|d| d.join(exe("yt-dlp"))).find(|p| p.is_file())
}

/// A JavaScript runtime for yt-dlp (YouTube needs one for all formats): name and location.
pub fn js_runtime() -> Option<(&'static str, PathBuf)> {
    #[cfg(target_os = "android")]
    return crate::android::tools().and_then(|t| t.qjs).map(|p| ("quickjs", p));
    #[cfg(not(target_os = "android"))]
    js_runtime_on_computer()
}

#[cfg(not(target_os = "android"))]
fn js_runtime_on_computer() -> Option<(&'static str, PathBuf)> {
    let dirs = search_dirs();
    for name in ["deno", "node", "bun"] {
        if let Some(p) = dirs.iter().map(|d| d.join(exe(name))).find(|p| p.is_file()) {
            return Some((name, p));
        }
    }
    None
}

fn command(bin: &Path) -> tokio::process::Command {
    // Android: yt-dlp is a Python program, run by the Python that ships inside XDM. If
    // that isn't unpacked yet the start fails and the caller reports it.
    #[cfg(target_os = "android")]
    let mut c = {
        let python = crate::android::tools().map(|t| t.python).unwrap_or_else(|| PathBuf::from("libpython.so"));
        let mut c = tokio::process::Command::new(python);
        c.arg(bin);
        c
    };
    #[cfg(not(target_os = "android"))]
    let mut c = tokio::process::Command::new(bin);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    // Its own process group, so helpers it starts (FFmpeg) stop with it.
    #[cfg(unix)]
    c.process_group(0);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    c
}

/// Stop yt-dlp and everything it started. Partial files stay on disk for resuming.
async fn stop_tree(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SAFETY: plain signal calls on a process group this app created.
        unsafe {
            libc::killpg(pid as i32, libc::SIGTERM);
        }
        let _ = tokio::time::timeout(Duration::from_secs(4), child.wait()).await;
        unsafe {
            libc::killpg(pid as i32, libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    if let Some(pid) = child.id() {
        let mut k = std::process::Command::new("taskkill");
        k.args(["/PID", &pid.to_string(), "/T", "/F"]);
        std::os::windows::process::CommandExt::creation_flags(&mut k, 0x0800_0000);
        let _ = k.output();
    }
    let _ = child.kill().await;
}

// ---------------------------------------------------------------- status and install

#[derive(Serialize, Clone, Debug, Default)]
pub struct Status {
    pub path: Option<String>,
    pub version: Option<String>,
    /// True when the copy in use is the one XDM installed.
    pub managed: bool,
    pub can_install: bool,
    pub installing: bool,
    /// 0..1 while the release is being downloaded.
    pub progress: Option<f64>,
    pub js_runtime: Option<String>,
    pub cookie_browsers: Vec<&'static str>,
}

static INSTALLING: AtomicBool = AtomicBool::new(false);
static INSTALL_DONE: AtomicU64 = AtomicU64::new(0);
static INSTALL_TOTAL: AtomicU64 = AtomicU64::new(0);
static VERSION_CACHE: Mutex<Option<(PathBuf, Option<std::time::SystemTime>, String)>> = Mutex::new(None);

async fn version_of(bin: &Path) -> Option<String> {
    let mtime = std::fs::metadata(bin).and_then(|m| m.modified()).ok();
    if let Some((p, t, v)) = VERSION_CACHE.lock().unwrap().as_ref() {
        if p == bin && *t == mtime {
            return Some(v.clone());
        }
    }
    let mut cmd = command(bin);
    cmd.arg("--version");
    let out = tokio::time::timeout(Duration::from_secs(90), cmd.output()).await.ok()?.ok()?;
    if !out.status.success() {
        return None;
    }
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if v.is_empty() {
        return None;
    }
    *VERSION_CACHE.lock().unwrap() = Some((bin.to_path_buf(), mtime, v.clone()));
    Some(v)
}

pub async fn status(core: &Core) -> Status {
    let bin = find(core);
    let version = match &bin {
        Some(b) => version_of(b).await,
        None => None,
    };
    let installing = INSTALLING.load(Ordering::Relaxed);
    let total = INSTALL_TOTAL.load(Ordering::Relaxed);
    Status {
        managed: bin.is_some() && bin == managed_path(&core.paths.data_dir),
        path: bin.map(|b| b.to_string_lossy().to_string()),
        version,
        can_install: release_asset().is_some(),
        installing,
        progress: (installing && total > 0).then(|| (INSTALL_DONE.load(Ordering::Relaxed) as f64 / total as f64).clamp(0.0, 1.0)),
        js_runtime: js_runtime().map(|(n, p)| format!("{n} ({})", p.display())),
        cookie_browsers: if cfg!(target_os = "android") { vec![] } else { COOKIE_BROWSERS.to_vec() },
    }
}

/// The SHA-256 the release's own checksum list states for one asset.
fn checksum_for(list: &str, asset: &str) -> Option<String> {
    list.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        let hash = it.next()?;
        let name = it.next()?.trim_start_matches('*');
        (name == asset && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
    })
}

struct InstallGuard;
impl Drop for InstallGuard {
    fn drop(&mut self) {
        INSTALLING.store(false, Ordering::Relaxed);
    }
}

/// Download the official yt-dlp release, verify it against the release's SHA-256 list,
/// and put it in XDM's tools folder. Also used to update an installed copy.
pub async fn install(core: &Arc<Core>) -> Result<Status, String> {
    let (asset, program, zipped) = release_asset().ok_or("There's no official yt-dlp build for this kind of computer. Install yt-dlp yourself and set its location in Settings.")?;
    if core.all().iter().any(|d| d.is_active() && d.source.as_deref() == Some("media:ytdlp")) {
        return Err("Pause the video downloads that are running, then update yt-dlp.".into());
    }
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("yt-dlp is already being installed.".into());
    }
    let _guard = InstallGuard;
    INSTALL_DONE.store(0, Ordering::Relaxed);
    INSTALL_TOTAL.store(0, Ordering::Relaxed);
    let root = tools_root(&core.paths.data_dir);
    std::fs::create_dir_all(&root).map_err(|e| format!("Couldn't create the tools folder: {e}"))?;
    let client = core.net.client_for(None);
    let fail = |what: &str, e: String| format!("Couldn't download yt-dlp ({what}): {e}");

    // 1) The release's checksum list.
    let sums = client
        .get(format!("{RELEASE_BASE}/{CHECKSUMS}"))
        .send()
        .await
        .map_err(|e| fail("checksum list", crate::engine::friendly_reqwest_error(&e)))?
        .error_for_status()
        .map_err(|e| fail("checksum list", e.to_string()))?
        .text()
        .await
        .map_err(|e| fail("checksum list", e.to_string()))?;
    let expected = checksum_for(&sums, asset).ok_or_else(|| format!("The yt-dlp release doesn't list a checksum for {asset}, so it wasn't installed."))?;

    // 2) The program itself, hashed while it downloads.
    let tmp = root.join(format!("{asset}.download"));
    let resp = client
        .get(format!("{RELEASE_BASE}/{asset}"))
        .send()
        .await
        .map_err(|e| fail(asset, crate::engine::friendly_reqwest_error(&e)))?
        .error_for_status()
        .map_err(|e| fail(asset, e.to_string()))?;
    INSTALL_TOTAL.store(resp.content_length().unwrap_or(0), Ordering::Relaxed);
    let actual = {
        use futures_util::StreamExt;
        use sha2::Digest;
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp).map_err(|e| format!("Couldn't write to the tools folder: {e}"))?;
        let mut hasher = sha2::Sha256::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(c) => c,
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(fail(asset, crate::engine::friendly_reqwest_error(&e)));
                }
            };
            hasher.update(&chunk);
            if let Err(e) = file.write_all(&chunk) {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("Couldn't write to the tools folder: {e}"));
            }
            INSTALL_DONE.fetch_add(chunk.len() as u64, Ordering::Relaxed);
        }
        hex::encode(hasher.finalize())
    };
    if actual != expected {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("The downloaded yt-dlp didn't match the release's checksum, so it was discarded (expected {expected}, got {actual})."));
    }

    // 3) Unpack into a staging folder, then swap it in.
    let staging = root.join("yt-dlp.new");
    let live = root.join("yt-dlp");
    let old = root.join("yt-dlp.old");
    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_dir_all(&old);
    std::fs::create_dir_all(&staging).map_err(|e| format!("Couldn't create the tools folder: {e}"))?;
    if zipped {
        let (t, s) = (tmp.clone(), staging.clone());
        let unpacked = tokio::task::spawn_blocking(move || unzip(&t, &s)).await.map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&tmp);
        if let Err(e) = unpacked {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(format!("Couldn't unpack yt-dlp: {e}"));
        }
    } else {
        std::fs::rename(&tmp, staging.join(program)).map_err(|e| format!("Couldn't move yt-dlp into place: {e}"))?;
    }
    let bin = staging.join(program);
    if !bin.is_file() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err("The yt-dlp release didn't contain the expected program.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755));
    }
    if live.exists() {
        std::fs::rename(&live, &old).map_err(|e| format!("Couldn't replace the installed yt-dlp: {e}"))?;
    }
    if let Err(e) = std::fs::rename(&staging, &live) {
        let _ = std::fs::rename(&old, &live);
        return Err(format!("Couldn't move yt-dlp into place: {e}"));
    }
    let _ = std::fs::remove_dir_all(&old);
    *VERSION_CACHE.lock().unwrap() = None;

    // 4) It must actually run.
    let bin = live.join(program);
    let Some(version) = version_of(&bin).await else {
        return Err("yt-dlp was installed but didn't start. Check the XDM log, or install yt-dlp yourself and set its location in Settings.".into());
    };
    crate::startup::log_line(&format!("yt-dlp {version} installed at {} (sha256 {actual})", bin.display()));
    core.db.log_event("tool", None, &format!("yt-dlp {version} installed (checksum verified)"));
    drop(_guard);
    Ok(status(core).await)
}

fn unzip(zip: &Path, dest: &Path) -> Result<(), String> {
    let run = |prog: &str, args: &[&std::ffi::OsStr]| -> Result<(), String> {
        let mut c = std::process::Command::new(prog);
        c.args(args);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
        let out = c.output().map_err(|e| format!("{prog}: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!("{prog}: {}", String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("failed")))
        }
    };
    let (z, d) = (zip.as_os_str(), dest.as_os_str());
    if cfg!(target_os = "macos") {
        run("/usr/bin/ditto", &["-x".as_ref(), "-k".as_ref(), z, d]).or_else(|_| run("/usr/bin/unzip", &["-q".as_ref(), "-o".as_ref(), z, "-d".as_ref(), d]))
    } else if cfg!(windows) {
        run("tar", &["-xf".as_ref(), z, "-C".as_ref(), d])
    } else {
        run("unzip", &["-q".as_ref(), "-o".as_ref(), z, "-d".as_ref(), d])
    }
}

// ---------------------------------------------------------------- shared options

/// A cookie file that is deleted when the run that used it ends.
struct CookieFile(PathBuf);
impl Drop for CookieFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The domain a browser's cookies for `host` are scoped to, in cookie-file form.
fn cookie_domain(host: &str) -> (String, bool) {
    let h = host.trim_start_matches("www.").trim_start_matches("m.");
    if h.parse::<std::net::IpAddr>().is_ok() || !h.contains('.') {
        return (h.to_string(), false);
    }
    let labels: Vec<&str> = h.split('.').collect();
    let n = labels.len();
    // Country-code second-level names such as example.co.uk or example.com.br keep three labels.
    let keep = if n >= 3 && labels[n - 1].len() == 2 && matches!(labels[n - 2], "co" | "com" | "net" | "org" | "gov" | "edu" | "ac" | "or" | "ne" | "go") { 3 } else { 2 };
    (format!(".{}", labels[n.saturating_sub(keep)..].join(".")), true)
}

/// Turn a browser "Cookie:" header into the cookie-file text yt-dlp reads.
fn cookie_file_text(url: &str, header: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    let (domain, sub) = cookie_domain(u.host_str()?);
    let secure = if u.scheme() == "https" { "TRUE" } else { "FALSE" };
    let expires = crate::util::now() + 86_400;
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    let mut any = false;
    for pair in header.split(';') {
        let Some((name, value)) = pair.trim().split_once('=') else { continue };
        let (name, value) = (name.trim(), value.trim());
        if name.is_empty() || name.chars().chain(value.chars()).any(|c| c.is_control()) {
            continue;
        }
        out.push_str(&format!("{domain}\t{}\t/\t{secure}\t{expires}\t{name}\t{value}\n", if sub { "TRUE" } else { "FALSE" }));
        any = true;
    }
    any.then_some(out)
}

fn write_cookie_file(data_dir: &Path, url: &str, header: &str) -> Option<CookieFile> {
    let text = cookie_file_text(url, header)?;
    let dir = data_dir.join("tmp");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("cookies-{}.txt", uuid::Uuid::new_v4()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&path).ok()?;
    std::io::Write::write_all(&mut f, text.as_bytes()).ok()?;
    Some(CookieFile(path))
}

/// Options every yt-dlp run gets: no personal config file, FFmpeg and the JavaScript
/// runtime by full path (apps started from the Dock don't see the shell's PATH), and
/// sign-in cookies — the ones the browser extension sent, else the chosen browser's.
fn common_args(core: &Core, settings: &Settings, url: &str, cookies: Option<&str>, referrer: Option<&str>) -> (Vec<String>, Option<CookieFile>) {
    let mut a: Vec<String> = ["--ignore-config", "--no-playlist", "--encoding", "utf-8", "--color", "never", "--socket-timeout", "30"].iter().map(|s| s.to_string()).collect();
    if let Some(ff) = media::ffmpeg_path(settings) {
        a.extend(["--ffmpeg-location".into(), ff.to_string_lossy().to_string()]);
    }
    if let Some((name, path)) = js_runtime() {
        a.extend(["--js-runtimes".into(), format!("{name}:{}", path.display())]);
    }
    let mut file = None;
    if let Some(f) = cookies.filter(|c| !c.trim().is_empty()).and_then(|c| write_cookie_file(&core.paths.data_dir, url, c)) {
        a.extend(["--cookies".into(), f.0.to_string_lossy().to_string()]);
        file = Some(f);
    } else {
        let b = settings.ytdlp_cookies_browser.trim().to_ascii_lowercase();
        if COOKIE_BROWSERS.contains(&b.as_str()) {
            a.extend(["--cookies-from-browser".into(), b]);
        }
    }
    if let Some(r) = referrer.filter(|r| !r.is_empty() && *r != url && (r.starts_with("http://") || r.starts_with("https://"))) {
        a.extend(["--add-headers".into(), format!("Referer:{r}")]);
    }
    (a, file)
}

/// yt-dlp's last error line, in words that tell the person what to do.
fn friendly_error(stderr: &str) -> String {
    let raw = stderr.lines().rev().find(|l| l.trim_start().starts_with("ERROR:")).or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty())).unwrap_or("unknown error");
    let msg = raw.trim().trim_start_matches("ERROR:").trim();
    let low = msg.to_ascii_lowercase();
    if low.contains("drm") {
        return "This media is protected with DRM. XDM doesn't bypass copy protection.".into();
    }
    if low.contains("not a bot") {
        return "The site is asking for a sign-in to confirm you're not a bot. This happens when many requests come from one network, and usually passes after some hours. To download now, send the link from your signed-in browser with the XDM extension, or choose your browser under Settings → Video & audio → Sign-in.".into();
    }
    if low.contains("http error 429") || low.contains("too many requests") {
        return "The site is limiting requests right now (HTTP 429). Try again in a few minutes.".into();
    }
    if low.contains("sign in") || low.contains("log in") || low.contains("login") || low.contains("private") || low.contains("members-only") || low.contains("members only") || low.contains("cookies") || low.contains("authentication") || low.contains("registered users") {
        return format!("{msg} — This needs your sign-in. Send the link from your signed-in browser with the XDM extension, or choose your browser under Settings → Video & audio → Sign-in.");
    }
    format!("yt-dlp couldn't get this media: {msg}")
}

// ---------------------------------------------------------------- analysis

#[derive(Serialize, Clone, Debug, Default)]
pub struct PlaylistEntry {
    pub index: usize,
    pub title: String,
    /// What yt-dlp is given to read this item. Usually a web address; some sites hand out
    /// their own short form instead (`audius:aNzxr`), which only yt-dlp understands.
    pub url: String,
    /// The web address XDM records for the download.
    pub page: String,
    pub duration: Option<f64>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct PlaylistInfo {
    pub title: Option<String>,
    pub uploader: Option<String>,
    pub provider: String,
    /// True when the list was cut at `PLAYLIST_LIMIT`.
    pub truncated: bool,
    pub entries: Vec<PlaylistEntry>,
}

pub enum Found {
    Media(MediaInfo),
    Playlist(PlaylistInfo),
}

pub enum YtError {
    /// yt-dlp has no way to read this address.
    Unsupported,
    Failed(String),
}

/// Ask yt-dlp what a link contains.
///
/// With `dedicated_only`, only yt-dlp's site-specific extractors are tried (not its
/// generic page scanner), and a link none of them knows comes back as `Unsupported`
/// at once, without contacting the site.
pub async fn analyze(core: &Core, bin: &Path, url: &str, cookies: Option<&str>, referrer: Option<&str>, dedicated_only: bool) -> Result<Found, YtError> {
    let settings = core.settings();
    let (mut args, _cookie_file) = common_args(core, &settings, url, cookies, referrer);
    if dedicated_only {
        args.extend(["--use-extractors".into(), "default,-generic".into()]);
    }
    args.extend(["--dump-single-json", "--flat-playlist", "--no-warnings", "--playlist-end"].iter().map(|s| s.to_string()));
    args.push((PLAYLIST_LIMIT + 1).to_string());
    args.extend(["--".into(), url.to_string()]);
    let mut child = command(bin).args(&args).spawn().map_err(|e| YtError::Failed(format!("Couldn't start yt-dlp: {e}")))?;
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out_task = tokio::spawn(async move {
        let mut b = Vec::new();
        let _ = tokio::io::AsyncReadExt::read_to_end(&mut stdout, &mut b).await;
        b
    });
    let err_task = tokio::spawn(async move {
        let mut s = String::new();
        let _ = tokio::io::AsyncReadExt::read_to_string(&mut stderr, &mut s).await;
        s
    });
    let status = match tokio::time::timeout(Duration::from_secs(150), child.wait()).await {
        Ok(s) => s.map_err(|e| YtError::Failed(e.to_string()))?,
        Err(_) => {
            stop_tree(&mut child).await;
            return Err(YtError::Failed("Reading this link with yt-dlp took too long. Try again.".into()));
        }
    };
    let body = out_task.await.unwrap_or_default();
    let errtext = err_task.await.unwrap_or_default();
    if !status.success() {
        if errtext.contains("Unsupported URL") || errtext.contains("No suitable extractor") {
            return Err(YtError::Unsupported);
        }
        return Err(YtError::Failed(friendly_error(&errtext)));
    }
    let v: Value = serde_json::from_slice(&body).map_err(|_| YtError::Failed("yt-dlp returned an answer XDM couldn't read. Update yt-dlp in Settings → Video & audio.".into()))?;
    let provider = v["webpage_url_domain"].as_str().or(v["extractor_key"].as_str()).unwrap_or("yt-dlp").to_string();
    if v["_type"].as_str() == Some("playlist") {
        let mut info = playlist_from_info(&v, v["webpage_url"].as_str().filter(|u| u.starts_with("http")).unwrap_or(url));
        info.provider = provider;
        if info.entries.is_empty() {
            let listed = v["entries"].as_array().map(|e| e.len()).unwrap_or(0);
            return Err(YtError::Failed(if listed == 0 {
                "This list is empty: the site returned no items for it. It may have been emptied or removed, or it may only show its items when you are signed in.".into()
            } else {
                "This list has no videos XDM can read.".into()
            }));
        }
        return Ok(Found::Playlist(info));
    }
    if v["is_live"].as_bool() == Some(true) || matches!(v["live_status"].as_str(), Some("is_live" | "is_upcoming")) {
        return Err(YtError::Failed("This is a live stream. XDM downloads finished recordings only.".into()));
    }
    let page = v["webpage_url"].as_str().filter(|u| u.starts_with("http")).unwrap_or(url);
    let ffmpeg = media::ffmpeg_path(&settings);
    let variants = variants_from_info(&v, page, ffmpeg.as_deref())?;
    Ok(Found::Media(MediaInfo {
        title: v["title"].as_str().map(String::from),
        thumbnail: v["thumbnail"].as_str().filter(|t| t.starts_with("http")).map(String::from),
        duration: v["duration"].as_f64().filter(|d| *d > 0.0),
        adapter: "ytdlp".into(),
        provider,
        has_separate_audio: variants.iter().any(|x| x.separate_audio),
        has_combined: variants.iter().any(|x| x.kind == "av" && !x.separate_audio),
        variants,
    }))
}

/// A site's own short address for one item (`cbcplayer:1.3928537`), as yt-dlp lists them
/// for some sites instead of web addresses. Only yt-dlp can read these, and only the
/// extractor named beside it; anything that could point at this computer is refused.
fn is_extractor_address(u: &str, entry: &Value) -> bool {
    let Some((scheme, rest)) = u.split_once(':') else { return false };
    entry["ie_key"].as_str().is_some()
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.' | '_'))
        && !matches!(scheme.to_ascii_lowercase().as_str(), "file" | "data" | "javascript" | "ftp" | "http" | "https")
        && !rest.is_empty()
        && !rest.starts_with('/')
        && rest.len() < 500
        && !rest.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Keep letters, digits and a few safe marks; everything else becomes "-".
fn urlencoding_light(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' }).collect()
}

fn playlist_from_info(v: &Value, list_url: &str) -> PlaylistInfo {
    let mut info = PlaylistInfo { title: v["title"].as_str().map(String::from), uploader: v["uploader"].as_str().or(v["channel"].as_str()).map(String::from), ..Default::default() };
    let web = |u: &&str| u.starts_with("http://") || u.starts_with("https://");
    for e in v["entries"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        let Some(u) = e["url"].as_str().filter(|u| web(u) || is_extractor_address(u, e)).or(e["webpage_url"].as_str().filter(web)) else { continue };
        // Each download is recorded under a web address. An item without one of its own
        // gets the list's address with the item's name after "#".
        let page = if web(&u) {
            u.to_string()
        } else {
            e["webpage_url"].as_str().filter(web).map(String::from).unwrap_or_else(|| format!("{}#item={}", list_url.split('#').next().unwrap_or(list_url), urlencoding_light(e["id"].as_str().unwrap_or(u))))
        };
        if info.entries.len() >= PLAYLIST_LIMIT {
            info.truncated = true;
            break;
        }
        info.entries.push(PlaylistEntry {
            index: info.entries.len(),
            title: e["title"].as_str().filter(|t| !t.trim().is_empty()).or(e["id"].as_str()).unwrap_or("Untitled").to_string(),
            url: u.to_string(),
            page,
            duration: e["duration"].as_f64().filter(|d| *d > 0.0),
        });
    }
    info
}

struct Fmt {
    id: String,
    ext: String,
    vcodec: Option<String>,
    acodec: Option<String>,
    has_v: bool,
    has_a: bool,
    width: Option<u32>,
    height: Option<u32>,
    fps: f64,
    /// Total bitrate in kbit/s.
    tbr: f64,
    size: Option<u64>,
    /// Plain https file (resumes and splits well) rather than a segmented stream.
    direct: bool,
    lang_pref: i64,
    hdr: bool,
    /// The site didn't say which codecs this format holds, so they are assumed.
    guessed: bool,
}

fn parse_format(f: &Value) -> Option<Fmt> {
    let id = f["format_id"].as_str()?.to_string();
    let ext = f["ext"].as_str().unwrap_or("").to_string();
    let note = f["format_note"].as_str().unwrap_or("").to_ascii_lowercase();
    if ext == "mhtml" || note.contains("storyboard") || f["has_drm"].as_bool() == Some(true) || note.contains("drc") || id.ends_with("-drc") {
        return None;
    }
    let codec = |k: &str| f[k].as_str().map(|c| c.to_ascii_lowercase());
    let (vc, ac) = (codec("vcodec"), codec("acodec"));
    let height = f["height"].as_u64().map(|x| x as u32).filter(|h| *h > 0);
    let audio_file = crate::util::category_for_ext(&ext) == "audio";
    let has_v = match vc.as_deref() {
        Some("none") => false,
        Some(_) => true,
        // Not stated. yt-dlp's own `video_ext` can't settle it (it is filled in from the
        // file extension), so: a picture size means video, a sound-file extension or
        // "audio only" means sound.
        None => height.is_some() || (!audio_file && f["resolution"].as_str() != Some("audio only")),
    };
    let has_a = match ac.as_deref() {
        Some("none") => false,
        Some(_) => true,
        // Not stated: a video format is taken to carry its sound, as yt-dlp itself does.
        None => true,
    };
    if !has_v && !has_a {
        return None;
    }
    let guessed = (has_v && vc.is_none()) || (has_a && !has_v && ac.is_none());
    let known = |c: Option<String>| c.filter(|c| c != "none").map(|c| media::norm_codec_pub(&c));
    let protocol = f["protocol"].as_str().unwrap_or("");
    Some(Fmt {
        id,
        ext,
        vcodec: has_v.then(|| known(vc).unwrap_or_else(|| "h264".into())),
        acodec: has_a.then(|| known(ac).unwrap_or_else(|| "aac".into())),
        has_v,
        has_a,
        width: f["width"].as_u64().map(|x| x as u32),
        height,
        fps: f["fps"].as_f64().unwrap_or(0.0),
        tbr: f["tbr"].as_f64().or(f["vbr"].as_f64()).or(f["abr"].as_f64()).unwrap_or(0.0),
        size: f["filesize"].as_u64().filter(|s| *s > 0),
        direct: matches!(protocol, "https" | "http"),
        lang_pref: f["language_preference"].as_i64().unwrap_or(-1),
        hdr: f["dynamic_range"].as_str().map(|d| d != "SDR").unwrap_or(false),
        guessed,
    })
}

fn codec_label(c: &str) -> String {
    match c {
        "h264" => "H.264".into(),
        "hevc" => "HEVC".into(),
        "av1" => "AV1".into(),
        "vp9" => "VP9".into(),
        "vp8" => "VP8".into(),
        other => other.to_uppercase(),
    }
}

fn codec_order(c: &str) -> u8 {
    match c {
        "h264" => 0,
        "vp9" => 1,
        "av1" => 2,
        "hevc" => 3,
        _ => 4,
    }
}

fn cmp_f64(a: f64, b: f64) -> std::cmp::Ordering {
    a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal)
}

/// Build the quality list from yt-dlp's description of one video. Only formats that
/// really exist are listed: one row per resolution, frame rate and video codec, each
/// paired with the best matching sound track when the site serves sound separately.
fn variants_from_info(v: &Value, page_url: &str, ffmpeg: Option<&Path>) -> Result<Vec<Variant>, YtError> {
    let raw: Vec<Value> = match v["formats"].as_array() {
        Some(a) if !a.is_empty() => a.clone(),
        _ if v["url"].is_string() => vec![v.clone()],
        _ => vec![],
    };
    let any_drm = raw.iter().any(|f| f["has_drm"].as_bool() == Some(true));
    let mut fmts: Vec<Fmt> = raw.iter().filter_map(parse_format).collect();
    // Formats with unstated codecs are only listed when the site states none at all
    // (a plain file link, say); next to properly described ones they can't be labelled truthfully.
    if fmts.iter().any(|f| !f.guessed) {
        fmts.retain(|f| !f.guessed);
    }
    if fmts.is_empty() {
        return Err(YtError::Failed(if any_drm { "This media is protected with DRM. XDM doesn't bypass copy protection.".into() } else { "yt-dlp found no downloadable video or audio for this link.".into() }));
    }
    let audio_only: Vec<&Fmt> = fmts.iter().filter(|f| f.has_a && !f.has_v).collect();
    let best_audio = |prefer: &[&str]| -> Option<&Fmt> {
        let rank = |f: &&&Fmt| (f.lang_pref, f.direct, (f.tbr * 100.0) as i64);
        audio_only.iter().filter(|f| prefer.contains(&f.acodec.as_deref().unwrap_or(""))).max_by_key(rank).or_else(|| audio_only.iter().max_by_key(rank)).copied()
    };

    // One video row per (height, frame-rate class, codec): the plain-file version when
    // there is one, else the highest bitrate.
    let mut groups: HashMap<(u32, bool, String), &Fmt> = HashMap::new();
    for f in fmts.iter().filter(|f| f.has_v) {
        let key = (f.height.unwrap_or(0), f.fps >= 50.0, f.vcodec.clone().unwrap_or_default());
        let better = |old: &Fmt| (f.direct, f.has_a, cmp_f64(f.tbr, old.tbr)) > (old.direct, old.has_a, std::cmp::Ordering::Equal);
        match groups.get(&key) {
            Some(old) if !better(old) => {}
            _ => {
                groups.insert(key, f);
            }
        }
    }
    let mut videos: Vec<&Fmt> = groups.into_values().collect();
    videos.sort_by(|a, b| {
        b.height.unwrap_or(0).cmp(&a.height.unwrap_or(0)).then(cmp_f64(b.fps, a.fps)).then(codec_order(a.vcodec.as_deref().unwrap_or("")).cmp(&codec_order(b.vcodec.as_deref().unwrap_or("")))).then(cmp_f64(b.tbr, a.tbr))
    });

    let finish = |mut x: Variant| -> Variant {
        let (vo, ao) = analysis::outputs_for(ffmpeg, x.vcodec.as_deref(), x.acodec.as_deref());
        x.video_outputs = if x.kind == "audio" { vec![] } else { vo };
        x.audio_outputs = ao;
        if ffmpeg.is_none() {
            // yt-dlp needs FFmpeg to join video and sound, and XDM needs it to finish the file.
            for o in x.video_outputs.iter_mut().chain(x.audio_outputs.iter_mut()) {
                o.available = false;
                o.description = "Needs FFmpeg, which isn't installed.".into();
            }
        }
        x
    };
    let input = |selector: String, role: &str, size: Option<u64>| MediaInput { url: page_url.to_string(), protocol: "ytdlp".into(), role: role.into(), size, map: None, format: Some(selector) };

    let mut out = vec![];
    for f in videos {
        let partner = if f.has_a {
            None
        } else if matches!(f.vcodec.as_deref(), Some("vp9" | "vp8")) || f.ext == "webm" {
            best_audio(&["opus", "vorbis"])
        } else {
            best_audio(&["aac", "mp3"])
        };
        // The exact formats first; if the site no longer offers them when the download
        // starts, the nearest quality instead of a failure.
        let selector = match (partner, f.height) {
            (Some(a), Some(h)) => format!("{}+{}/bv*[height<={h}]+ba/b[height<={h}]/b", f.id, a.id),
            (Some(a), None) => format!("{}+{}/bv*+ba/b", f.id, a.id),
            (None, Some(h)) if f.has_a => format!("{}/b[height<={h}]/b", f.id),
            (None, Some(h)) => format!("{}/bv*[height<={h}]/bv*/b", f.id),
            (None, None) => format!("{}/b", f.id),
        };
        let size = match (f.size, partner) {
            (Some(v), Some(a)) => a.size.map(|a| v + a),
            (Some(v), None) => Some(v),
            _ => None,
        };
        let vcodec = f.vcodec.clone().unwrap_or_default();
        let label = match f.height {
            Some(h) => format!("{h}p{}{} · {}", if f.fps >= 50.0 { format!("{:.0}", f.fps) } else { String::new() }, if f.hdr { " HDR" } else { "" }, codec_label(&vcodec)),
            None => format!("Original quality · {}", codec_label(&vcodec)),
        };
        let kbps = f.tbr + partner.map(|a| a.tbr).unwrap_or(0.0);
        out.push(finish(Variant {
            id: format!("yt-{}{}", f.id, partner.map(|a| format!("+{}", a.id)).unwrap_or_default()),
            label,
            kind: "av".into(),
            width: f.width,
            height: f.height,
            vcodec: Some(vcodec),
            acodec: if f.has_a { f.acodec.clone() } else { partner.and_then(|a| a.acodec.clone()) },
            bitrate: (kbps > 0.0).then_some((kbps * 1000.0) as u64),
            size,
            container: Some(f.ext.clone()),
            inputs: vec![input(selector, "av", size)],
            separate_audio: partner.is_some(),
            ..Default::default()
        }));
    }

    // Sound-only rows: the best track of each codec.
    let mut seen: Vec<String> = vec![];
    let mut audios: Vec<&Fmt> = vec![];
    for codec in ["aac", "opus", "mp3", "vorbis", "flac"] {
        if let Some(a) = best_audio(&[codec]).filter(|a| a.acodec.as_deref() == Some(codec)) {
            seen.push(a.id.clone());
            audios.push(a);
        }
    }
    if audios.is_empty() {
        if let Some(a) = best_audio(&[]) {
            if !seen.contains(&a.id) {
                audios.push(a);
            }
        }
    }
    audios.sort_by(|a, b| cmp_f64(b.tbr, a.tbr));
    for a in audios {
        let codec = a.acodec.clone().unwrap_or_default();
        out.push(finish(Variant {
            id: format!("yt-{}", a.id),
            label: format!("Audio · {}{}", codec.to_uppercase(), if a.tbr > 0.0 { format!(" · {:.0} kbps", a.tbr) } else { String::new() }),
            kind: "audio".into(),
            acodec: Some(codec),
            bitrate: (a.tbr > 0.0).then_some((a.tbr * 1000.0) as u64),
            size: a.size,
            container: Some(a.ext.clone()),
            inputs: vec![input(format!("{}/ba/b", a.id), "audio", a.size)],
            ..Default::default()
        }));
    }
    Ok(out)
}

/// Format selector for a playlist entry, whose exact formats aren't known in advance.
/// `quality` is "best", a maximum height such as "1080", or "audio".
pub fn preset_selector(quality: &str, output: &str) -> String {
    if quality == "audio" {
        return if matches!(output, "m4a" | "aac") { "ba[acodec^=mp4a]/ba/b".into() } else { "ba/b".into() };
    }
    let height = quality.parse::<u32>().ok();
    // Best within the height limit, else the best there is.
    let any = match height {
        Some(h) => format!("bv*[height<={h}]+ba/b[height<={h}]/bv*+ba/b"),
        None => "bv*+ba/b".to_string(),
    };
    if matches!(output, "mp4" | "m4v" | "mov") {
        // Prefer H.264 + AAC so the MP4 is made without re-encoding.
        let h = height.unwrap_or(1080).min(1080);
        format!("bv*[height<={h}][vcodec^=avc1]+ba[acodec^=mp4a]/b[height<={h}][vcodec^=avc1]/{any}")
    } else {
        any
    }
}

// ---------------------------------------------------------------- download

fn temp_prefix(id: i64) -> String {
    format!(".xdm-{id}.ytdlp.")
}

/// Partial and finished temporary files yt-dlp left for one download.
pub fn temp_files(dir: &Path, id: i64) -> Vec<PathBuf> {
    let prefix = temp_prefix(id);
    std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with(&prefix)).map(|e| e.path()).collect())
        .unwrap_or_default()
}

fn cleanup(dir: &Path, id: i64) {
    for p in temp_files(dir, id) {
        let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
    }
}

/// One "XDMP|downloaded|total|estimate|status|file" progress line.
fn parse_progress(line: &str) -> Option<(String, u64, Option<u64>, bool)> {
    let mut it = line.strip_prefix("XDMP|")?.splitn(5, '|');
    let num = |s: Option<&str>| s.and_then(|x| x.trim().parse::<f64>().ok()).filter(|x| *x >= 0.0).map(|x| x as u64);
    let downloaded = num(it.next());
    let total = num(it.next());
    let estimate = num(it.next());
    let finished = it.next()? == "finished";
    let file = it.next()?.to_string();
    let total = total.or(estimate);
    Some((file, downloaded.or(if finished { total } else { None })?, total, finished))
}

/// Network details of the path a download runs on.
pub struct NetChoice<'a> {
    pub iface: &'a str,
    pub kind: &'a str,
    /// Local address to send from, when a specific network was chosen.
    pub source_ip: Option<String>,
}

/// Download one yt-dlp input into a hidden temporary file next to the destination and
/// return its path. Stopping keeps the partial files, so the next run resumes.
pub async fn fetch(core: &Arc<Core>, d: &Download, live: &Arc<Live>, inp: &MediaInput, secrets: &Secrets, net: NetChoice<'_>) -> Result<PathBuf, RunError> {
    let id = d.id;
    let bin = find(core).ok_or_else(|| RunError::Failed("The yt-dlp engine isn't installed. Install it under Settings → Video & audio, then resume.".into()))?;
    let settings = core.settings();
    let dir = PathBuf::from(&d.save_dir);
    let selector = inp.format.clone().unwrap_or_else(|| "bv*+ba/b".into());
    let template = dir.join(format!("{}%(ext)s", temp_prefix(id)));
    // A list item may only have the site's own short address; its sign-in cookies then
    // belong to the web address the download is recorded under.
    let cookie_url = if inp.url.starts_with("http") { inp.url.as_str() } else { d.url.as_str() };
    let (mut args, _cookie_file) = common_args(core, &settings, cookie_url, secrets.cookies.as_deref(), d.referrer.as_deref());
    let retries = settings.max_retries.max(1).to_string();
    args.extend(
        [
            "--playlist-items", "1", "--no-simulate", "--progress", "--newline", "--no-warnings", "--no-mtime", "--abort-on-unavailable-fragments",
            "--merge-output-format", "mkv", "--retry-sleep", "exp=1:20", "--progress-delta", "0.4",
            "--progress-template", "download:XDMP|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.status)s|%(progress.filename)s",
            "--print", "after_move:XDMF|%(filepath)s",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    args.extend(["--retries".into(), retries.clone(), "--fragment-retries".into(), retries]);
    args.extend(["--concurrent-fragments".into(), d.connections.clamp(1, 8).to_string()]);
    if settings.speed_limit_kbps > 0 {
        args.extend(["--limit-rate".into(), format!("{}K", settings.speed_limit_kbps)]);
    }
    if let Some(ip) = &net.source_ip {
        args.extend(["--source-address".into(), ip.clone()]);
    }
    args.extend(["-f".into(), selector, "-o".into(), template.to_string_lossy().to_string(), "--".into(), inp.url.clone()]);

    let mut child = command(&bin).args(&args).spawn().map_err(|e| format!("Couldn't start yt-dlp: {e}"))?;
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let err_task = tokio::spawn(async move {
        let mut s = String::new();
        let _ = tokio::io::AsyncReadExt::read_to_string(&mut stderr, &mut s).await;
        s
    });
    let mut lines = tokio::io::BufReader::new(stdout).lines();
    // Per file yt-dlp writes (video, then sound): bytes so far and expected size.
    let mut files: HashMap<String, (u64, Option<u64>)> = HashMap::new();
    let mut shown_total: u64 = 0;
    let mut result: Option<PathBuf> = None;
    loop {
        tokio::select! {
            l = lines.next_line() => {
                let Ok(Some(line)) = l else { break };
                if let Some(p) = line.strip_prefix("XDMF|") {
                    result = Some(PathBuf::from(p.trim()));
                    continue;
                }
                let Some((file, done, total, finished)) = parse_progress(&line) else { continue };
                // Bytes that were already on disk when this run began aren't new traffic.
                let fresh = !files.contains_key(&file);
                let prev = files.get(&file).map(|f| f.0).unwrap_or(done);
                let entry = files.entry(file).or_insert((done, total));
                entry.0 = entry.0.max(done);
                if total.is_some() {
                    entry.1 = total;
                }
                if finished {
                    entry.1 = Some(entry.0);
                }
                if !fresh && done > prev {
                    live.add_iface_bytes(net.iface, net.kind, done - prev);
                    core.net.add_bytes(net.iface, done - prev);
                }
                let sum: u64 = files.values().map(|f| f.0).sum();
                live.downloaded.store(sum, Ordering::Relaxed);
                // The stated size when the site gave one, else what yt-dlp expects so far.
                let expected: u64 = files.values().map(|f| f.1.unwrap_or(f.0)).sum();
                let total_now = inp.size.unwrap_or(0).max(expected).max(sum);
                if total_now.abs_diff(shown_total) > shown_total / 100 {
                    shown_total = total_now;
                    core.update(id, |x| {
                        x.size = Some(total_now);
                        x.resumable = true;
                    });
                }
            }
            _ = live.cancel.cancelled() => {
                stop_tree(&mut child).await;
                if live.stop_reason() == StopReason::Delete {
                    cleanup(&dir, id);
                }
                return Err(RunError::Stopped);
            }
        }
    }
    let status = child.wait().await.map_err(|e| e.to_string())?;
    let errtext = err_task.await.unwrap_or_default();
    if !status.success() {
        return Err(RunError::Failed(friendly_error(&errtext)));
    }
    let path = result.filter(|p| p.is_file()).or_else(|| {
        // No path line (older yt-dlp): take the finished file, never a partial one.
        temp_files(&dir, id).into_iter().filter(|p| p.is_file()).find(|p| !matches!(p.extension().and_then(|e| e.to_str()), Some("part" | "ytdl" | "temp")))
    });
    let path = path.ok_or_else(|| RunError::Failed("yt-dlp finished but its file wasn't found. Resume to try again.".into()))?;
    if !crate::util::is_within(&dir, &path) {
        return Err(RunError::Failed("Refused an unsafe file location.".into()));
    }
    Ok(path)
}

/// Remove what yt-dlp left behind once a download has been finished or deleted.
pub fn remove_leftovers(dir: &Path, id: i64) {
    cleanup(dir, id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "_type": "video", "title": "Sample", "duration": 60.0, "webpage_url": "https://video.example/watch/1",
            "formats": [
                {"format_id": "sb0", "ext": "mhtml", "vcodec": "none", "acodec": "none", "format_note": "storyboard"},
                {"format_id": "140", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2", "tbr": 129.5, "filesize": 1000, "protocol": "https"},
                {"format_id": "140-drc", "ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2", "tbr": 129.5, "filesize": 1000, "protocol": "https", "format_note": "medium, DRC"},
                {"format_id": "251", "ext": "webm", "vcodec": "none", "acodec": "opus", "tbr": 128.0, "filesize": 900, "protocol": "https"},
                {"format_id": "18", "ext": "mp4", "vcodec": "avc1.42001E", "acodec": "mp4a.40.2", "height": 360, "width": 640, "fps": 30, "tbr": 500.0, "filesize": 5000, "protocol": "https"},
                {"format_id": "137", "ext": "mp4", "vcodec": "avc1.640028", "acodec": "none", "height": 1080, "width": 1920, "fps": 30, "tbr": 4000.0, "filesize": 40000, "protocol": "https"},
                {"format_id": "616", "ext": "mp4", "vcodec": "avc1.640028", "acodec": "none", "height": 1080, "width": 1920, "fps": 30, "tbr": 6000.0, "protocol": "m3u8_native"},
                {"format_id": "248", "ext": "webm", "vcodec": "vp09.00.40.08", "acodec": "none", "height": 1080, "width": 1920, "fps": 30, "tbr": 3000.0, "filesize": 30000, "protocol": "https"},
                {"format_id": "773", "ext": "m4a", "video_ext": "m4a", "audio_ext": "none", "tbr": 336.0, "filesize": 2000, "protocol": "https"},
                {"format_id": "999", "ext": "mp4", "vcodec": "avc1.640028", "acodec": "mp4a.40.2", "height": 2160, "has_drm": true, "protocol": "https"}
            ]
        })
    }

    #[test]
    fn builds_quality_list() {
        let v = variants_from_info(&sample(), "https://video.example/watch/1", None).ok().unwrap();
        let ids: Vec<&str> = v.iter().map(|x| x.id.as_str()).collect();
        // 1080p H.264 (the plain-file version, paired with AAC), 1080p VP9 (paired with Opus),
        // 360p combined, then sound only. No storyboard, DRC or DRM formats, and not the
        // track whose codec the site doesn't state (773).
        assert_eq!(ids, vec!["yt-137+140", "yt-248+251", "yt-18", "yt-140", "yt-251"]);
        let top = &v[0];
        assert_eq!(top.label, "1080p · H.264");
        assert_eq!((top.vcodec.as_deref(), top.acodec.as_deref()), (Some("h264"), Some("aac")));
        assert!(top.separate_audio);
        assert_eq!(top.size, Some(41000));
        assert_eq!(top.inputs[0].protocol, "ytdlp");
        assert_eq!(top.inputs[0].format.as_deref(), Some("137+140/bv*[height<=1080]+ba/b[height<=1080]/b"));
        assert_eq!(top.inputs[0].url, "https://video.example/watch/1");
        assert_eq!((v[1].vcodec.as_deref(), v[1].acodec.as_deref()), (Some("vp9"), Some("opus")));
        assert!(!v[2].separate_audio);
        assert_eq!(v[3].kind, "audio");
        assert!(v[3].video_outputs.is_empty());
        // Without FFmpeg nothing can be finished, so nothing is offered as available.
        assert!(v.iter().all(|x| x.video_outputs.iter().chain(x.audio_outputs.iter()).all(|o| !o.available)));
    }

    #[test]
    fn undescribed_formats() {
        // A plain file with no codec details is still offered, as video or sound by its type.
        let one = |ext: &str| variants_from_info(&json!({"formats": [{"format_id": "0", "ext": ext, "video_ext": ext, "protocol": "https"}]}), "https://x.example/f", None).ok().unwrap();
        let v = one("mp4");
        assert_eq!((v.len(), v[0].kind.as_str(), v[0].label.as_str()), (1, "av", "Original quality · H.264"));
        let a = one("mp3");
        assert_eq!((a.len(), a[0].kind.as_str()), (1, "audio"));
        assert!(a[0].vcodec.is_none());
    }

    #[test]
    fn drm_only_is_refused() {
        let v = json!({"formats": [{"format_id": "1", "ext": "mp4", "vcodec": "avc1", "acodec": "mp4a", "has_drm": true}]});
        match variants_from_info(&v, "https://x.example/", None) {
            Err(YtError::Failed(m)) => assert!(m.contains("DRM")),
            _ => panic!("DRM-only media must be refused"),
        }
    }

    #[test]
    fn playlists() {
        let v = json!({"_type": "playlist", "title": "List", "uploader": "Someone", "entries": [
            {"id": "a", "title": "First", "url": "https://video.example/watch/a", "duration": 10},
            {"id": "b", "url": "https://video.example/watch/b"},
            {"id": "c", "title": "No address"},
            {"id": "d", "title": "Not web", "url": "file:///etc/passwd"}
        ]});
        let p = playlist_from_info(&v, "https://video.example/list/1");
        assert_eq!(p.entries.len(), 2);
        assert_eq!((p.entries[0].title.as_str(), p.entries[0].duration), ("First", Some(10.0)));
        assert_eq!((p.entries[1].index, p.entries[1].title.as_str()), (1, "b"));
        assert_eq!(p.entries[0].page, p.entries[0].url);
    }

    #[test]
    fn playlist_items_with_a_sites_own_address() {
        // Audius and CBC list their items this way: no web address, only the extractor's own.
        let v = json!({"_type": "playlist", "title": "Mix", "entries": [
            {"_type": "url", "ie_key": "AudiusTrack", "id": "aNzxr", "url": "audius:aNzxr"},
            {"_type": "url", "ie_key": "CBCPlayer", "id": "1.3928537", "url": "cbcplayer:1.3928537", "webpage_url": "https://www.cbc.ca/player/play/1.3928537"},
            {"_type": "url", "id": "x", "url": "audius:x"},
            {"_type": "url", "ie_key": "Generic", "id": "y", "url": "file:///etc/passwd"},
            {"_type": "url", "ie_key": "Generic", "id": "z", "url": "thing:/etc/passwd"},
            {"_type": "url", "ie_key": "Generic", "id": "w", "url": "thing:a b"},
            {"_type": "url", "ie_key": "Generic", "id": "o", "url": "--exec:rm"}
        ]});
        let p = playlist_from_info(&v, "https://audius.co/user/playlist/mix-1#top");
        let got: Vec<(&str, &str)> = p.entries.iter().map(|e| (e.url.as_str(), e.page.as_str())).collect();
        assert_eq!(got, vec![
            ("audius:aNzxr", "https://audius.co/user/playlist/mix-1#item=aNzxr"),
            ("cbcplayer:1.3928537", "https://www.cbc.ca/player/play/1.3928537"),
        ]);
        // The recorded address is always one XDM accepts as a download address.
        for e in &p.entries {
            assert!(url::Url::parse(&e.page).map(|u| u.scheme() == "https").unwrap_or(false));
        }
    }

    #[test]
    fn progress_lines() {
        assert_eq!(parse_progress("XDMP|1024|4096|NA|downloading|/tmp/.xdm-1.ytdlp.f137.mp4"), Some(("/tmp/.xdm-1.ytdlp.f137.mp4".into(), 1024, Some(4096), false)));
        assert_eq!(parse_progress("XDMP|2048|NA|8000.5|downloading|/tmp/a|b.mp4"), Some(("/tmp/a|b.mp4".into(), 2048, Some(8000), false)));
        assert_eq!(parse_progress("XDMP|NA|4096|NA|finished|/tmp/x"), Some(("/tmp/x".into(), 4096, Some(4096), true)));
        assert_eq!(parse_progress("[download] something"), None);
    }

    #[test]
    fn cookie_files() {
        let t = cookie_file_text("https://www.youtube.com/watch?v=1", "SID=abc; HSID=d=e; bad\tname=x; =novalue").unwrap();
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines[0], "# Netscape HTTP Cookie File");
        assert_eq!(lines.len(), 3);
        let f: Vec<&str> = lines[1].split('\t').collect();
        assert_eq!((f[0], f[1], f[2], f[3], f[5], f[6]), (".youtube.com", "TRUE", "/", "TRUE", "SID", "abc"));
        assert!(lines[2].ends_with("HSID\td=e"));
        assert_eq!(cookie_domain("members.example.com.br"), (".example.com.br".into(), true));
        assert_eq!(cookie_domain("127.0.0.1"), ("127.0.0.1".into(), false));
        assert!(cookie_file_text("https://example.com/", "  ").is_none());
    }

    #[test]
    fn checksums_and_selectors() {
        let list = "aaaa  yt-dlp\n57654854886d0398a798895aadf5173e2749fbb5e249b9f3728022ab376e11fb  yt-dlp_macos\n43FC87FC581F64B48C366CE20B9CACB9C2949CC1AC4B9ECA56FE25AC52DBB63B *yt-dlp_macos.zip\n";
        assert_eq!(checksum_for(list, "yt-dlp_macos.zip").as_deref(), Some("43fc87fc581f64b48c366ce20b9cacb9c2949cc1ac4b9eca56fe25ac52dbb63b"));
        assert_eq!(checksum_for(list, "yt-dlp"), None, "a malformed hash is never trusted");
        assert_eq!(checksum_for(list, "yt-dlp.exe"), None);
        assert_eq!(preset_selector("720", "mkv"), "bv*[height<=720]+ba/b[height<=720]/bv*+ba/b");
        assert_eq!(preset_selector("best", "original"), "bv*+ba/b");
        assert!(preset_selector("2160", "mp4").starts_with("bv*[height<=1080][vcodec^=avc1]+ba[acodec^=mp4a]/"));
        assert_eq!(preset_selector("audio", "m4a"), "ba[acodec^=mp4a]/ba/b");
    }

    #[test]
    fn errors_are_explained() {
        assert!(friendly_error("WARNING: x\nERROR: [youtube] abc: Sign in to confirm you're not a bot").contains("signed-in browser"));
        assert!(friendly_error("ERROR: This video is DRM protected").contains("doesn't bypass"));
        assert_eq!(friendly_error("ERROR: [generic] Video unavailable"), "yt-dlp couldn't get this media: [generic] Video unavailable");
    }
}
