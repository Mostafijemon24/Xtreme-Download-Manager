//! Commands the interface calls. Every one performs its real operation.

use crate::analysis::{AnalyzeRequest, ADAPTERS};
use crate::core::{AddRequest, Core, RunMode};
use crate::model::{Queue, Settings};
use crate::{browser, media, selftest};
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};

pub struct AppState {
    pub core: Arc<Core>,
}

type R<T> = Result<T, String>;

fn c<'a>(s: &'a State<'_, AppState>) -> &'a Arc<Core> {
    &s.core
}

#[tauri::command]
pub async fn snapshot(state: State<'_, AppState>) -> R<Value> {
    let core = c(&state);
    let s = core.settings();
    let ifaces = core.net.interfaces(false);
    let mobile_used = core.mobile_used_this_month();
    let hybrid_paths = ifaces.iter().filter(|i| i.healthy && matches!(i.kind.as_str(), "wifi" | "ethernet" | "mobile")).count();
    Ok(json!({
        "downloads": core.all(),
        "stats": core.stats(),
        "net": {
            "interfaces": ifaces,
            "aggregate_speed": core.net.aggregate_speed(),
            "mode": s.network_mode,
            "mobile_used": mobile_used,
            "mobile_limit": s.mobile_limit_mb * 1024 * 1024,
            "hybrid_available": hybrid_paths >= 2,
        },
        "license": core.license.summary(),
        "queues": core.db.load_queues().unwrap_or_default(),
        "torrents": core.torrents.list(),
        "detections": core.detections.lock().unwrap().iter().cloned().collect::<Vec<_>>(),
    }))
}

#[tauri::command]
pub async fn analyze(state: State<'_, AppState>, req: AnalyzeRequest) -> R<crate::analysis::Analysis> {
    Ok(c(&state).analyze(req).await)
}

#[tauri::command]
pub async fn add_download(state: State<'_, AppState>, req: AddRequest) -> R<i64> {
    let core = c(&state);
    if req.start {
        core.license.require_entitled()?;
    }
    core.add(req)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn add_media(state: State<'_, AppState>, analysis_id: String, variant_id: String, output: String, audio_only: bool, file_name: Option<String>, save_dir: Option<String>, queue_id: Option<i64>, start: bool) -> R<i64> {
    let core = c(&state);
    if start {
        core.license.require_entitled()?;
    }
    core.add_media(&analysis_id, &variant_id, &output, audio_only, file_name, save_dir, queue_id, start)
}

/// Queue chosen entries of an analysed playlist or channel.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn add_playlist(state: State<'_, AppState>, analysis_id: String, indexes: Vec<usize>, quality: String, output: String, save_dir: Option<String>, queue_id: Option<i64>, start: bool) -> R<Vec<i64>> {
    let core = c(&state);
    if start {
        core.license.require_entitled()?;
    }
    core.add_playlist(&analysis_id, &indexes, &quality, &output, save_dir, queue_id, start)
}

/// The yt-dlp engine: where it is, its version, and whether it is being installed.
#[tauri::command]
pub async fn ytdlp_status(state: State<'_, AppState>) -> R<crate::ytdlp::Status> {
    Ok(crate::ytdlp::status(c(&state)).await)
}

/// Install or update XDM's own copy of yt-dlp (official release, checksum verified).
#[tauri::command]
pub async fn ytdlp_install(state: State<'_, AppState>) -> R<crate::ytdlp::Status> {
    crate::ytdlp::install(c(&state)).await
}

#[tauri::command]
pub async fn check_duplicate(state: State<'_, AppState>, url: String) -> R<Option<crate::model::Download>> {
    Ok(c(&state).find_duplicate(url.trim()))
}

#[tauri::command]
pub async fn start_download(state: State<'_, AppState>, id: i64) -> R<()> {
    c(&state).start(id)
}

#[tauri::command]
pub async fn pause_download(state: State<'_, AppState>, id: i64) -> R<()> {
    c(&state).pause(id);
    Ok(())
}

#[tauri::command]
pub async fn delete_download(state: State<'_, AppState>, id: i64, delete_file: bool) -> R<()> {
    c(&state).delete(id, delete_file)
}

#[tauri::command]
pub async fn start_all(state: State<'_, AppState>) -> R<usize> {
    let core = c(&state);
    let n = core.start_all()?;
    core.dispatch();
    Ok(n)
}

#[tauri::command]
pub async fn pause_all(state: State<'_, AppState>) -> R<usize> {
    Ok(c(&state).pause_all())
}

