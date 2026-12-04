//! Android: where the app's folders and programs are, and the small Kotlin bridge.
//!
//! A phone app differs from the desktop program in four ways that matter here:
//! - there is no home folder or command line; Android says where the app may write;
//! - programs can only be started from the app's native-library folder, so Python (for
//!   yt-dlp), FFmpeg and FFprobe ship there and are found by `tools`;
//! - links arrive through the Share sheet instead of a browser extension;
//! - a download only keeps running with the app in the background while a foreground
//!   service (a visible notification) is up.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, Wry};

pub struct Env {
    /// Private app storage: database, settings, installed yt-dlp.
    pub data_dir: PathBuf,
    /// Where Android unpacked the app's programs (the only place they may be run from).
    pub native_lib_dir: Option<PathBuf>,
    /// Where finished downloads go by default.
    pub download_dir: PathBuf,
    /// True when `download_dir` is the shared Download folder that other apps can see.
    pub download_dir_shared: bool,
}

static ENV: OnceLock<Env> = OnceLock::new();

pub fn env() -> Option<&'static Env> {
    ENV.get()
}

struct Bridge(PluginHandle<Wry>);

/// Registers the Kotlin side (`XdmPlugin`): shared links and the keep-alive service.
pub fn plugin() -> TauriPlugin<Wry> {
    Builder::new("xdm-android")
        .setup(|app, api| {
            let handle = api.register_android_plugin("com.xdmmanager.xdm", "XdmPlugin")?;
            app.manage(Bridge(handle));
            Ok(())
        })
        .build()
}

/// The folder the app's own library was loaded from. Programs packed as `lib*.so` are
/// unpacked next to it by Android and may be run from there.
fn native_lib_dir() -> Option<PathBuf> {
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    maps.lines()
        .filter_map(|l| l.split_whitespace().last())
        .find(|p| p.ends_with("/libxdm_lib.so"))
        .and_then(|p| Path::new(p).parent().map(Path::to_path_buf))
        .filter(|d| d.is_dir())
}

/// `Download/XDM` in shared storage, when this Android version lets the app write there
/// without a permission (Android 11 and later).
fn shared_download_dir() -> Option<PathBuf> {
    let root = std::env::var_os("EXTERNAL_STORAGE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/storage/emulated/0"));
    let dir = root.join("Download").join("XDM");
    std::fs::create_dir_all(&dir).ok()?;
    let probe = dir.join("xdm-write-test.tmp");
    std::fs::write(&probe, b"xdm").ok()?;
    let _ = std::fs::remove_file(&probe);
    Some(dir)
}

/// Works out the app's folders. Called once from setup, before the core is opened.
pub fn init(app: &AppHandle) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let data_dir = app.path().app_data_dir()?;
    std::fs::create_dir_all(&data_dir)?;
    // Rust and the bundled programs look these up; Android sets neither usefully.
    let cache = app.path().app_cache_dir().unwrap_or_else(|_| data_dir.join("cache"));
    let _ = std::fs::create_dir_all(&cache);
    std::env::set_var("TMPDIR", &cache);
    std::env::set_var("HOME", &data_dir);
    let (download_dir, download_dir_shared) = match shared_download_dir() {
        Some(d) => (d, true),
        None => {
            let d = app.path().download_dir().unwrap_or_else(|_| data_dir.join("Downloads")).join("XDM");
            let _ = std::fs::create_dir_all(&d);
            (d, false)
        }
    };
    let native = native_lib_dir();
    if let Some(native) = &native {
        // Programs started by XDM (Python for yt-dlp, FFmpeg, FFprobe) find their parts
        // through these. They only affect programs started from here on, not this app.
        let root = tools_root(&data_dir);
        std::env::set_var("LD_LIBRARY_PATH", format!("{}:{}", root.join("python/usr/lib").display(), root.join("ffmpeg/usr/lib").display()));
        std::env::set_var("PYTHONHOME", root.join("python/usr"));
        std::env::set_var("SSL_CERT_FILE", root.join("python/usr/etc/tls/cert.pem"));
        std::env::set_var("XDG_CACHE_HOME", &cache);
        let (native, root) = (native.clone(), root.clone());
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            match unpack_tools(&native, &root) {
                Ok(0) => {}
                Ok(n) => crate::startup::log_line(&format!("android: unpacked {n} program files in {:.1}s", started.elapsed().as_secs_f64())),
                Err(e) => {
                    crate::startup::log_line(&format!("android: couldn't unpack the bundled programs: {e}"));
                    *TOOLS_ERROR.lock().unwrap() = Some(e);
                }
            }
            TOOLS_DONE.store(true, Ordering::SeqCst);
        });
    } else {
        TOOLS_DONE.store(true, Ordering::SeqCst);
    }
    crate::startup::log_line(&format!(
        "android: data {} · programs {} · downloads {}{}",
        data_dir.display(),
        native.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "not unpacked".into()),
        download_dir.display(),
        if download_dir_shared { " (shared)" } else { " (app only)" }
    ));
    let _ = ENV.set(Env { data_dir: data_dir.clone(), native_lib_dir: native, download_dir, download_dir_shared });
    Ok(data_dir)
}

