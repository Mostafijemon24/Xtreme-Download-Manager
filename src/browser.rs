//! Browser integration: detect installed browsers, register the native messaging host
//! for each (per-user, no Terminal), report real connection state, help install the extension.

use crate::core::Core;
use crate::model::BrowserStatus;
use std::path::PathBuf;

pub const HOST_NAME: &str = "com.xdmmanager.host";
pub const CHROMIUM_EXTENSION_ID: &str = "eoegleljilhhmnfbbibbjeekkfomplfa";
pub const FIREFOX_EXTENSION_ID: &str = "xdm@xdmmanager.app";
/// A browser counts as connected when its extension pinged within this many seconds.
pub const CONNECTED_WINDOW_SECS: i64 = 75;

pub struct BrowserDef {
    pub id: &'static str,
    pub name: &'static str,
    pub firefox: bool,
    mac_apps: &'static [&'static str],
    /// Native-messaging folders under the home folder. The first is the browser's main one;
    /// the rest belong to its other editions (Beta, Dev, forks that read their own folder).
    mac_dirs: &'static [&'static str],
    linux_dirs: &'static [&'static str],
    linux_bins: &'static [&'static str],
    win_keys: &'static [&'static str],
    win_exe: &'static [&'static str],
}

/// Chromium-family browsers on Windows also read Chrome's registry key, so it is listed
/// for each of them: one registration then covers editions XDM has no entry for.
const WIN_CHROME_KEY: &str = r"HKCU\Software\Google\Chrome\NativeMessagingHosts";

