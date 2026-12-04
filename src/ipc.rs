//! Secure local IPC between the native messaging host (started by the browser) and the
//! running app: loopback-only HTTP with a random bearer token in an owner-only file.
//! The extension itself never sees the token.

use crate::browser;
use crate::core::{AddRequest, Core};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Fixed loopback port the extension uses to register its id when native messaging
/// rejects it (wrong/random Chrome extension id). Only binds 127.0.0.1.
pub const BOOTSTRAP_PORT: u16 = 18765;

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

/// Let the browser extension introduce itself without native messaging (used when
/// Chrome says the host is "forbidden" because the extension id isn't listed yet).
pub async fn start_bootstrap(core: Arc<Core>) -> anyhow::Result<u16> {
    let app = Router::new()
        .route("/extension/ping", get(|| async { Json(json!({"ok": true, "app": "xdm"})) }))
        .route("/extension/register", post(register_extension))
        .with_state(core);
    let mut bound = None;
    for port in BOOTSTRAP_PORT..BOOTSTRAP_PORT + 10 {
        match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => {
                bound = Some((port, listener));
                break;
            }
            Err(_) => continue,
        }
    }
    let (port, listener) = bound.ok_or_else(|| anyhow::anyhow!("couldn't bind extension bootstrap port"))?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(port)
}

async fn register_extension(State(core): State<Arc<Core>>, Json(body): Json<Value>) -> Result<Json<Value>, StatusCode> {
    let id = body["id"].as_str().unwrap_or("").trim();
    if id.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    match browser::allow_chromium_extension(&core.paths.data_dir, id) {
        Ok(added) => Ok(Json(json!({
            "ok": true,
            "added": added,
            "id": id,
            "retry_native": true,
            "app_version": env!("CARGO_PKG_VERSION"),
        }))),
        Err(e) => Ok(Json(json!({"ok": false, "error": e}))),
    }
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
            // Browser bar / link capture / intercept: never focus the main window.
            let quiet = msg["quiet"].as_bool() == Some(true)
                || matches!(source.as_str(), "bar" | "link" | "intercept" | "media");
            let streamish = lower.ends_with(".m3u8")
                || lower.ends_with(".mpd")
                || msg["media"].is_object()
                || msg["mime"].as_str().map(|m| m.starts_with("video/") || m.starts_with("audio/") || m.contains("mpegurl") || m.contains("dash+xml")).unwrap_or(false);
            if !quiet && (source == "popup" || streamish) {
                // Let the person pick a quality/format in the app.
                core.emit(
                    "external-add",
                    json!({"url": url, "referrer": nz("referrer").or(nz("page_url")), "cookies": nz("cookies"), "user_agent": nz("user_agent"), "title": nz("page_title"), "analyze": true}),
                );
                return ack(true, false, "Opened in XDM");
            }
            if quiet && streamish {
                return quiet_add_best(
                    core,
                    &id,
                    &url,
                    nz("referrer").or(nz("page_url")),
                    nz("cookies"),
                    nz("user_agent"),
                    nz("page_title"),
                )
                .await;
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
                    if quiet {
                        core.notify("Download started", "XDM is downloading in the background.");
                    }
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
        // Quiet format list for the browser bar (IDM-style). Never opens the main window.
        "list_formats" => list_formats(core, &msg, licensed).await,
        // Start a chosen quality from the bar without focusing the app.
        "pick_format" => pick_format(core, &msg, licensed),
        other => json!({"type": "error", "message": format!("Unknown message type '{other}'")}),
    }
}

