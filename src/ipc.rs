//! Secure local IPC between the native messaging host (started by the browser) and the
//! running app: loopback-only HTTP with a random bearer token in an owner-only file.
//! The extension itself never sees the token.

use crate::core::{AddRequest, Core};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub fn default_data_dir() -> PathBuf {
    #[cfg(target_os = "android")]
    if let Some(env) = crate::android::env() {
        return env.data_dir.clone();
    }
    dirs::data_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".local/share")).join("XDM")
}

fn ipc_file(data_dir: &Path) -> PathBuf {
    data_dir.join("ipc.json")
}

#[derive(Clone)]
struct IpcState {
    core: Arc<Core>,
    token: String,
}

/// Start the loopback server and write its address + token for the native host.
pub async fn start_server(core: Arc<Core>) -> anyhow::Result<u16> {
    let token = hex::encode(rand::random::<[u8; 32]>());
    let st = IpcState { core: core.clone(), token: token.clone() };
    let app = Router::new().route("/native", post(handle)).with_state(st);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let info = json!({"port": port, "token": token, "pid": std::process::id(), "version": env!("CARGO_PKG_VERSION")});
    let path = ipc_file(&core.paths.data_dir);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, info.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, &path)?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(port)
}

pub fn remove_ipc_file(data_dir: &Path) {
    // Only remove it if it is ours.
    if let Ok(s) = std::fs::read_to_string(ipc_file(data_dir)) {
        if let Ok(v) = serde_json::from_str::<Value>(&s) {
            if v["pid"].as_u64() == Some(std::process::id() as u64) {
                let _ = std::fs::remove_file(ipc_file(data_dir));
            }
        }
    }
}