pub const BROWSERS: &[BrowserDef] = &[
    BrowserDef {
        id: "chrome",
        name: "Google Chrome",
        firefox: false,
        mac_apps: &["Google Chrome.app", "Google Chrome Beta.app", "Google Chrome Dev.app", "Google Chrome Canary.app"],
        mac_dirs: &[
            "Library/Application Support/Google/Chrome/NativeMessagingHosts",
            "Library/Application Support/Google/Chrome Beta/NativeMessagingHosts",
            "Library/Application Support/Google/Chrome Dev/NativeMessagingHosts",
            "Library/Application Support/Google/Chrome Canary/NativeMessagingHosts",
            "Library/Application Support/Google/Chrome for Testing/NativeMessagingHosts",
            "Library/Application Support/Arc/User Data/NativeMessagingHosts",
        ],
        linux_dirs: &[".config/google-chrome/NativeMessagingHosts", ".config/google-chrome-beta/NativeMessagingHosts", ".config/google-chrome-unstable/NativeMessagingHosts", ".config/google-chrome-for-testing/NativeMessagingHosts"],
        linux_bins: &["google-chrome", "google-chrome-stable", "google-chrome-beta", "google-chrome-unstable"],
        win_keys: &[WIN_CHROME_KEY],
        win_exe: &[r"Google\Chrome\Application\chrome.exe", r"Google\Chrome Beta\Application\chrome.exe", r"Google\Chrome Dev\Application\chrome.exe", r"Google\Chrome SxS\Application\chrome.exe"],
    },
    BrowserDef {
        id: "edge",
        name: "Microsoft Edge",
        firefox: false,
        mac_apps: &["Microsoft Edge.app", "Microsoft Edge Beta.app", "Microsoft Edge Dev.app", "Microsoft Edge Canary.app"],
        mac_dirs: &[
            "Library/Application Support/Microsoft Edge/NativeMessagingHosts",
            "Library/Application Support/Microsoft Edge Beta/NativeMessagingHosts",
            "Library/Application Support/Microsoft Edge Dev/NativeMessagingHosts",
            "Library/Application Support/Microsoft Edge Canary/NativeMessagingHosts",
        ],
        linux_dirs: &[".config/microsoft-edge/NativeMessagingHosts", ".config/microsoft-edge-beta/NativeMessagingHosts", ".config/microsoft-edge-dev/NativeMessagingHosts"],
        linux_bins: &["microsoft-edge", "microsoft-edge-stable", "microsoft-edge-beta", "microsoft-edge-dev"],
        win_keys: &[r"HKCU\Software\Microsoft\Edge\NativeMessagingHosts", WIN_CHROME_KEY],
        win_exe: &[r"Microsoft\Edge\Application\msedge.exe", r"Microsoft\Edge Beta\Application\msedge.exe", r"Microsoft\Edge Dev\Application\msedge.exe"],
    },
    BrowserDef {
        id: "brave",
        name: "Brave",
        firefox: false,
        mac_apps: &["Brave Browser.app", "Brave Browser Beta.app", "Brave Browser Nightly.app"],
        mac_dirs: &[
            "Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts",
            "Library/Application Support/BraveSoftware/Brave-Browser-Beta/NativeMessagingHosts",
            "Library/Application Support/BraveSoftware/Brave-Browser-Nightly/NativeMessagingHosts",
        ],
        linux_dirs: &[".config/BraveSoftware/Brave-Browser/NativeMessagingHosts", ".config/BraveSoftware/Brave-Browser-Beta/NativeMessagingHosts", ".config/BraveSoftware/Brave-Browser-Nightly/NativeMessagingHosts"],
        linux_bins: &["brave-browser", "brave", "brave-browser-beta", "brave-browser-nightly"],
        win_keys: &[r"HKCU\Software\BraveSoftware\Brave-Browser\NativeMessagingHosts", WIN_CHROME_KEY],
        win_exe: &[r"BraveSoftware\Brave-Browser\Application\brave.exe", r"BraveSoftware\Brave-Browser-Beta\Application\brave.exe"],
    },
    BrowserDef {
        id: "firefox",
        name: "Mozilla Firefox",
        firefox: true,
        mac_apps: &["Firefox.app", "Firefox Developer Edition.app", "Firefox Nightly.app", "LibreWolf.app", "Waterfox.app", "Zen.app", "Zen Browser.app"],
        mac_dirs: &[
            "Library/Application Support/Mozilla/NativeMessagingHosts",
            "Library/Application Support/LibreWolf/NativeMessagingHosts",
            "Library/Application Support/Waterfox/NativeMessagingHosts",
            "Library/Application Support/zen/NativeMessagingHosts",
        ],
        linux_dirs: &[".mozilla/native-messaging-hosts", ".librewolf/native-messaging-hosts", ".waterfox/native-messaging-hosts", ".zen/native-messaging-hosts"],
        linux_bins: &["firefox", "firefox-esr", "firefox-developer-edition", "librewolf", "waterfox", "zen-browser"],
        win_keys: &[r"HKCU\Software\Mozilla\NativeMessagingHosts"],
        win_exe: &[r"Mozilla Firefox\firefox.exe", r"Firefox Developer Edition\firefox.exe", r"Firefox Nightly\firefox.exe", r"LibreWolf\librewolf.exe", r"Waterfox\waterfox.exe", r"Zen Browser\zen.exe"],
    },
    BrowserDef {
        id: "chromium",
        name: "Chromium",
        firefox: false,
        mac_apps: &["Chromium.app"],
        mac_dirs: &["Library/Application Support/Chromium/NativeMessagingHosts"],
        linux_dirs: &[".config/chromium/NativeMessagingHosts", "snap/chromium/common/chromium/NativeMessagingHosts"],
        linux_bins: &["chromium", "chromium-browser"],
        win_keys: &[r"HKCU\Software\Chromium\NativeMessagingHosts", WIN_CHROME_KEY],
        win_exe: &[r"Chromium\Application\chrome.exe"],
    },
    BrowserDef {
        id: "vivaldi",
        name: "Vivaldi",
        firefox: false,
        mac_apps: &["Vivaldi.app", "Vivaldi Snapshot.app"],
        mac_dirs: &["Library/Application Support/Vivaldi/NativeMessagingHosts", "Library/Application Support/Vivaldi Snapshot/NativeMessagingHosts"],
        linux_dirs: &[".config/vivaldi/NativeMessagingHosts", ".config/vivaldi-snapshot/NativeMessagingHosts"],
        linux_bins: &["vivaldi", "vivaldi-stable", "vivaldi-snapshot"],
        win_keys: &[r"HKCU\Software\Vivaldi\NativeMessagingHosts", WIN_CHROME_KEY],
        win_exe: &[r"Vivaldi\Application\vivaldi.exe"],
    },
    BrowserDef {
        id: "opera",
        name: "Opera",
        firefox: false,
        mac_apps: &["Opera.app", "Opera GX.app"],
        mac_dirs: &["Library/Application Support/com.operasoftware.Opera/NativeMessagingHosts", "Library/Application Support/com.operasoftware.OperaGX/NativeMessagingHosts"],
        linux_dirs: &[".config/opera/NativeMessagingHosts", ".config/opera-beta/NativeMessagingHosts"],
        linux_bins: &["opera", "opera-stable", "opera-beta"],
        win_keys: &[WIN_CHROME_KEY],
        win_exe: &[r"Programs\Opera\opera.exe", r"Programs\Opera GX\opera.exe", r"Opera\opera.exe"],
    },
];

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_default()
}

