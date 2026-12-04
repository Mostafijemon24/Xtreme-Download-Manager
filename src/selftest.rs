//! `--self-test` and `--screenshot`: run the real app in an isolated temporary data
//! folder against a local file server and an in-process licence server.

use crate::core::{AddRequest, Core};
use crate::license::LicenseConfig;
use crate::media;
use crate::testserver;
use ed25519_dalek::SigningKey;
use license_server::client::{ActivateRequest, ClientError, LicenseClient, TransferRequest};
use license_server::{LicenseServer, ServerConfig};
use serde_json::{json, Value};
use std::sync::Arc;

pub const OWNER_EMAIL: &str = "owner@example.com";
const ALREADY: &str = "This license is already activated on another device. Transfer your license to continue.";

/// Start the local test file server (no licence server: the current release is open).
pub async fn prepare(core: &Arc<Core>) -> anyhow::Result<Value> {
    if let Some(v) = core.test_env.lock().unwrap().clone() {
        return Ok(v);
    }
    let dir = core.paths.data_dir.join("testenv");
    let static_dir = dir.join("static");
    let srv = testserver::start(&static_dir).await?;
    let mut media_ok = false;
    let mut media_err = None;
    if let Some(ff) = media::ffmpeg_path(&core.settings()) {
        match testserver::generate_media(&ff, &static_dir).await {
            Ok(()) => media_ok = true,
            Err(e) => media_err = Some(e.to_string()),
        }
    } else {
        media_err = Some("FFmpeg not found".into());
    }
    let b = srv.base.clone();
    let size = 24 * 1024 * 1024u64;
    let env = json!({
        "base": b,
        "file_url": format!("{b}/files/test-dataset-24MB.bin?size={size}&seed=3"),
        "file_sha256": testserver::expected_sha256(size, 3),
        "flaky_url": format!("{b}/files/test-flaky-6MB.bin?size={}&seed=5&fail_after=700000&fail_times=3", 6 * 1024 * 1024),
        "flaky_sha256": testserver::expected_sha256(6 * 1024 * 1024, 5),
        "slow_url": format!("{b}/files/test-pause-resume-12MB.bin?size={}&seed=7&rate=400", 12 * 1024 * 1024),
        "slow_sha256": testserver::expected_sha256(12 * 1024 * 1024, 7),
        "norange_url": format!("{b}/files/test-single-2MB.bin?size={}&seed=11&ranges=0", 2 * 1024 * 1024),
        "norange_sha256": testserver::expected_sha256(2 * 1024 * 1024, 11),
        "page_url": format!("{b}/page.html"),
        "plain_page_url": format!("{b}/plain.html"),
        "fake_video_url": format!("{b}/fake-video.mp4"),
        "lying_video_url": format!("{b}/lying-video.mp4"),
        "hls_url": format!("{b}/static/hls/master.m3u8"),
        "clip_url": format!("{b}/static/clip.mp4"),
        "youtube_url": "https://www.youtube.com/watch?v=example",
        "media_ok": media_ok,
        "media_error": media_err,
    });
    *core.test_env.lock().unwrap() = Some(env.clone());
    std::mem::forget(srv);
    Ok(env)
}

/// A stand-in for yt-dlp used by the automated tests, so the engine's whole path (analysis,
/// quality list, playlist, download, finishing) runs without the internet. It answers
/// like yt-dlp does and "downloads" the local test clip.
#[cfg(unix)]
pub fn write_ytdlp_stub(dir: &std::path::Path, clip: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let script = r#"#!/bin/sh
CLIP="@CLIP@"
out=""; json=0; url=""; fmt=""
while [ $# -gt 0 ]; do
  case "$1" in
    --version) echo "2026.01.01"; exit 0;;
    --dump-single-json) json=1;;
    -o) out="$2"; shift;;
    -f) fmt="$2"; shift;;
    --) url="$2"; shift;;
  esac
  shift
done
case "$url" in
  *nothing*) echo "ERROR: Unsupported URL: $url" >&2; exit 1;;
  *private*) echo "ERROR: [stub] Private video. Sign in if you've been granted access" >&2; exit 1;;