// ---------------------------------------------------------------- bundled programs

static TOOLS_DONE: AtomicBool = AtomicBool::new(false);
static TOOLS_ERROR: Mutex<Option<String>> = Mutex::new(None);

fn tools_root(data_dir: &Path) -> PathBuf {
    data_dir.join("tools").join("android")
}

/// Where the bundled yt-dlp Python program is kept once copied out of the APK.
pub fn ytdlp_path(data_dir: &Path) -> PathBuf {
    data_dir.join("tools").join("yt-dlp").join("yt-dlp")
}

/// The programs that ship with the app. Each is a small starter in the native-library
/// folder plus a zip of its parts, which is unpacked into the app's own storage once.
pub struct Tools {
    pub python: PathBuf,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    /// QuickJS, the JavaScript runtime yt-dlp uses for YouTube.
    pub qjs: Option<PathBuf>,
}

/// The bundled programs, once they are unpacked and present. `None` while unpacking is
/// still running, if it failed, or if this build doesn't carry them.
pub fn tools() -> Option<Tools> {
    if !TOOLS_DONE.load(Ordering::SeqCst) || TOOLS_ERROR.lock().unwrap().is_some() {
        return None;
    }
    let env = env()?;
    let dir = env.native_lib_dir.as_ref()?;
    let root = tools_root(&env.data_dir);
    let t = Tools { python: dir.join("libpython.so"), ffmpeg: dir.join("libffmpeg.so"), ffprobe: dir.join("libffprobe.so"), qjs: Some(dir.join("libqjs.so")).filter(|p| p.is_file()) };
    (t.python.is_file() && t.ffmpeg.is_file() && t.ffprobe.is_file() && root.join("python/usr/lib").is_dir() && root.join("ffmpeg/usr/lib").is_dir()).then_some(t)
}

/// Why the bundled programs can't be used, in words for the person.
pub fn tools_problem() -> Option<String> {
    if !TOOLS_DONE.load(Ordering::SeqCst) {
        return Some("XDM is still unpacking its video tools. Try again in a few seconds.".into());
    }
    if let Some(e) = TOOLS_ERROR.lock().unwrap().clone() {
        return Some(format!("XDM couldn't unpack its video tools: {e}"));
    }
    tools().is_none().then(|| "This build of XDM doesn't include its video tools for this phone's processor.".to_string())
}

/// Unpacks `libpython.zip.so` and `libffmpeg.zip.so` (plain zip files; the name is what
/// makes Android ship them) into `root`. Skipped when the same files are already
/// unpacked. Returns how many files were written.
fn unpack_tools(native: &Path, root: &Path) -> Result<usize, String> {
    let mut written = 0;
    for name in ["python", "ffmpeg"] {
        let zip_path = native.join(format!("lib{name}.zip.so"));
        let Ok(meta) = std::fs::metadata(&zip_path) else { continue };
        // The app's version is part of the stamp: an updated app unpacks again.
        let stamp = format!("{} {} {}", env!("CARGO_PKG_VERSION"), meta.len(), meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0));
        let dest = root.join(name);
        let stamp_file = root.join(format!("{name}.stamp"));
        if std::fs::read_to_string(&stamp_file).map(|s| s == stamp).unwrap_or(false) && dest.join("usr/lib").is_dir() {
            continue;
        }
        let _ = std::fs::remove_file(&stamp_file);
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::create_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        written += unpack_zip(&zip_path, &dest).map_err(|e| format!("{name}: {e}"))?;
        std::fs::write(&stamp_file, stamp).map_err(|e| e.to_string())?;
    }
    Ok(written)
}