pub fn is_installed(b: &BrowserDef) -> bool {
    if cfg!(target_os = "macos") {
        return b.mac_apps.iter().any(|a| PathBuf::from("/Applications").join(a).exists() || home().join("Applications").join(a).exists());
    }
    if cfg!(target_os = "windows") {
        let roots = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"];
        return b.win_exe.iter().any(|e| roots.iter().filter_map(|r| std::env::var_os(r)).any(|r| PathBuf::from(r).join(e).exists()));
    }
    let on_path = std::env::var_os("PATH").map(|path| b.linux_bins.iter().any(|bin| std::env::split_paths(&path).any(|d| d.join(bin).exists()))).unwrap_or(false);
    on_path || b.linux_dirs.iter().any(|d| home().join(d).parent().map(|p| p.exists()).unwrap_or(false))
}

/// Which of a browser's folders should hold the manifest right now: the main one when the
/// browser is installed, and any other edition's folder once that edition has been run
/// (its profile folder exists). Folders of browsers that aren't there are never created.
fn pick_dirs(root: &std::path::Path, dirs: &[&str], installed: bool) -> Vec<PathBuf> {
    dirs.iter().enumerate().map(|(i, d)| (i, root.join(d))).filter(|(i, p)| (*i == 0 && installed) || p.parent().map(|x| x.exists()).unwrap_or(false)).map(|(_, p)| p).collect()
}

fn manifest_dirs(b: &BrowserDef, data_dir: &std::path::Path) -> Vec<PathBuf> {
    if cfg!(target_os = "windows") {
        // The registry points at this file. Registering costs nothing, so it is always done:
        // a browser installed later is then connected from its first start.
        vec![data_dir.join("native-hosts").join(b.id)]
    } else if cfg!(target_os = "macos") {
        pick_dirs(&home(), b.mac_dirs, is_installed(b))
    } else {
        pick_dirs(&home(), b.linux_dirs, is_installed(b))
    }
}

fn host_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

/// A browser starts XDM from the location written in the manifest, so that location has to
/// last. A copy opened straight from the disk image, or one macOS is running from a
/// temporary quarantine folder, doesn't.
fn unstable_location(exe: &std::path::Path) -> bool {
    let s = exe.to_string_lossy();
    cfg!(target_os = "macos") && (s.starts_with("/Volumes/") || s.contains("/AppTranslocation/"))
}

fn origins_file(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("chromium_origins.json")
}