esac
if [ "$json" = 1 ]; then
  case "$url" in
    *list=*) printf '%s\n' '{"_type":"playlist","title":"Test list","uploader":"Tester","entries":[{"id":"a","title":"One","url":"https://www.youtube.com/watch?v=a","duration":6},{"id":"b","title":"Two","url":"https://www.youtube.com/watch?v=b"}]}';;
    *) printf '%s\n' '{"_type":"video","title":"Stub clip","duration":6,"webpage_url":"'"$url"'","webpage_url_domain":"youtube.com","formats":[{"format_id":"sb0","ext":"mhtml","vcodec":"none","acodec":"none","format_note":"storyboard"},{"format_id":"v1","ext":"mp4","vcodec":"avc1.42001E","acodec":"none","height":360,"width":640,"fps":30,"tbr":300,"protocol":"https"},{"format_id":"a1","ext":"m4a","vcodec":"none","acodec":"mp4a.40.2","tbr":96,"protocol":"https"}]}';;
  esac
  exit 0
fi
[ -n "$fmt" ] || { echo "ERROR: no format requested" >&2; exit 1; }
dest=$(printf '%s' "$out" | sed 's/%(ext)s/mkv/')
size=$(wc -c < "$CLIP" | tr -d ' ')
echo "XDMP|0|$size|NA|downloading|$dest"
cp "$CLIP" "$dest" || exit 1
echo "XDMP|$size|$size|NA|finished|$dest"
echo "XDMF|$dest"
"#;
    std::fs::create_dir_all(dir)?;
    let p = dir.join("yt-dlp-stub.sh");
    std::fs::write(&p, script.replace("@CLIP@", &clip.to_string_lossy()))?;
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
    Ok(p)
}

/// Self-test only: point the yt-dlp engine at the stand-in (or back to "none").
pub async fn set_ytdlp_stub(core: &Arc<Core>, enable: bool) -> Result<Value, String> {
    let mut s = core.settings();
    #[cfg(unix)]
    let stub = if enable {
        let env = prepare(core).await.map_err(|e| e.to_string())?;
        if !env["media_ok"].as_bool().unwrap_or(false) {
            return Ok(json!({"available": false, "reason": "FFmpeg isn't available"}));
        }
        let dir = core.paths.data_dir.join("testenv");
        Some(write_ytdlp_stub(&dir, &dir.join("static/clip.mp4")).map_err(|e| e.to_string())?)
    } else {
        None
    };
    #[cfg(not(unix))]
    let stub: Option<std::path::PathBuf> = None;
    if enable && stub.is_none() {
        return Ok(json!({"available": false, "reason": "The stand-in engine is a shell script, which this system can't run"}));
    }
    s.ytdlp_path = stub.map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    core.save_settings(s).map_err(|e| e.to_string())?;
    Ok(json!({"available": enable, "video_url": "https://www.youtube.com/watch?v=stub", "playlist_url": "https://www.youtube.com/playlist?list=stub"}))
}

/// For tests of the dormant licence module only: start a real licence server and switch
/// licensing on for this core (temporary folder). The shipped app never does this.
pub async fn enable_test_licensing(core: &Arc<Core>) -> anyhow::Result<Value> {
    let env = prepare(core).await?;
    let dir = core.paths.data_dir.join("testenv");
    let lic = LicenseServer::open(ServerConfig { data_dir: dir.join("license"), rate_limit_per_minute: 10_000, token_ttl_secs: 3600 })?;
    let key = lic.create_license("lifetime", OWNER_EMAIL, None)?;
    let (addr, _h) = lic.clone().serve("127.0.0.1:0".parse()?).await?;
    core.license.set_test_config(LicenseConfig { license_system_enabled: true, free_trial_enabled: true, license_required: true, server_url: format!("http://{addr}"), public_key: lic.public_key_b64() });
    let mut env = env;
    env["license_server"] = json!(format!("http://{addr}"));
    env["license_key"] = json!(key);
    env["email"] = json!(OWNER_EMAIL);
    *core.test_env.lock().unwrap() = Some(env.clone());
    Ok(env)
}