fn constant_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn handle(State(st): State<IpcState>, headers: HeaderMap, Json(msg): Json<Value>) -> Result<Json<Value>, StatusCode> {
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
    if !constant_eq(auth.trim_start_matches("Bearer "), &st.token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(Json(handle_message(&st.core, msg).await))
}

fn known_browser(b: &str) -> &str {
    match b {
        "chrome" | "edge" | "brave" | "firefox" | "opera" | "vivaldi" | "chromium" | "safari" => b,
        _ => "chromium",
    }
}

fn intercept_rules(core: &Core, licensed: bool) -> Value {
    let s = core.settings();
    json!({"enabled": s.intercept_enabled && licensed, "min_size_bytes": s.intercept_min_size_kb * 1024, "extensions": s.intercept_extensions})
}

pub async fn handle_message(core: &Arc<Core>, msg: Value) -> Value {
    let licensed = core.license.require_entitled().is_ok();
    match msg["type"].as_str().unwrap_or("") {
        "hello" => {
            let b = known_browser(msg["browser"].as_str().unwrap_or("chromium"));
            let _ = core.db.touch_browser(b, msg["extension_version"].as_str());
            core.emit("browser-connected", json!({"browser": b}));
            json!({
                "type": "hello_ack",
                "app_running": true,
                "app_version": env!("CARGO_PKG_VERSION"),
                "licensed": licensed,
                "intercept": intercept_rules(core, licensed),
            })
        }
        "ping" => {
            if let Some(b) = msg["browser"].as_str() {
                let _ = core.db.touch_browser(known_browser(b), None);
            } else {
                // Pings carry no browser name; refresh whichever browser said hello most recently.
                if let Some((id, _, _)) = core.db.browser_seen().unwrap_or_default().into_iter().max_by_key(|x| x.1) {
                    let _ = core.db.touch_browser(&id, None);
                }
            }
            // The rules ride along so a change in Settings, or the app starting after the
            // browser did, reaches the extension within one ping.
            json!({"type": "pong", "app_running": true, "licensed": licensed, "intercept": intercept_rules(core, licensed)})
        }
        "download" => {
            let id = msg["id"].as_str().unwrap_or("").to_string();
            let url = msg["url"].as_str().unwrap_or("").trim().to_string();
            let ack = |accepted: bool, duplicate: bool, reason: &str| json!({"type": "download_ack", "id": id, "accepted": accepted, "duplicate": duplicate, "reason": reason});
            let Ok(u) = url::Url::parse(&url) else { return ack(false, false, "That link isn't valid.") };
            // Magnet links and .torrent files go to the torrent engine, never converted.
            let lower_path = u.path().to_ascii_lowercase();
            let is_torrent_file = matches!(u.scheme(), "http" | "https") && (lower_path.ends_with(".torrent") || msg["mime"].as_str().map(|m| m.contains("bittorrent")).unwrap_or(false));
            if crate::torrents::is_magnet(&url) || is_torrent_file {
                if !licensed {
                    return ack(false, false, "XDM needs an active licence.");
                }
                return match core.add_torrent_source(&url).await {
                    Ok(_) => {
                        core.emit("torrent-added", json!({"source": url}));
                        ack(true, false, "")
                    }
                    Err(e) => ack(false, false, &e),
                };
            }
            if !matches!(u.scheme(), "http" | "https") {
                return ack(false, false, "Only http and https links can be sent to XDM.");
            }
            if !licensed {
                core.emit("show-window", json!({"view": "license"}));
                return ack(false, false, "XDM needs an active licence. Open XDM to activate it.");
            }
            if let Some(d) = core.find_duplicate(&url) {
                if d.status != "completed" {
                    return ack(true, true, "Already in XDM");
                }
            }
            let nz = |k: &str| msg[k].as_str().filter(|s| !s.is_empty()).map(String::from);
            let source = msg["source"].as_str().unwrap_or("browser").to_string();
            let lower = u.path().to_ascii_lowercase();
            let needs_choice = source == "popup" || lower.ends_with(".m3u8") || lower.ends_with(".mpd") || msg["media"].is_object();
            if needs_choice {
                // Let the person pick a quality/format in the app.
                core.emit(
                    "external-add",
                    json!({"url": url, "referrer": nz("referrer").or(nz("page_url")), "cookies": nz("cookies"), "user_agent": nz("user_agent"), "title": nz("page_title"), "analyze": true}),
                );
                return ack(true, false, "Opened in XDM");
            }
            let req = AddRequest {
                url: url.clone(),
                file_name: nz("filename"),
                referrer: nz("referrer").or(nz("page_url")),
                cookies: nz("cookies"),
                user_agent: nz("user_agent"),
                mime: nz("mime"),
                size: msg["file_size"].as_u64().filter(|s| *s > 0),
                source: Some(format!("browser:{source}")),
                start: true,
                ..Default::default()
            };
            match core.add(req) {
                Ok(did) => {
                    core.emit("download-added", json!({"id": did}));
                    ack(true, false, "")
                }
                Err(e) => ack(false, false, &e),
            }
        }
        "detected" => {
            // The extension found media or a downloadable file on a page. Keep it in the
            // detected-media panel and let the window offer a download (never automatic).
            let url = msg["url"].as_str().unwrap_or("").trim().to_string();
            let ok = url::Url::parse(&url).map(|u| matches!(u.scheme(), "http" | "https" | "magnet")).unwrap_or(false);
            if !ok {
                return json!({"type": "detected_ack", "stored": false});
            }
            let item = json!({
                "url": url,
                "kind": msg["kind"].as_str().unwrap_or("file"),
                "mime": msg["mime"].as_str().unwrap_or(""),
                "label": msg["label"].as_str().unwrap_or(""),
                "size": msg["file_size"].as_u64(),
                "page_url": msg["page_url"].as_str().unwrap_or(""),
                "page_title": msg["page_title"].as_str().unwrap_or(""),
                "browser": msg["browser"].as_str().unwrap_or(""),
                "protected": msg["protected"].as_bool().unwrap_or(false),
                "at": crate::util::now(),
            });
            {
                let mut d = core.detections.lock().unwrap();
                d.retain(|x| x["url"] != item["url"]);
                d.push_front(item.clone());
                d.truncate(100);
            }
            core.emit("media-detected", item);
            json!({"type": "detected_ack", "stored": true})
        }
        other => json!({"type": "error", "message": format!("Unknown message type '{other}'")}),
    }
}

// ---------------------------------------------------------------- native host process

fn read_msg(r: &mut impl Read) -> Option<Value> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).ok()?;
    let n = u32::from_ne_bytes(len) as usize;
    if n == 0 || n > 4 * 1024 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

fn write_msg(w: &mut impl Write, v: &Value) -> std::io::Result<()> {
    let b = serde_json::to_vec(v)?;
    w.write_all(&(b.len() as u32).to_ne_bytes())?;
    w.write_all(&b)?;
    w.flush()
}

async fn forward(client: &reqwest::Client, data_dir: &Path, msg: &Value) -> Option<Value> {
    let s = std::fs::read_to_string(ipc_file(data_dir)).ok()?;
    let v: Value = serde_json::from_str(&s).ok()?;
    let port = v["port"].as_u64()?;
    let token = v["token"].as_str()?;
    let r = client.post(format!("http://127.0.0.1:{port}/native")).bearer_auth(token).json(msg).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.json().await.ok()
}

/// What the native host needs to know while the app is closed. Written by the app.
fn host_prefs_file(data_dir: &Path) -> PathBuf {
    data_dir.join("host.json")
}