/// Chrome extension IDs are 32 characters from a–p (base16 with a shifted alphabet).
pub fn valid_chromium_extension_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'a'..=b'p'))
}

fn load_extra_chromium_ids(data_dir: &std::path::Path) -> Vec<String> {
    let Ok(s) = std::fs::read_to_string(origins_file(data_dir)) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) else {
        return Vec::new();
    };
    v["ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .filter(|id| valid_chromium_extension_id(id) && id != CHROMIUM_EXTENSION_ID)
        .collect()
}

fn chromium_allowed_origins(data_dir: &std::path::Path) -> Vec<String> {
    let mut ids = vec![CHROMIUM_EXTENSION_ID.to_string()];
    for id in load_extra_chromium_ids(data_dir) {
        if !ids.iter().any(|x| x == &id) {
            ids.push(id);
        }
    }
    ids.into_iter().map(|id| format!("chrome-extension://{id}/")).collect()
}

/// Remember a Chromium extension id (e.g. Load unpacked without the release key) and
/// rewrite native-messaging manifests so that browser can connectNative.
pub fn allow_chromium_extension(data_dir: &std::path::Path, id: &str) -> Result<bool, String> {
    let id = id.trim();
    if !valid_chromium_extension_id(id) {
        return Err("That isn't a valid Chrome extension id.".into());
    }
    if id == CHROMIUM_EXTENSION_ID {
        // Already always allowed; still refresh manifests so a fresh install connects.
        register_all(data_dir);
        return Ok(false);
    }
    let mut ids = load_extra_chromium_ids(data_dir);
    if ids.iter().any(|x| x == id) {
        register_all(data_dir);
        return Ok(false);
    }
    if ids.len() >= 32 {
        return Err("Too many browser extensions are already registered with XDM.".into());
    }
    ids.push(id.to_string());
    let body = serde_json::json!({"ids": ids});
    let path = origins_file(data_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body.to_string()).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    register_all(data_dir);
    Ok(true)
}

fn manifest_json(b: &BrowserDef, data_dir: &std::path::Path) -> serde_json::Value {
    let mut m = serde_json::json!({
        "name": HOST_NAME,
        "description": "XDM browser integration",
        "path": host_exe().to_string_lossy(),
        "type": "stdio",
    });
    if b.firefox {
        m["allowed_extensions"] = serde_json::json!([FIREFOX_EXTENSION_ID]);
    } else {
        m["allowed_origins"] = serde_json::json!(chromium_allowed_origins(data_dir));
    }
    m
}

fn manifest_current(dir: &std::path::Path, b: &BrowserDef, data_dir: &std::path::Path) -> bool {
    std::fs::read_to_string(dir.join(format!("{HOST_NAME}.json"))).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).map(|v| v == manifest_json(b, data_dir)).unwrap_or(false)
}

pub fn host_registered(b: &BrowserDef, data_dir: &std::path::Path) -> bool {
    let dirs = manifest_dirs(b, data_dir);
    !dirs.is_empty() && dirs.iter().all(|d| manifest_current(d, b, data_dir))
}

fn write_manifests(b: &BrowserDef, dirs: &[PathBuf], data_dir: &std::path::Path) -> Result<(), String> {
    let body = serde_json::to_string_pretty(&manifest_json(b, data_dir)).unwrap();
    for dir in dirs {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't prepare {}: {e}", b.name))?;
        std::fs::write(dir.join(format!("{HOST_NAME}.json")), &body).map_err(|e| format!("Couldn't register with {}: {e}", b.name))?;
    }
    Ok(())
}