fn unpack_zip(zip_path: &Path, dest: &Path) -> Result<usize, String> {
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    let file = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|e| e.to_string())?;
    let mut count = 0;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        // `enclosed_name` refuses names that would leave the destination folder.
        let Some(rel) = entry.enclosed_name() else { continue };
        let out = dest.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mode = entry.unix_mode().unwrap_or(0o644);
        if mode & 0o170000 == 0o120000 {
            // A link such as libz.so -> libz.so.1.3.1, stored as its target's name.
            let mut target = String::new();
            entry.read_to_string(&mut target).map_err(|e| e.to_string())?;
            if target.contains("..") || target.starts_with('/') {
                continue;
            }
            let _ = std::fs::remove_file(&out);
            std::os::unix::fs::symlink(target.trim(), &out).map_err(|e| format!("{}: {e}", out.display()))?;
        } else {
            let mut f = std::fs::File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
            std::io::copy(&mut entry, &mut f).map_err(|e| format!("{}: {e}", out.display()))?;
            let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode((mode & 0o777) | 0o600));
        }
        count += 1;
    }
    Ok(count)
}

// ---------------------------------------------------------------- the Kotlin bridge

/// Tells Android how many downloads are running (it keeps a notification up while there
/// are any, so they continue in the background) and collects links shared to XDM.
pub fn sync(app: &AppHandle, active: usize, speed: u64) -> Vec<String> {
    let Some(bridge) = app.try_state::<Bridge>() else { return vec![] };
    let text = if active == 0 {
        String::new()
    } else if active == 1 {
        format!("1 download · {}/s", crate::util::human_bytes(speed))
    } else {
        format!("{active} downloads · {}/s", crate::util::human_bytes(speed))
    };
    match bridge.0.run_mobile_plugin::<Value>("sync", json!({ "active": active as i64, "text": text })) {
        Ok(v) => v["shared"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
        Err(e) => {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| crate::startup::log_line(&format!("android bridge: {e}")));
            vec![]
        }
    }
}

/// The first web address in a piece of shared text ("Look at this https://… !").
pub fn link_in(text: &str) -> Option<String> {
    let start = text.find("https://").or_else(|| text.find("http://")).or_else(|| text.find("magnet:?"))?;
    let rest = &text[start..];
    let end = rest.find(|c: char| c.is_whitespace() || c == '"' || c == '<' || c == '>').unwrap_or(rest.len());
    let link = rest[..end].trim_end_matches(|c: char| matches!(c, '.' | ',' | ')' | ']' | '!' | '?' | ';' | '\''));
    (link.len() > 10).then(|| link.to_string())
}

/// Links shared to XDM that the window hasn't picked up yet. They are kept here, not just
/// announced, because a share can arrive before the window has finished loading.
static PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn take_shared_links() -> Vec<String> {
    std::mem::take(&mut *PENDING.lock().unwrap())
}

/// Every second and a half: tell Android what is running and collect shared links.
pub fn start_sync_loop(app: AppHandle, core: Arc<crate::core::Core>) {
    std::thread::spawn(move || loop {
        let st = core.stats();
        let shared = sync(&app, st.active, st.total_speed as u64);
        if !shared.is_empty() {
            let links: Vec<String> = shared.iter().filter_map(|t| link_in(t)).collect();
            if links.is_empty() {
                core.emit("shared-without-link", json!({}));
            } else {
                PENDING.lock().unwrap().extend(links);
                core.emit("shared-links", json!({}));
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(1500));
    });
}

#[cfg(test)]
mod tests {
    use super::link_in;

    #[test]
    fn finds_the_link_in_shared_text() {
        assert_eq!(link_in("Watch this https://youtu.be/abc123XYZ_-?si=1 !").as_deref(), Some("https://youtu.be/abc123XYZ_-?si=1"));
        assert_eq!(link_in("https://example.com/a(b).mp4").as_deref(), Some("https://example.com/a(b).mp4"));
        assert_eq!(link_in("(see http://example.com/file.zip).").as_deref(), Some("http://example.com/file.zip"));
        assert_eq!(link_in("no link here"), None);
    }
}