/// Current release: prove the app is open — no licence needed, no trial, no licence traffic.
pub async fn license_free_checks(core: &Arc<Core>) -> Vec<Value> {
    let mut out = vec![];
    let s = core.license.summary();
    out.push(json!({"step": "license_free", "passed": s.licensed && s.state == "open" && core.license.require_entitled().is_ok(),
        "detail": format!("licence state '{}', every feature allowed: {}", s.state, core.license.require_entitled().is_ok())}));
    let v = core.license.validate(&core.db).await;
    let trial = core.license.start_trial(&core.db, None).await;
    let no_secret = !core.paths.data_dir.join("device-signing-key.secret").exists() && !core.paths.data_dir.join("license-key.secret").exists();
    out.push(json!({"step": "trial_inactive", "passed": trial.is_err() && no_secret && v.map(|x| x.state == "open").unwrap_or(false),
        "detail": format!("trial can't start ({}); no device key or licence secret was created", trial.err().unwrap_or_default())}));
    let n = core.license.requests_made();
    out.push(json!({"step": "no_license_requests", "passed": n == 0, "detail": format!("{n} requests were made to a licence server")}));
    out
}

fn platform_req(key: &str) -> ActivateRequest {
    ActivateRequest { license_key: key.into(), device_name: "Second test device".into(), platform: crate::license::platform(), app_version: env!("CARGO_PKG_VERSION").into() }
}

/// One-device rule, transfer and revocation, against the real licence server.
pub async fn license_checks(core: &Arc<Core>) -> Vec<Value> {
    let mut out = vec![];
    let env = core.test_env.lock().unwrap().clone().unwrap_or_default();
    let key = env["license_key"].as_str().unwrap_or("").to_string();
    let client = LicenseClient::new(env["license_server"].as_str().unwrap_or(""));
    let other = SigningKey::generate(&mut rand::rngs::OsRng);
    let r = client.activate(&other, &platform_req(&key)).await;
    let ok = matches!(&r, Err(ClientError::Server { status: 409, message, .. }) if message == ALREADY);
    out.push(json!({"step": "license_second_device_blocked", "passed": ok, "detail": match &r { Err(e) => e.to_string(), Ok(_) => "second device was activated (wrong)".into() }}));
    let t = client.transfer(&other, &TransferRequest { license_key: key.clone(), email: OWNER_EMAIL.into(), device_name: "Second test device".into(), platform: crate::license::platform(), app_version: env!("CARGO_PKG_VERSION").into() }).await;
    let other_aid = t.as_ref().ok().and_then(|t| license_server::proto::verify_entitlement(&core.license.config().public_key, &t.entitlement).ok()).map(|e| e.activation_id);
    out.push(json!({"step": "license_transfer", "passed": t.is_ok(), "detail": match &t { Ok(r) => format!("moved from {}", r.previous_device.clone().unwrap_or_default()), Err(e) => e.to_string() }}));
    let s = core.license.validate(&core.db).await;
    let blocked = core.license.require_entitled().is_err();
    let st = s.map(|s| s.state).unwrap_or_else(|e| e);
    out.push(json!({"step": "license_old_device_revoked", "passed": st == "transferred" && blocked, "detail": format!("this device now reports '{st}', downloads blocked: {blocked}")}));
    let back = core.license.transfer(&core.db, &key, OWNER_EMAIL).await;
    let mut detail = match &back { Ok((s, _)) => format!("this device is '{}' again", s.state), Err(e) => e.clone() };
    let mut passed = back.is_ok() && core.license.require_entitled().is_ok();
    if let Some(aid) = other_aid {
        let v = client.validate(&other, &aid).await;
        let revoked = matches!(&v, Err(ClientError::Server { code, .. }) if code == "transferred");
        passed &= revoked;
        detail.push_str(&format!("; second device now gets: {}", match v { Err(e) => e.to_string(), Ok(_) => "still active (wrong)".into() }));
    }
    out.push(json!({"step": "license_transfer_back", "passed": passed, "detail": detail}));
    out
}

pub async fn probe_download(core: &Arc<Core>, id: i64) -> Value {
    let Some(d) = core.get(id) else { return json!({"error": "not found"}) };
    let Some(fp) = media::ffprobe_path(&core.settings()) else { return json!({"error": "ffprobe missing"}) };
    match media::probe_file(&fp, &d.full_path()).await {
        Ok(i) => json!({"file": d.file_name, "format": i.format_name, "duration": i.duration, "video": i.video().map(|s| s.codec_name.clone()), "audio": i.audio().map(|s| s.codec_name.clone()), "exists": d.full_path().exists()}),
        Err(e) => json!({"error": e}),
    }
}