/// Write the native messaging manifest for one browser (user scope).
pub fn register(b: &BrowserDef, data_dir: &std::path::Path) -> Result<(), String> {
    if unstable_location(&host_exe()) {
        return Err("Move XDM into your Applications folder and open it from there. Browsers can only connect to a copy that stays in one place.".into());
    }
    let mut dirs = manifest_dirs(b, data_dir);
    if dirs.is_empty() {
        // Asked for by hand for a browser XDM didn't find: use its main folder.
        let main = if cfg!(target_os = "macos") { b.mac_dirs.first() } else { b.linux_dirs.first() };
        dirs.extend(main.map(|d| home().join(d)));
    }
    write_manifests(b, &dirs, data_dir)?;
    #[cfg(target_os = "windows")]
    if let Some(p) = dirs.first().map(|d| d.join(format!("{HOST_NAME}.json"))) {
        for key in b.win_keys {
            let full = format!("{key}\\{HOST_NAME}");
            let st = std::process::Command::new("reg").args(["add", &full, "/ve", "/t", "REG_SZ", "/d", &p.to_string_lossy(), "/f"]).status();
            if !st.map(|s| s.success()).unwrap_or(false) {
                return Err(format!("Couldn't register with {} in the Windows registry.", b.name));
            }
        }
    }
    let _ = b.win_keys;
    Ok(())
}

pub fn unregister(b: &BrowserDef, data_dir: &std::path::Path) {
    let all: Vec<PathBuf> = if cfg!(target_os = "windows") {
        manifest_dirs(b, data_dir)
    } else if cfg!(target_os = "macos") {
        b.mac_dirs.iter().map(|d| home().join(d)).collect()
    } else {
        b.linux_dirs.iter().map(|d| home().join(d)).collect()
    };
    for dir in all {
        let _ = std::fs::remove_file(dir.join(format!("{HOST_NAME}.json")));
    }
    // Other browsers share Chrome's key on Windows, so only a browser's own keys are removed.
    #[cfg(target_os = "windows")]
    for key in b.win_keys.iter().filter(|k| b.id == "chrome" || **k != WIN_CHROME_KEY) {
        let _ = std::process::Command::new("reg").args(["delete", &format!("{key}\\{HOST_NAME}"), "/f"]).status();
    }
}

/// Should XDM register with this browser without being asked?
fn wanted(b: &BrowserDef, data_dir: &std::path::Path) -> bool {
    !manifest_dirs(b, data_dir).is_empty()
}

/// Register with every browser on this computer. Returns the names registered.
pub fn register_all(data_dir: &std::path::Path) -> Vec<String> {
    BROWSERS.iter().filter(|b| wanted(b, data_dir)).filter_map(|b| register(b, data_dir).ok().map(|_| b.name.to_string())).collect()
}

/// Register with browsers that appeared since the last look (a browser installed, or a
/// Beta edition run for the first time, while XDM is open). Cheap enough to repeat.
pub fn register_missing(data_dir: &std::path::Path) -> Vec<String> {
    BROWSERS.iter().filter(|b| wanted(b, data_dir) && !host_registered(b, data_dir)).filter_map(|b| register(b, data_dir).ok().map(|_| b.name.to_string())).collect()
}

impl Core {
    pub fn browser_statuses(&self) -> Vec<BrowserStatus> {
        let seen = self.db.browser_seen().unwrap_or_default();
        let now = crate::util::now();
        let mut out: Vec<BrowserStatus> = BROWSERS
            .iter()
            .map(|b| {
                let s = seen.iter().find(|x| x.0 == b.id);
                let last = s.and_then(|x| x.1);
                BrowserStatus {
                    id: b.id.into(),
                    name: b.name.into(),
                    installed: is_installed(b),
                    host_registered: host_registered(b, &self.paths.data_dir),
                    connected: last.map(|t| now - t <= CONNECTED_WINDOW_SECS).unwrap_or(false),
                    last_seen: last,
                    extension_version: s.and_then(|x| x.2.clone()),
                    supported: true,
                    note: None,
                }
            })
            .collect();
        let safari_seen = seen.iter().find(|x| x.0 == "safari").and_then(|x| x.1);
        let at = out.iter().position(|b| b.id == "chromium").unwrap_or(out.len());
        out.insert(
            at,
            BrowserStatus {
                id: "safari".into(),
                name: "Safari".into(),
                installed: cfg!(target_os = "macos"),
                host_registered: false,
                connected: safari_seen.map(|t| now - t <= CONNECTED_WINDOW_SECS).unwrap_or(false),
                last_seen: safari_seen,
                extension_version: None,
                supported: false,
                note: Some("Safari needs the XDM Safari extension, which is built with Xcode and an Apple developer account. It isn't included in this build yet.".into()),
            },
        );
        out
    }