fn format_bytes_short(n: u64) -> String {
    const U: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = n as f64;
    let mut i = 0usize;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 || v >= 10.0 {
        format!("{} {}", v.round() as u64, U[i])
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// Compact quality rows for the extension dropdown — one option per resolution / audio.
fn compact_browser_formats(a: &crate::analysis::Analysis) -> Vec<Value> {
    let Some(m) = a.media.as_ref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen_h = std::collections::HashSet::<u32>::new();
    let mut seen_audio = false;
    for v in &m.variants {
        let audio_only = v.kind == "audio";
        let choices = if audio_only { &v.audio_outputs } else { &v.video_outputs };
        let Some(choice) = choices.iter().find(|c| c.available) else {
            continue;
        };
        if audio_only {
            if seen_audio {
                continue;
            }
            seen_audio = true;
        } else if let Some(h) = v.height {
            if !seen_h.insert(h) {
                continue;
            }
        }
        let mut label = v.label.clone();
        if let Some(sz) = v.size {
            label = format!("{label} · {}", format_bytes_short(sz));
        }
        out.push(json!({
            "id": v.id,
            "label": label,
            "height": v.height,
            "kind": v.kind,
            "size": v.size,
            "output": choice.ext,
            "audio_only": audio_only,
        }));
    }
    out
}

async fn list_formats(core: &Arc<Core>, msg: &Value, licensed: bool) -> Value {
    let id = msg["id"].as_str().unwrap_or("").to_string();
    let fail = |reason: &str| json!({"type": "list_formats_ack", "id": id, "ok": false, "reason": reason});
    if !licensed {
        return fail("XDM needs an active licence.");
    }
    let url = msg["url"].as_str().unwrap_or("").trim().to_string();
    let Ok(u) = url::Url::parse(&url) else {
        return fail("That link isn't valid.");
    };
    if !matches!(u.scheme(), "http" | "https") {
        return fail("Only http and https links can be analysed.");
    }
    let nz = |k: &str| msg[k].as_str().filter(|s| !s.is_empty()).map(String::from);
    // Reuse a fresh analysis of the same URL still sitting in memory (prefetch / re-open).
    if let Some(existing) = {
        let map = core.analyses.lock().unwrap();
        map.values()
            .filter(|a| a.input_url == url && a.media.as_ref().map(|m| !m.variants.is_empty()).unwrap_or(false))
            .max_by_key(|a| a.id.clone())
            .cloned()
    } {
        let formats = compact_browser_formats(&existing);
        if !formats.is_empty() {
            return json!({
                "type": "list_formats_ack",
                "id": id,
                "ok": true,
                "analysis_id": existing.id,
                "title": existing.media.as_ref().and_then(|m| m.title.clone()).or(existing.page_title.clone()).unwrap_or_default(),
                "formats": formats,
            });
        }
    }
    let a = core
        .analyze(crate::analysis::AnalyzeRequest {
            url,
            referrer: nz("referrer").or(nz("page_url")),
            cookies: nz("cookies"),
            user_agent: nz("user_agent"),
        })
        .await;
    if a.kind == "playlist" {
        return fail("This is a playlist. Open XDM to pick which videos to download.");
    }
    if let Some(msg) = a.message.as_deref() {
        if a.media.as_ref().map(|m| m.variants.is_empty()).unwrap_or(true) {
            return fail(msg);
        }
    }
    let formats = compact_browser_formats(&a);
    if formats.is_empty() {
        return fail(a.message.as_deref().unwrap_or("No downloadable qualities were found."));
    }
    json!({
        "type": "list_formats_ack",
        "id": id,
        "ok": true,
        "analysis_id": a.id,
        "title": a.media.as_ref().and_then(|m| m.title.clone()).or(a.page_title.clone()).unwrap_or_default(),
        "formats": formats,
    })
}

fn pick_format(core: &Arc<Core>, msg: &Value, licensed: bool) -> Value {
    let id = msg["id"].as_str().unwrap_or("").to_string();
    let ack = |ok: bool, reason: &str| json!({"type": "pick_format_ack", "id": id, "ok": ok, "reason": reason});
    if !licensed {
        return ack(false, "XDM needs an active licence.");
    }
    let analysis_id = msg["analysis_id"].as_str().unwrap_or("").trim();
    let variant_id = msg["variant_id"].as_str().unwrap_or("").trim();
    let output = msg["output"].as_str().unwrap_or("").trim();
    if analysis_id.is_empty() || variant_id.is_empty() || output.is_empty() {
        return ack(false, "Pick a quality first.");
    }
    let audio_only = msg["audio_only"].as_bool().unwrap_or(false);
    match core.add_media(analysis_id, variant_id, output, audio_only, None, None, None, true) {
        Ok(did) => {
            core.emit("download-added", json!({"id": did}));
            core.notify("Download started", "XDM is downloading in the background.");
            ack(true, "")
        }
        Err(e) => ack(false, &e),
    }
}

/// Analyse a stream/page in the background and queue the best video quality — no UI.
async fn quiet_add_best(
    core: &Arc<Core>,
    req_id: &str,
    url: &str,
    referrer: Option<String>,
    cookies: Option<String>,
    user_agent: Option<String>,
    title: Option<String>,
) -> Value {
    let ack = |accepted: bool, reason: &str| {
        json!({"type": "download_ack", "id": req_id, "accepted": accepted, "duplicate": false, "reason": reason})
    };
    let a = core
        .analyze(crate::analysis::AnalyzeRequest {
            url: url.to_string(),
            referrer: referrer.clone(),
            cookies: cookies.clone(),
            user_agent: user_agent.clone(),
        })
        .await;
    if a.kind == "playlist" {
        return ack(false, "This is a playlist. Open XDM to pick videos.");
    }
    let formats = compact_browser_formats(&a);
    let best = formats
        .iter()
        .find(|f| f["audio_only"].as_bool() != Some(true))
        .or_else(|| formats.first());
    let Some(best) = best else {
        // Plain file URL — queue directly.
        if a.kind == "file" {
            return match core.add(AddRequest {
                url: url.to_string(),
                file_name: title,
                referrer,
                cookies,
                user_agent,
                source: Some("browser:bar".into()),
                start: true,
                ..Default::default()
            }) {
                Ok(did) => {
                    core.emit("download-added", json!({"id": did}));
                    core.notify("Download started", "XDM is downloading in the background.");
                    ack(true, "")
                }
                Err(e) => ack(false, &e),
            };
        }
        return ack(false, a.message.as_deref().unwrap_or("No downloadable stream was found. Play the video, then try again."));
    };
    let variant_id = best["id"].as_str().unwrap_or("");
    let output = best["output"].as_str().unwrap_or("");
    let audio_only = best["audio_only"].as_bool().unwrap_or(false);
    match core.add_media(&a.id, variant_id, output, audio_only, title, None, None, true) {
        Ok(did) => {
            core.emit("download-added", json!({"id": did}));
            core.notify("Download started", "XDM is downloading in the background.");
            ack(true, "")
        }
        Err(e) => ack(false, &e),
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
    // yt-dlp analysis for the browser quality dropdown often needs longer than a normal download ack.
    let long_client = reqwest::Client::builder().no_proxy().timeout(std::time::Duration::from_secs(90)).build().unwrap();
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
        let http = if matches!(t.as_str(), "list_formats" | "pick_format") { &long_client } else { &client };
        let mut reply = rt.block_on(forward(http, &data_dir, &m));
        // The app isn't running. A download always starts it. So does the extension's first
        // greeting, unless that was turned off, so the browser is connected with nothing to
        // open by hand. Later pings never do: quitting XDM keeps it closed.
        let start = match t.as_str() {
            "download" | "list_formats" | "pick_format" => true,
            "hello" => autostart_allowed(&data_dir),
            _ => false,
        };
        if reply.is_none() && start {
            launch_app();
            for _ in 0..24 {
                std::thread::sleep(std::time::Duration::from_millis(500));
                reply = rt.block_on(forward(http, &data_dir, &m));
                if reply.is_some() {
                    break;
                }
            }
        }
        let reply = reply.unwrap_or_else(|| match t.as_str() {
            "hello" => json!({"type": "hello_ack", "app_running": false, "app_version": env!("CARGO_PKG_VERSION"), "licensed": false, "intercept": {"enabled": false, "min_size_bytes": 0, "extensions": []}}),
            "ping" => json!({"type": "pong", "app_running": false, "licensed": false}),
            "download" => json!({"type": "download_ack", "id": msg["id"], "accepted": false, "duplicate": false, "reason": "XDM isn't running. Open the app and try again."}),
            "list_formats" => json!({"type": "list_formats_ack", "id": msg["id"], "ok": false, "reason": "XDM isn't running. Open the app once."}),
            "pick_format" => json!({"type": "pick_format_ack", "id": msg["id"], "ok": false, "reason": "XDM isn't running. Open the app once."}),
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