/// Fill the window with real transfers for the screenshot.
pub async fn seed_screenshot(core: &Arc<Core>) -> anyhow::Result<()> {
    let env = prepare(core).await?;
    let b = env["base"].as_str().unwrap_or("");
    let add = |url: String, name: &str| AddRequest { url, file_name: Some(name.into()), start: true, source: Some("screenshot".into()), ..Default::default() };
    let mut s = core.settings();
    s.max_active = 6;
    let _ = core.save_settings(s);
    core.add(add(format!("{b}/static/clip.mp4"), "sample-clip.mp4")).map_err(|e| anyhow::anyhow!(e))?;
    core.add(add(format!("{b}/files/test-dataset.bin?size={}&seed=21", 18 << 20), "test-dataset.bin")).map_err(|e| anyhow::anyhow!(e))?;
    core.add(add(format!("{b}/fake-video.mp4"), "lecture-recording.mp4")).map_err(|e| anyhow::anyhow!(e))?;
    let big = core.add(add(format!("{b}/files/disk-image.bin?size={}&seed=22&rate=900", 420u64 << 20), "disk-image.bin")).map_err(|e| anyhow::anyhow!(e))?;
    let paused = core.add(add(format!("{b}/files/backup-archive.bin?size={}&seed=23&rate=500", 160u64 << 20), "backup-archive.bin")).map_err(|e| anyhow::anyhow!(e))?;
    let _ = core.add(add(format!("{b}/files/photos-export.bin?size={}&seed=24&rate=700", 96u64 << 20), "photos-export.bin"));
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    core.pause(paused);
    // Magnet link for the finished clip, as the person would create it.
    if let Some(clip) = core.all().into_iter().find(|d| d.file_name.starts_with("sample-clip") && d.status == "completed") {
        let _ = core.create_magnet(clip.id, true).await;
    }
    core.emit("select-download", json!({"id": big}));
    Ok(())
}

/// Real BitTorrent round trip on this computer: a second engine seeds a file, XDM's engine
/// downloads it from a magnet link, and the result must be byte-identical.
pub async fn torrent_roundtrip(core: &Arc<Core>) -> Value {
    let started = std::time::Instant::now();
    let r: Result<String, String> = async {
        let dir = core.paths.data_dir.join("testenv/torrent");
        let seed_dir = dir.join("seed");
        std::fs::create_dir_all(&seed_dir).map_err(|e| e.to_string())?;
        let size = 3u64 << 20;
        let data: Vec<u8> = (0..size).map(|i| testserver::byte_at(i, 77)).collect();
        let src = seed_dir.join("shared-sample.bin");
        std::fs::write(&src, &data).map_err(|e| e.to_string())?;
        let (bytes, hash, _, pieces, _) = crate::torrent::build_torrent(&src, "shared-sample.bin", &[], None).map_err(|e| e.to_string())?;
        let magnet = crate::torrent::magnet_uri(&hash, "shared-sample.bin", size, &[]);
        let seeder = crate::torrents::TorrentManager::new(&dir.join("seeder-state"), true);
        let sid = seeder.add(&magnet, Some(bytes), &seed_dir, vec![], true).await?;
        tokio::time::timeout(std::time::Duration::from_secs(30), seeder.wait_complete(sid)).await.map_err(|_| "the seeder didn't finish checking the file".to_string())??;
        let addr = seeder.listen_addr().ok_or("the seeder isn't listening")?;
        let out = dir.join("download");
        let id = core.torrents.add(&magnet, None, &out, vec![addr], false).await?;
        tokio::time::timeout(std::time::Duration::from_secs(90), core.torrents.wait_complete(id)).await.map_err(|_| "the download didn't finish in 90 s".to_string())??;
        let got = out.join("shared-sample.bin");
        let ok = crate::engine::sha256_file(&got).map_err(|e| e.to_string())? == crate::engine::sha256_file(&src).map_err(|e| e.to_string())?;
        // Keep the seeder alive for the window to show live data; it is dropped with the test folder.
        std::mem::forget(seeder);
        if !ok {
            return Err("the downloaded file differs from the original".into());
        }
        Ok(format!("downloaded {} ({pieces} pieces) from a magnet link via a real BitTorrent peer in {:.1} s; SHA-256 matches; info hash {hash}", crate::util::human_bytes(size), started.elapsed().as_secs_f64()))
    }
    .await;
    match r {
        Ok(d) => json!({"step": "torrent_magnet_download", "passed": true, "detail": d}),
        Err(e) => json!({"step": "torrent_magnet_download", "passed": false, "detail": e}),
    }
}