    /// The unpacked extension folder the person loads into their browser.
    pub fn extension_dir(&self, flavour: &str) -> Option<PathBuf> {
        let mut cands = vec![];
        if let Some(r) = &self.paths.resource_dir {
            cands.push(r.join("extension/dist").join(flavour));
        }
        cands.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("extension/dist").join(flavour));
        let src = cands.into_iter().find(|p| p.join("manifest.json").exists())?;
        // Copy into the data folder so the browser keeps a stable path across app updates.
        let dest = self.paths.data_dir.join("extension").join(flavour);
        let _ = copy_dir(&src, &dest);
        Some(if dest.join("manifest.json").exists() { dest } else { src })
    }
}

fn copy_dir(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let t = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &t)?;
        } else {
            std::fs::copy(e.path(), t)?;
        }
    }
    Ok(())
}

/// Open a browser's extensions page so the person can add the extension.
pub fn open_extensions_page(id: &str) -> Result<(), String> {
    let (app, url) = match id {
        "chrome" => ("Google Chrome", "chrome://extensions"),
        "edge" => ("Microsoft Edge", "edge://extensions"),
        "brave" => ("Brave Browser", "brave://extensions"),
        "chromium" => ("Chromium", "chrome://extensions"),
        "vivaldi" => ("Vivaldi", "vivaldi://extensions"),
        "opera" => ("Opera", "opera://extensions"),
        "firefox" => ("Firefox", "about:debugging#/runtime/this-firefox"),
        _ => return Err("Unknown browser".into()),
    };
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open").args(["-a", app, url]).spawn().map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "windows")]
    {
        let exe = match id {
            "edge" => "msedge",
            "firefox" => "firefox",
            "brave" => "brave",
            "vivaldi" => "vivaldi",
            "opera" => "opera",
            _ => "chrome",
        };
        std::process::Command::new("cmd").args(["/C", "start", "", exe, url]).spawn().map_err(|e| e.to_string())?;
        let _ = app;
    }
    #[cfg(target_os = "linux")]
    {
        let bin = BROWSERS.iter().find(|b| b.id == id).and_then(|b| b.linux_bins.first()).copied().unwrap_or("xdg-open");
        std::process::Command::new(bin).arg(url).spawn().map_err(|e| e.to_string())?;
        let _ = app;
    }
    #[cfg(target_os = "android")]
    {
        let _ = (app, url);
        return Err("Browser extensions aren't available on Android. Use Share → XDM instead.".into());
    }
    Ok(())
}

/// Reveal a path in Finder / Explorer / the file manager. Never opens (runs) the file.
pub fn reveal(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open").arg("-R").arg(path).spawn().map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn().map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "linux")]
    {
        let dir = if path.is_dir() { path.to_path_buf() } else { path.parent().map(|p| p.to_path_buf()).unwrap_or_default() };
        std::process::Command::new("xdg-open").arg(dir).spawn().map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "android")]
    {
        let _ = path;
        return Err("Opening the downloads folder from here isn't available on Android yet. Use a Files app.".into());
    }
    Ok(())
}