pub fn write_host_prefs(data_dir: &Path, autostart: bool) {
    let _ = std::fs::write(host_prefs_file(data_dir), json!({"autostart": autostart}).to_string());
}

/// May a browser start XDM by itself? Yes unless the person turned that off.
fn autostart_allowed(data_dir: &Path) -> bool {
    std::fs::read_to_string(host_prefs_file(data_dir)).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v["autostart"].as_bool()).unwrap_or(true)
}

/// Start the app without its window: it waits in the background until it is needed.
fn launch_app() {
    let exe = std::env::current_exe().unwrap_or_default();
    #[cfg(target_os = "macos")]
    {
        if let Some(bundle) = exe.ancestors().find(|p| p.extension().map(|e| e == "app").unwrap_or(false)) {
            let _ = std::process::Command::new("/usr/bin/open").arg("-g").arg("-j").arg(bundle).args(["--args", "--background"]).spawn();
            return;
        }
    }
    let _ = std::process::Command::new(exe).arg("--background").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
}

/// Entry point when a browser starts XDM as its native messaging host.
pub fn run_native_host() -> i32 {
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(r) => r,
        Err(_) => return 1,
    };
    let data_dir = default_data_dir();
    let client = reqwest::Client::builder().no_proxy().timeout(std::time::Duration::from_secs(20)).build().unwrap();
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    let mut browser = String::from("chromium");
    while let Some(msg) = read_msg(&mut stdin) {
        let t = msg["type"].as_str().unwrap_or("").to_string();
        if t == "hello" {
            browser = msg["browser"].as_str().unwrap_or("chromium").to_string();
        }
        let mut m = msg.clone();
        if t == "ping" {
            m["browser"] = json!(browser);
        }
        let mut reply = rt.block_on(forward(&client, &data_dir, &m));
        // The app isn't running. A download always starts it. So does the extension's first
        // greeting, unless that was turned off, so the browser is connected with nothing to
        // open by hand. Later pings never do: quitting XDM keeps it closed.
        let start = match t.as_str() {
            "download" => true,
            "hello" => autostart_allowed(&data_dir),
            _ => false,
        };
        if reply.is_none() && start {
            launch_app();
            for _ in 0..24 {
                std::thread::sleep(std::time::Duration::from_millis(500));
                reply = rt.block_on(forward(&client, &data_dir, &m));
                if reply.is_some() {
                    break;
                }
            }
        }
        let reply = reply.unwrap_or_else(|| match t.as_str() {
            "hello" => json!({"type": "hello_ack", "app_running": false, "app_version": env!("CARGO_PKG_VERSION"), "licensed": false, "intercept": {"enabled": false, "min_size_bytes": 0, "extensions": []}}),
            "ping" => json!({"type": "pong", "app_running": false, "licensed": false}),
            "download" => json!({"type": "download_ack", "id": msg["id"], "accepted": false, "duplicate": false, "reason": "XDM isn't running. Open the app and try again."}),
            _ => json!({"type": "error", "message": "XDM isn't running."}),
        });
        if write_msg(&mut stdout, &reply).is_err() {
            break;
        }
    }
    0
}

/// Does this command line look like a browser starting the native host?
pub fn is_native_host_invocation(args: &[String]) -> bool {
    args.iter().skip(1).any(|a| a == "--native-host" || a.starts_with("chrome-extension://") || a.ends_with(&format!("{}.json", crate::browser::HOST_NAME)) || a == crate::browser::FIREFOX_EXTENSION_ID)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framing_roundtrip() {
        let mut buf = vec![];
        write_msg(&mut buf, &json!({"type": "ping"})).unwrap();
        let v = read_msg(&mut buf.as_slice()).unwrap();
        assert_eq!(v["type"], "ping");
    }
    #[test]
    fn browsers_may_start_the_app_unless_turned_off() {
        let dir = tempfile::tempdir().unwrap();
        assert!(autostart_allowed(dir.path()), "allowed before the app has ever saved a preference");
        write_host_prefs(dir.path(), false);
        assert!(!autostart_allowed(dir.path()));
        write_host_prefs(dir.path(), true);
        assert!(autostart_allowed(dir.path()));
        std::fs::write(host_prefs_file(dir.path()), "not json").unwrap();
        assert!(autostart_allowed(dir.path()));
    }
    #[test]
    fn detects_host_args() {
        assert!(is_native_host_invocation(&["x".into(), "chrome-extension://abc/".into()]));
        assert!(is_native_host_invocation(&["x".into(), "/p/com.xdmmanager.host.json".into(), "xdm@xdmmanager.app".into()]));
        assert!(!is_native_host_invocation(&["x".into()]));
    }
}