#[tauri::command]
pub async fn set_download_queue(state: State<'_, AppState>, id: i64, queue_id: Option<i64>) -> R<()> {
    c(&state).update(id, |d| {
        d.queue_id = queue_id;
        if queue_id.is_some() && matches!(d.status.as_str(), "paused" | "failed") {
            d.status = "queued".into();
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn rename_download(state: State<'_, AppState>, id: i64, new_name: String) -> R<String> {
    let core = c(&state);
    let d = core.get(id).ok_or("Download not found")?;
    let name = crate::util::sanitize_file_name(&new_name);
    let dir = std::path::PathBuf::from(&d.save_dir);
    if d.status == "completed" {
        let target = dir.join(&name);
        if target.exists() {
            return Err("A file with that name already exists in the folder.".into());
        }
        if !crate::util::is_within(&dir, &target) {
            return Err("That name isn't allowed.".into());
        }
        std::fs::rename(d.full_path(), &target).map_err(|e| format!("Couldn't rename: {e}"))?;
    } else if core.is_running(id) {
        return Err("Pause the download before renaming it.".into());
    } else {
        let _ = std::fs::rename(d.temp_path(), dir.join(format!(".{name}.dpart")));
    }
    core.update(id, |x| x.file_name = name.clone());
    Ok(name)
}

#[tauri::command]
pub async fn download_detail(state: State<'_, AppState>, id: i64) -> R<Value> {
    let core = c(&state);
    let d = core.all().into_iter().find(|d| d.id == id).ok_or("Download not found")?;
    let usage = core.db.net_usage_for(id).unwrap_or_default();
    Ok(json!({"download": d, "file_exists": d.full_path().exists(), "path": d.full_path(), "net_usage": usage.into_iter().map(|(i, k, b)| json!({"iface": i, "kind": k, "bytes": b})).collect::<Vec<_>>()}))
}

#[tauri::command]
pub async fn reveal_download(state: State<'_, AppState>, id: i64) -> R<()> {
    let d = c(&state).get(id).ok_or("Download not found")?;
    let p = d.full_path();
    if p.exists() {
        browser::reveal(&p)
    } else {
        browser::reveal(std::path::Path::new(&d.save_dir))
    }
}

/// Open a finished file with its default app. Only on the person's explicit request;
/// the interface asks for confirmation first for programs and installers.
#[tauri::command]
pub async fn open_download(state: State<'_, AppState>, id: i64) -> R<()> {
    let d = c(&state).get(id).ok_or("Download not found")?;
    if d.status != "completed" {
        return Err("The file isn't finished yet.".into());
    }
    let p = d.full_path();
    if !p.exists() {
        return Err("The file isn't in its folder any more.".into());
    }
    browser::open_with_default_app(&p)
}

#[tauri::command]
pub async fn reveal_path(path: String) -> R<()> {
    browser::reveal(std::path::Path::new(&path))
}

#[tauri::command]
pub async fn create_magnet(state: State<'_, AppState>, id: i64, authorized: bool) -> R<crate::torrent::TorrentInfo> {
    c(&state).create_magnet(id, authorized).await
}

#[tauri::command]
pub async fn export_torrent(state: State<'_, AppState>, id: i64, dest: String) -> R<String> {
    let d = c(&state).get(id).ok_or("Download not found")?;
    let src = d.torrent_path.ok_or("Create the magnet link first.")?;
    let mut dest = std::path::PathBuf::from(dest);
    if dest.extension().map(|e| e != "torrent").unwrap_or(true) {
        dest.set_extension("torrent");
    }
    std::fs::copy(&src, &dest).map_err(|e| format!("Couldn't save the torrent file: {e}"))?;
    Ok(dest.to_string_lossy().into())
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> R<Settings> {
    Ok(c(&state).settings())
}

#[tauri::command]
pub async fn save_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> R<Settings> {
    let core = c(&state);
    let prev = core.settings();
    core.save_settings(settings.clone()).map_err(|e| e.to_string())?;
    core.license.set_server_url(&settings.license_server_url);
    #[cfg(desktop)]
    if prev.start_at_login != settings.start_at_login && core.mode == RunMode::Normal {
        use tauri_plugin_autostart::ManagerExt;
        let r = if settings.start_at_login { app.autolaunch().enable() } else { app.autolaunch().disable() };
        r.map_err(|e| format!("Couldn't change the start-at-login setting: {e}"))?;
    }
    let _ = (&app, &prev);
    Ok(core.settings())
}

#[tauri::command]
pub async fn list_queues(state: State<'_, AppState>) -> R<Vec<Queue>> {
    c(&state).db.load_queues().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn save_queue(state: State<'_, AppState>, queue: Queue) -> R<i64> {
    c(&state).save_queue(queue)
}

#[tauri::command]
pub async fn delete_queue(state: State<'_, AppState>, id: i64) -> R<()> {
    let core = c(&state);
    let _ = core.stop_queue(id);
    core.db.delete_queue(id).map_err(|e| e.to_string())?;
    for d in core.all().into_iter().filter(|d| d.queue_id == Some(id)) {
        core.update(d.id, |x| x.queue_id = None);
    }
    Ok(())
}

#[tauri::command]
pub async fn start_queue(state: State<'_, AppState>, id: i64) -> R<()> {
    c(&state).start_queue(id)
}

#[tauri::command]
pub async fn stop_queue(state: State<'_, AppState>, id: i64) -> R<()> {
    c(&state).stop_queue(id)
}

#[tauri::command]
pub async fn net_interfaces(state: State<'_, AppState>, refresh: bool) -> R<Value> {
    let core = c(&state);
    if refresh {
        core.net.probe_latency().await;
    }
    Ok(json!(core.net.interfaces(refresh)))
}

#[tauri::command]
pub async fn set_network_mode(state: State<'_, AppState>, mode: String) -> R<()> {
    if !matches!(mode.as_str(), "automatic" | "wifi" | "mobile" | "hybrid") {
        return Err("Unknown network mode".into());
    }
    let core = c(&state);
    if let Err(e) = core.net.paths_for_mode(&mode, !core.mobile_limit_reached()) {
        return Err(e);
    }
    let mut s = core.settings();
    s.network_mode = mode;
    core.save_settings(s).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn usage_report(state: State<'_, AppState>, days: i64) -> R<Value> {
    let core = c(&state);
    let by_day = core.db.usage_by_day(days.clamp(1, 365)).unwrap_or_default();
    Ok(json!({
        "by_day": by_day.into_iter().map(|(d, k, b)| json!({"day": d, "kind": k, "bytes": b})).collect::<Vec<_>>(),
        "events": core.db.recent_events(200).unwrap_or_default(),
    }))
}

#[tauri::command]
pub async fn export_report(state: State<'_, AppState>, path: String) -> R<String> {
    let core = c(&state);
    let mut out = String::from("id,file_name,status,category,size_bytes,downloaded_bytes,avg_speed_bps,peak_speed_bps,elapsed_s,verification,sha256,url,network_usage,created,completed\n");
    let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    for d in core.all() {
        let usage = core.db.net_usage_for(d.id).unwrap_or_default().into_iter().map(|(i, k, b)| format!("{i}({k})={b}")).collect::<Vec<_>>().join(" ");
        let ts = |t: Option<i64>| t.and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.to_rfc3339()).unwrap_or_default();
        out.push_str(&format!(
            "{},{},{},{},{},{},{:.0},{:.0},{:.1},{},{},{},{},{},{}\n",
            d.id, q(&d.file_name), d.status, d.category, d.size.map(|s| s.to_string()).unwrap_or_default(), d.downloaded, d.avg_speed, d.peak_speed, d.elapsed_ms as f64 / 1000.0, d.verification, d.sha256.clone().unwrap_or_default(), q(&d.url), q(&usage), ts(Some(d.created_at)), ts(d.completed_at)
        ));
    }
    let mut p = std::path::PathBuf::from(&path);
    if p.extension().is_none() {
        p.set_extension("csv");
    }
    std::fs::write(&p, out).map_err(|e| format!("Couldn't save the report: {e}"))?;
    Ok(p.to_string_lossy().into())
}

#[tauri::command]
pub async fn license_activate(state: State<'_, AppState>, key: String) -> R<crate::license::LicenseSummary> {
    let core = c(&state);
    let r = core.license.activate(&core.db, &key).await?;
    core.dispatch();
    Ok(r)
}

#[tauri::command]
pub async fn license_transfer(state: State<'_, AppState>, key: String, email: String) -> R<Value> {
    let core = c(&state);
    let (s, prev) = core.license.transfer(&core.db, &key, &email).await?;
    Ok(json!({"summary": s, "previous_device": prev}))
}

#[tauri::command]
pub async fn license_trial(state: State<'_, AppState>, email: Option<String>) -> R<crate::license::LicenseSummary> {
    let core = c(&state);
    core.license.start_trial(&core.db, email.filter(|e| !e.trim().is_empty())).await
}

#[tauri::command]
pub async fn license_validate(state: State<'_, AppState>) -> R<crate::license::LicenseSummary> {
    let core = c(&state);
    core.license.validate(&core.db).await
}

#[tauri::command]
pub async fn license_deactivate(state: State<'_, AppState>) -> R<crate::license::LicenseSummary> {
    let core = c(&state);
    core.pause_all();
    core.license.deactivate(&core.db).await
}

#[tauri::command]
pub async fn license_history(state: State<'_, AppState>) -> R<Vec<license_server::proto::ActivationRecord>> {
    c(&state).license.history().await
}

#[tauri::command]
pub async fn license_saved_key(state: State<'_, AppState>) -> R<Option<String>> {
    Ok(c(&state).license.saved_key())
}

#[tauri::command]
pub async fn browser_statuses(state: State<'_, AppState>) -> R<Vec<crate::model::BrowserStatus>> {
    Ok(c(&state).browser_statuses())
}

#[tauri::command]
pub async fn browser_register(state: State<'_, AppState>, id: Option<String>) -> R<Vec<String>> {
    let core = c(&state);
    if core.mode.is_test() {
        return Err("Browser registration is disabled during the self-test.".into());
    }
    match id {
        Some(id) => {
            let b = browser::BROWSERS.iter().find(|b| b.id == id).ok_or("Unknown browser")?;
            browser::register(b, &core.paths.data_dir)?;
            Ok(vec![b.name.to_string()])
        }
        None => Ok(browser::register_all(&core.paths.data_dir)),
    }
}

#[tauri::command]
pub async fn browser_unregister(state: State<'_, AppState>, id: String) -> R<()> {
    let b = browser::BROWSERS.iter().find(|b| b.id == id).ok_or("Unknown browser")?;
    browser::unregister(b, &c(&state).paths.data_dir);
    Ok(())
}

#[tauri::command]
pub async fn open_extensions_page(id: String) -> R<()> {
    browser::open_extensions_page(&id)
}

#[tauri::command]
pub async fn extension_folder(state: State<'_, AppState>, flavour: String, reveal: bool) -> R<String> {
    let f = if flavour == "firefox" { "firefox" } else { "chromium" };
    let p = c(&state).extension_dir(f).ok_or("The extension files aren't included in this build.")?;
    if reveal {
        browser::reveal(&p.join("manifest.json"))?;
    }
    Ok(p.to_string_lossy().into())
}

#[tauri::command]
pub async fn tools_status(state: State<'_, AppState>) -> R<Value> {
    let s = c(&state).settings();
    let ff = media::ffmpeg_path(&s);
    let fp = media::ffprobe_path(&s);
    let version = ff.as_ref().and_then(|f| std::process::Command::new(f).arg("-version").output().ok()).map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").to_string());
    Ok(json!({"ffmpeg": ff, "ffprobe": fp, "ffmpeg_version": version, "adapters": ADAPTERS}))
}

#[tauri::command]
pub async fn app_info(state: State<'_, AppState>) -> R<Value> {
    let core = c(&state);
    Ok(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "data_dir": core.paths.data_dir,
        "mode": match &core.mode { RunMode::Normal => "normal", RunMode::SelfTest(_) => "selftest", RunMode::Screenshot(_) => "screenshot" },
        "download_dir": core.settings().download_dir,
        "startup_notice": core.startup_notice.lock().unwrap().take(),
        "log_dir": crate::startup::log_dir(),
    }))
}

/// What kind of device this is, so the window can lay itself out for a phone and hide what
/// only exists on a computer (browser extensions, start at login, updates).
#[tauri::command]
pub async fn platform_info() -> R<Value> {
    #[cfg(target_os = "android")]
    {
        let env = crate::android::env();
        return Ok(json!({
            "mobile": true,
            "os": "android",
            "shared_downloads": env.map(|e| e.download_dir_shared).unwrap_or(false),
            "tools_bundled": env.and_then(|e| e.native_lib_dir.as_ref()).is_some(),
        }));
    }
    #[cfg(not(target_os = "android"))]
    Ok(json!({ "mobile": false, "os": std::env::consts::OS }))
}

/// Links that arrived through Android's Share sheet since the last call.
#[tauri::command]
pub async fn take_shared_links() -> R<Vec<String>> {
    #[cfg(target_os = "android")]
    return Ok(crate::android::take_shared_links());
    #[cfg(not(target_os = "android"))]
    Ok(vec![])
}

// ------------------------------------------------------------------ self-test / screenshot

#[tauri::command]
pub async fn selftest_env(state: State<'_, AppState>) -> R<Value> {
    let core = c(&state);
    if !core.mode.is_test() {
        return Err("Not in test mode".into());
    }
    selftest::prepare(core).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn selftest_license_checks(state: State<'_, AppState>) -> R<Vec<Value>> {
    let core = c(&state);
    if !core.mode.is_test() {
        return Err("Not in test mode".into());
    }
    Ok(selftest::license_free_checks(core).await)
}

#[tauri::command]
pub async fn selftest_probe(state: State<'_, AppState>, id: i64) -> R<Value> {
    Ok(selftest::probe_download(c(&state), id).await)
}

#[tauri::command]
pub async fn selftest_finish(app: AppHandle, state: State<'_, AppState>, steps: Vec<Value>) -> R<()> {
    let core = c(&state);
    if let RunMode::SelfTest(path) = &core.mode {
        let out = json!({"version": 1, "steps": steps});
        std::fs::write(path, serde_json::to_string_pretty(&out).unwrap()).map_err(|e| e.to_string())?;
        core.shutdown();
        app.exit(0);
    }
    Ok(())
}

#[tauri::command]
pub async fn screenshot_ready(app: AppHandle, state: State<'_, AppState>) -> R<()> {
    let core = c(&state);
    let RunMode::Screenshot(path) = core.mode.clone() else { return Err("Not in screenshot mode".into()) };
    let win = app.get_webview_window("main").ok_or("no window")?;
    let (tx, rx) = std::sync::mpsc::channel();
    crate::platform::capture_webview(&win, path.clone(), tx);
    let res = tokio::task::spawn_blocking(move || rx.recv_timeout(std::time::Duration::from_secs(15))).await.map_err(|e| e.to_string())?;
    match res {
        Ok(Ok(())) => eprintln!("screenshot saved to {}", path.display()),
        Ok(Err(e)) => eprintln!("screenshot failed: {e}"),
        Err(_) => eprintln!("screenshot timed out"),
    }
    core.shutdown();
    app.exit(0);
    Ok(())
}

// ------------------------------------------------------------------ torrents

/// Add a magnet link, a .torrent address (http/https) or a local .torrent file.
#[tauri::command]
pub async fn torrent_add(state: State<'_, AppState>, source: String) -> R<usize> {
    c(&state).add_torrent_source(&source).await
}

#[tauri::command]
pub async fn torrent_pause(state: State<'_, AppState>, id: usize) -> R<()> {
    c(&state).torrents.pause(id).await
}

#[tauri::command]
pub async fn torrent_resume(state: State<'_, AppState>, id: usize) -> R<()> {
    c(&state).torrents.resume(id).await
}

#[tauri::command]
pub async fn torrent_remove(state: State<'_, AppState>, id: usize, delete_files: bool) -> R<()> {
    c(&state).torrents.remove(id, delete_files).await
}

/// Share (seed) a finished download the person owns or may share.
#[tauri::command]
pub async fn torrent_seed(state: State<'_, AppState>, id: i64, authorized: bool) -> R<usize> {
    c(&state).seed_download(id, authorized).await
}

#[tauri::command]
pub async fn detections_clear(state: State<'_, AppState>) -> R<()> {
    c(&state).detections.lock().unwrap().clear();
    Ok(())
}

/// Open an official web page (http/https only) in the default browser.
#[tauri::command]
pub async fn open_external(url: String) -> R<()> {
    let u = url::Url::parse(&url).map_err(|_| "Invalid address".to_string())?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err("Only web addresses can be opened.".into());
    }
    browser::open_with_default_app(std::path::Path::new(u.as_str()))
}

#[tauri::command]
pub async fn selftest_torrent(state: State<'_, AppState>) -> R<Value> {
    let core = c(&state);
    if !core.mode.is_test() {
        return Err("Not in test mode".into());
    }
    Ok(selftest::torrent_roundtrip(core).await)
}

/// Self-test only: switch the stand-in yt-dlp engine on or off.
#[tauri::command]
pub async fn selftest_ytdlp_stub(state: State<'_, AppState>, enable: bool) -> R<Value> {
    let core = c(&state);
    if !core.mode.is_test() {
        return Err("Not in test mode".into());
    }
    selftest::set_ytdlp_stub(core, enable).await
}

/// Feed a "detected" message through the same path the browser extension uses.
#[tauri::command]
pub async fn selftest_detect(state: State<'_, AppState>, url: String) -> R<Value> {
    let core = c(&state);
    if !core.mode.is_test() {
        return Err("Not in test mode".into());
    }
    Ok(crate::ipc::handle_message(core, json!({"type": "detected", "url": url, "kind": "video", "mime": "video/mp4", "label": "Sample clip", "page_url": "https://example.org/watch", "page_title": "Sample clip — test page", "browser": "chrome"})).await)
}