/// Open a file with the system's default app for its type (explicit user action only).
pub fn open_with_default_app(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("/usr/bin/open").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let r = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(target_os = "linux")]
    let r = std::process::Command::new("xdg-open").arg(path).spawn();
    #[cfg(target_os = "android")]
    {
        let _ = path;
        return Err("Opening a finished file from here isn't available on Android yet. Open it from your Files app.".into());
    }
    #[cfg(not(target_os = "android"))]
    r.map(|_| ()).map_err(|e| format!("Couldn't open the file: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests_go_only_where_a_browser_is() {
        let root = tempfile::tempdir().unwrap();
        let dirs = ["Main/NativeMessagingHosts", "Beta/NativeMessagingHosts", "Dev/NativeMessagingHosts"];
        // Nothing installed and no profile folders: nothing is written anywhere.
        assert!(pick_dirs(root.path(), &dirs, false).is_empty());
        // Installed but never opened: the main folder only.
        assert_eq!(pick_dirs(root.path(), &dirs, true), vec![root.path().join(dirs[0])]);
        // A second edition that has been run is picked up as well, installed or not.
        std::fs::create_dir_all(root.path().join("Beta")).unwrap();
        assert_eq!(pick_dirs(root.path(), &dirs, true), vec![root.path().join(dirs[0]), root.path().join(dirs[1])]);
        assert_eq!(pick_dirs(root.path(), &dirs, false), vec![root.path().join(dirs[1])]);
    }

    #[test]
    fn manifest_names_the_right_extension() {
        let data = tempfile::tempdir().unwrap();
        let chrome = BROWSERS.iter().find(|b| b.id == "chrome").unwrap();
        let firefox = BROWSERS.iter().find(|b| b.id == "firefox").unwrap();
        let c = manifest_json(chrome, data.path());
        assert_eq!(c["name"], HOST_NAME);
        assert_eq!(c["type"], "stdio");
        assert_eq!(c["allowed_origins"][0], format!("chrome-extension://{CHROMIUM_EXTENSION_ID}/"));
        assert!(c.get("allowed_extensions").is_none());
        let f = manifest_json(firefox, data.path());
        assert_eq!(f["allowed_extensions"][0], FIREFOX_EXTENSION_ID);
        assert!(f.get("allowed_origins").is_none());
        // Written and read back, it counts as current; a manifest for another program doesn't.
        let dir = tempfile::tempdir().unwrap();
        write_manifests(chrome, &[dir.path().to_path_buf()], data.path()).unwrap();
        assert!(manifest_current(dir.path(), chrome, data.path()));
        assert!(!manifest_current(dir.path(), firefox, data.path()));
    }

    #[test]
    fn extra_chromium_id_is_added_to_allowed_origins() {
        let data = tempfile::tempdir().unwrap();
        let extra = "abcdefghijklmnopabcdefghijklmnop";
        assert!(valid_chromium_extension_id(extra));
        assert!(!valid_chromium_extension_id("not-an-id"));
        std::fs::write(origins_file(data.path()), serde_json::json!({"ids": [extra]}).to_string()).unwrap();
        let chrome = BROWSERS.iter().find(|b| b.id == "chrome").unwrap();
        let origins = manifest_json(chrome, data.path())["allowed_origins"].as_array().unwrap().clone();
        assert_eq!(origins.len(), 2);
        assert!(origins.iter().any(|o| o == &format!("chrome-extension://{CHROMIUM_EXTENSION_ID}/")));
        assert!(origins.iter().any(|o| o == &format!("chrome-extension://{extra}/")));
    }

    #[test]
    fn every_browser_has_a_place_on_each_system() {
        for b in BROWSERS {
            assert!(!b.mac_dirs.is_empty() && !b.linux_dirs.is_empty() && !b.win_keys.is_empty(), "{}", b.id);
        }
        assert!(unstable_location(std::path::Path::new("/Volumes/XDM/XDM.app/Contents/MacOS/xdm")) == cfg!(target_os = "macos"));
        assert!(!unstable_location(std::path::Path::new("/Applications/XDM.app/Contents/MacOS/xdm")));
    }
}
