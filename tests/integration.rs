//! End-to-end tests: real HTTP transfers against a local server, real FFmpeg media jobs,
//! a real licence server. Run with `cargo test --test integration`.

use xdm_lib::analysis::AnalyzeRequest;
use xdm_lib::core::{AddRequest, AppPaths, Core, RunMode};
use xdm_lib::{engine, media, net, selftest, testserver, torrent};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

async fn setup() -> (Arc<Core>, Value, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(AppPaths { data_dir: dir.path().to_path_buf(), resource_dir: None }, RunMode::SelfTest(dir.path().join("r.json"))).unwrap();
    let env = selftest::prepare(&core).await.unwrap();
    // Open-access release: no activation step.
    assert!(core.license.require_entitled().is_ok());
    (core, env, dir)
}

async fn wait_done(core: &Arc<Core>, id: i64, secs: u64) -> xdm_lib::model::Download {
    let t = std::time::Instant::now();
    loop {
        core.tick(false);
        let d = core.get(id).unwrap();
        if matches!(d.status.as_str(), "completed" | "failed") && !core.is_running(id) {
            return d;
        }
        assert!(t.elapsed() < Duration::from_secs(secs), "timed out: {} {:?} {:?}", d.status, d.stage, d.error);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn add(core: &Arc<Core>, url: &str, name: Option<&str>) -> i64 {
    let id = core.add(AddRequest { url: url.into(), file_name: name.map(String::from), start: false, ..Default::default() }).unwrap();
    core.start(id).unwrap();
    id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_end_to_end() {
    let (core, env, _dir) = setup().await;
    let s = |k: &str| env[k].as_str().unwrap().to_string();

    // Multi-segment download, verified byte-for-byte by SHA-256.
    let id = add(&core, &s("file_url"), None);
    let mut max_active = 0;
    let t = std::time::Instant::now();
    while core.is_running(id) && t.elapsed() < Duration::from_secs(60) {
        core.tick(false);
        max_active = max_active.max(core.all().into_iter().find(|d| d.id == id).unwrap().active_segments);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let d = wait_done(&core, id, 60).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    assert_eq!(d.sha256.as_deref(), Some(s("file_sha256").as_str()));
    assert!(d.segments.len() >= 8, "segments: {}", d.segments.len());
    assert!(max_active > 1, "expected parallel connections, saw {max_active}");
    assert_eq!(d.file_name, "test-dataset-24MB.bin");
    assert!(d.full_path().exists());

    // No range support: single-connection fallback.
    let id = add(&core, &s("norange_url"), None);
    let d = wait_done(&core, id, 30).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    assert!(!d.resumable);
    assert_eq!(d.sha256.as_deref(), Some(s("norange_sha256").as_str()));

    // The server drops connections three times: retries recover without corruption.
    let id = add(&core, &s("flaky_url"), None);
    let d = wait_done(&core, id, 90).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    assert_eq!(d.sha256.as_deref(), Some(s("flaky_sha256").as_str()));

    // Pause and resume from where it stopped.
    let id = add(&core, &s("slow_url"), None);
    loop {
        core.tick(false);
        if core.get(id).unwrap().downloaded > 1_500_000 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    core.pause(id);
    while core.is_running(id) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let paused = core.get(id).unwrap();
    assert_eq!(paused.status, "paused");
    let at = paused.downloaded;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(core.get(id).unwrap().downloaded, at, "no bytes while paused");
    core.start(id).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    core.tick(false);
    assert!(core.get(id).unwrap().downloaded >= at, "resumed, not restarted");
    let d = wait_done(&core, id, 120).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    assert_eq!(d.sha256.as_deref(), Some(s("slow_sha256").as_str()));

    // A web page behind a .mp4 link is refused, never saved as video.
    let id = add(&core, &s("fake_video_url"), Some("movie.mp4"));
    let d = wait_done(&core, id, 20).await;
    assert_eq!(d.status, "failed");
    assert!(d.error.unwrap().contains("web page"));
    // ...even when the server claims video/mp4: the file signature check catches it.
    let id = add(&core, &s("lying_video_url"), Some("movie2.mp4"));
    let d = wait_done(&core, id, 20).await;
    assert_eq!(d.status, "failed");
    assert!(d.error.unwrap().contains("web page"));
    assert!(!std::path::Path::new(&d.save_dir).join("movie2.mp4").exists());

    // A real MP4 named .webm is saved with its true extension.
    let id = add(&core, &s("clip_url"), Some("clip.webm"));
    let d = wait_done(&core, id, 30).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    assert!(d.file_name.ends_with(".mp4"), "{}", d.file_name);
    assert_eq!(d.category, "video");
    assert_eq!(d.verification, "media_ok");

    // Magnet link + torrent for the finished file.
    assert!(core.create_magnet(id, false).await.is_err(), "needs the owner's confirmation");
    let t = core.create_magnet(id, true).await.unwrap();
    assert!(t.magnet.starts_with(&format!("magnet:?xt=urn:btih:{}", t.info_hash)));
    assert_eq!(t.info_hash.len(), 40);
    assert_eq!(torrent::verify_torrent_file(std::path::Path::new(&t.torrent_path)).unwrap(), t.info_hash);

    // Duplicate detection.
    assert!(core.find_duplicate(&s("file_url")).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn crash_recovery_resumes_segments() {
    let dir = tempfile::tempdir().unwrap();
    let paths = || AppPaths { data_dir: dir.path().to_path_buf(), resource_dir: None };
    let core = Core::open(paths(), RunMode::SelfTest(dir.path().join("r.json"))).unwrap();
    let env = selftest::prepare(&core).await.unwrap();
    let id = add(&core, env["slow_url"].as_str().unwrap(), None);
    loop {
        core.tick(true);
        if core.get(id).unwrap().downloaded > 2_000_000 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Simulate the app quitting mid-download.
    core.shutdown();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = core.get(id).unwrap();
    assert!(!before.segments.is_empty());
    drop(core);

    let core2 = Core::open(paths(), RunMode::SelfTest(dir.path().join("r.json"))).unwrap();
    let restored = core2.get(id).unwrap();
    assert_eq!(restored.status, "queued", "restored for automatic resume");
    assert!(restored.downloaded > 0);
    let saved: u64 = restored.segments.iter().map(|s| s.pos).sum();
    assert!(saved > 1_000_000, "segment progress kept: {saved}");
    *core2.test_env.lock().unwrap() = Some(env.clone());
    core2.start(id).unwrap();
    let d = wait_done(&core2, id, 120).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    assert_eq!(d.sha256.as_deref(), env["slow_sha256"].as_str());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn multipath_distribution_counts_each_path() {
    // Two network paths share one segmented transfer; each path's bytes are measured.
    let (core, env, dir) = setup().await;
    let url = format!("{}/files/mp.bin?size={}&seed=31&rate=2000", env["base"].as_str().unwrap(), 8 << 20);
    let p = engine::probe(&core.net.client_for(None), &url, None, None, &Default::default()).await.unwrap();
    let paths = vec![
        net::Path { iface: "path-a".into(), kind: "wifi".into(), client: net::build_client(None) },
        net::Path { iface: "path-b".into(), kind: "mobile".into(), client: net::build_client(None) },
    ];
    let id = core.add(AddRequest { url: url.clone(), start: false, ..Default::default() }).unwrap();
    let live = Arc::new(xdm_lib::core::Live::new(0, 0));
    let dest = dir.path().join("mp.bin");
    core.transfer(id, &live, &url, &dest, &p, 8, paths, None, None, Default::default(), vec![]).await.unwrap();
    let per = live.iface_bytes.lock().unwrap().clone();
    let a = per.get("path-a").map(|x| x.2).unwrap_or(0);
    let b = per.get("path-b").map(|x| x.2).unwrap_or(0);
    assert!(a > 0 && b > 0, "both paths carried data: a={a} b={b}");
    assert_eq!(a + b, 8 << 20);
    assert_eq!(engine::sha256_file(&dest).unwrap(), testserver::expected_sha256(8 << 20, 31));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn link_analysis_and_media() {
    let (core, env, _dir) = setup().await;
    if !env["media_ok"].as_bool().unwrap_or(false) {
        eprintln!("FFmpeg unavailable; skipping media checks: {:?}", env["media_error"]);
        return;
    }
    let s = |k: &str| env[k].as_str().unwrap().to_string();
    let an = |u: String| AnalyzeRequest { url: u, ..Default::default() };

    let a = core.analyze(an("not a url".into())).await;
    assert_eq!(a.kind, "error");
    assert!(a.message.unwrap().starts_with("Invalid URL"));

    let a = core.analyze(an(s("youtube_url"))).await;
    assert_eq!(a.kind, "unsupported");

    let a = core.analyze(an(s("plain_page_url"))).await;
    assert_eq!(a.kind, "page");
    assert!(a.media.is_none());

    let a = core.analyze(an(s("fake_video_url"))).await;
    assert_eq!(a.kind, "page", "an HTML page is never offered as video");

    let a = core.analyze(an(s("file_url"))).await;
    assert_eq!(a.kind, "file");
    assert_eq!(a.file.as_ref().unwrap().size, Some(24 * 1024 * 1024));
    assert!(a.file.unwrap().resumable);

    // HLS master playlist: two real quality levels.
    let a = core.analyze(an(s("hls_url"))).await;
    assert_eq!(a.kind, "media", "{:?}", a.message);
    let m = a.media.clone().unwrap();
    let heights: Vec<_> = m.variants.iter().filter_map(|v| v.height).collect();
    assert!(heights.contains(&360) && heights.contains(&180), "{heights:?}");
    let v360 = m.variants.iter().find(|v| v.height == Some(360)).unwrap();
    let id = core.add_media(&a.id, &v360.id, "mp4", false, Some("stream".into()), None, None, true).unwrap();
    core.dispatch();
    let d = wait_done(&core, id, 90).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    assert!(d.file_name.ends_with(".mp4"));
    let fp = media::ffprobe_path(&core.settings()).unwrap();
    let info = media::probe_file(&fp, &d.full_path()).await.unwrap();
    assert_eq!(info.video().unwrap().height, Some(360));
    assert!(info.audio().is_some(), "merged with audio");

    // Web page with Open Graph video: analysed, then converted to real MP3.
    let a = core.analyze(an(s("page_url"))).await;
    assert_eq!(a.kind, "media", "{:?}", a.message);
    let m = a.media.clone().unwrap();
    assert_eq!(m.title.as_deref(), Some("Sample clip"));
    let v = m.variants.iter().find(|v| v.inputs[0].protocol == "file").unwrap();
    assert_eq!(v.vcodec.as_deref(), Some("h264"));
    assert_eq!(v.acodec.as_deref(), Some("aac"));
    assert!(m.duration.unwrap() > 5.0);
    let id = core.add_media(&a.id, &v.id, "mp3", true, None, None, None, true).unwrap();
    core.dispatch();
    let d = wait_done(&core, id, 90).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    assert!(d.file_name.ends_with(".mp3"), "{}", d.file_name);
    let info = media::probe_file(&fp, &d.full_path()).await.unwrap();
    assert_eq!(info.audio().unwrap().codec_name, "mp3");
    assert!(info.video().is_none(), "audio only");

    // Container change without re-encoding (MKV, stream copy).
    let id = core.add_media(&a.id, &v.id, "mkv", false, Some("copy-test".into()), None, None, true).unwrap();
    core.dispatch();
    let d = wait_done(&core, id, 60).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    assert!(d.file_name.ends_with(".mkv"));
    let info = media::probe_file(&fp, &d.full_path()).await.unwrap();
    assert_eq!(info.video().unwrap().codec_name, "h264");
    assert_eq!(info.audio().unwrap().codec_name, "aac");

    // Real transcode to WebM (VP9 + Opus).
    let id = core.add_media(&a.id, &v.id, "webm", false, Some("webm-test".into()), None, None, true).unwrap();
    core.dispatch();
    let d = wait_done(&core, id, 180).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    let info = media::probe_file(&fp, &d.full_path()).await.unwrap();
    assert_eq!(info.video().unwrap().codec_name, "vp9");
    assert_eq!(info.audio().unwrap().codec_name, "opus");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ytdlp_engine_pipeline() {
    let (core, env, dir) = setup().await;
    if !env["media_ok"].as_bool().unwrap_or(false) {
        eprintln!("FFmpeg unavailable; skipping yt-dlp engine checks: {:?}", env["media_error"]);
        return;
    }
    let an = |u: &str| AnalyzeRequest { url: u.into(), ..Default::default() };
    let fp = media::ffprobe_path(&core.settings()).unwrap();

    // Without the engine: recognised, explained, and the interface is told what would help.
    let a = core.analyze(an("https://www.youtube.com/watch?v=stub")).await;
    assert_eq!(a.kind, "unsupported");
    assert!(a.needs_ytdlp);
    assert!(a.message.unwrap().contains("yt-dlp"));
    // DRM services stay refused whatever is installed.
    let a = core.analyze(an("https://www.netflix.com/watch/1")).await;
    assert_eq!(a.kind, "unsupported");
    assert!(!a.needs_ytdlp);
    assert!(a.message.unwrap().contains("DRM"));

    let clip = dir.path().join("testenv/static/clip.mp4");
    assert!(clip.exists());
    let mut s = core.settings();
    s.ytdlp_path = xdm_lib::selftest::write_ytdlp_stub(dir.path(), &clip).unwrap().to_string_lossy().into();
    core.save_settings(s).unwrap();
    assert!(xdm_lib::ytdlp::find(&core).is_some());

    // A single video: real formats, storyboard skipped, video paired with its sound track.
    let a = core.analyze(an("https://www.youtube.com/watch?v=stub")).await;
    assert_eq!(a.kind, "media", "{:?}", a.message);
    let m = a.media.clone().unwrap();
    assert_eq!((m.adapter.as_str(), m.provider.as_str(), m.title.as_deref()), ("ytdlp", "YouTube", Some("Stub clip")));
    let ids: Vec<&str> = m.variants.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(ids, vec!["yt-v1+a1", "yt-a1"]);
    let v = &m.variants[0];
    assert!(v.separate_audio);
    assert!(v.video_outputs.iter().any(|o| o.ext == "mp4" && o.available && o.mode == "copy"));

    // Video as MP4: downloaded by the engine, finished and verified by XDM.
    let id = core.add_media(&a.id, &v.id, "mp4", false, None, None, None, true).unwrap();
    core.dispatch();
    let d = wait_done(&core, id, 90).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    assert_eq!(d.file_name, "Stub clip.mp4");
    assert_eq!(d.verification, "media_ok");
    assert!(d.sha256.is_some());
    let info = media::probe_file(&fp, &d.full_path()).await.unwrap();
    assert_eq!(info.video().unwrap().codec_name, "h264");
    assert_eq!(info.audio().unwrap().codec_name, "aac");
    assert!(xdm_lib::ytdlp::temp_files(std::path::Path::new(&d.save_dir), id).is_empty(), "no engine leftovers");

    // Sound only, as real MP3.
    let id = core.add_media(&a.id, &v.id, "mp3", true, Some("stub-audio".into()), None, None, true).unwrap();
    core.dispatch();
    let d = wait_done(&core, id, 90).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    assert!(d.file_name.ends_with(".mp3"), "{}", d.file_name);
    let info = media::probe_file(&fp, &d.full_path()).await.unwrap();
    assert_eq!(info.audio().unwrap().codec_name, "mp3");
    assert!(info.video().is_none());

    // A playlist: entries listed, each chosen one becomes its own download in the list's folder.
    let a = core.analyze(an("https://www.youtube.com/playlist?list=stub")).await;
    assert_eq!(a.kind, "playlist", "{:?}", a.message);
    let p = a.playlist.clone().unwrap();
    assert_eq!(p.entries.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), vec!["One", "Two"]);
    assert!(core.add_playlist(&a.id, &[], "720", "mp4", None, None, true).is_err(), "nothing chosen");
    assert!(core.add_playlist(&a.id, &[0], "huge", "mp4", None, None, true).is_err(), "unknown quality");
    let ids = core.add_playlist(&a.id, &[0, 1, 9], "720", "mp4", None, None, true).unwrap();
    assert_eq!(ids.len(), 2, "an index outside the list is ignored");
    core.dispatch();
    for (id, name) in ids.iter().zip(["One.mp4", "Two.mp4"]) {
        let d = wait_done(&core, *id, 90).await;
        assert_eq!(d.status, "completed", "{:?}", d.error);
        assert_eq!(d.file_name, name);
        assert!(d.save_dir.ends_with("Test list"), "{}", d.save_dir);
        assert!(d.full_path().exists());
    }

    // The engine's own errors reach the person in plain words.
    let a = core.analyze(an("https://www.youtube.com/watch?v=private")).await;
    assert_eq!(a.kind, "error");
    assert!(a.message.unwrap().contains("signed-in browser"));
    // A failing download reports why and leaves no file behind.
    let a = core.analyze(an("https://www.youtube.com/watch?v=stub2")).await;
    let v = a.media.clone().unwrap().variants[0].clone();
    let mut s = core.settings();
    s.ytdlp_path = dir.path().join("missing-yt-dlp").to_string_lossy().into();
    core.save_settings(s).unwrap();
    let id = core.add_media(&a.id, &v.id, "mkv", false, Some("gone".into()), None, None, true).unwrap();
    core.dispatch();
    let d = wait_done(&core, id, 30).await;
    assert_eq!(d.status, "failed");
    assert!(d.error.as_deref().unwrap_or("").contains("yt-dlp engine isn't installed"), "{:?}", d.error);
    assert!(!d.full_path().exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn licensing_rules() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(AppPaths { data_dir: dir.path().to_path_buf(), resource_dir: None }, RunMode::SelfTest(dir.path().join("r.json"))).unwrap();
    // Dormant module, switched on only inside this test.
    let env = selftest::enable_test_licensing(&core).await.unwrap();
    // With licensing switched on and required, nothing downloads without a licence.
    let id = core.add(AddRequest { url: env["file_url"].as_str().unwrap().into(), start: false, ..Default::default() }).unwrap();
    assert!(core.start(id).is_err());
    assert!(core.license.activate(&core.db, "XDMM-AAAAA-AAAAA-AAAAA-AAAAA").await.is_err());
    core.license.activate(&core.db, env["license_key"].as_str().unwrap()).await.unwrap();
    assert!(core.license.require_entitled().is_ok());
    for step in selftest::license_checks(&core).await {
        assert!(step["passed"].as_bool().unwrap(), "{step}");
    }
    let h = core.license.history().await.unwrap();
    assert!(h.len() >= 3, "activation history: {}", h.len());
    assert_eq!(h.iter().filter(|r| r.status == "active").count(), 1, "exactly one active device");
    // Deactivate frees the licence and blocks downloads here.
    core.license.deactivate(&core.db).await.unwrap();
    assert!(core.start(id).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stalled_connection_is_restarted_after_30s() {
    // Original rule: IDMan.exe restarts a connection after 30 s without data (0x593c03).
    let (core, env, _dir) = setup().await;
    let size = 3u64 << 20;
    let url = format!("{}/files/stall.bin?size={size}&seed=41&ranges=0&stall_after=500000", env["base"].as_str().unwrap());
    let t = std::time::Instant::now();
    let id = add(&core, &url, None);
    let d = wait_done(&core, id, 90).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    assert_eq!(d.sha256.as_deref(), Some(testserver::expected_sha256(size, 41).as_str()));
    let secs = t.elapsed().as_secs();
    assert!((29..60).contains(&secs), "restart came after {secs}s, expected about 30s");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn per_server_connection_limits() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(AppPaths { data_dir: dir.path().to_path_buf(), resource_dir: None }, RunMode::SelfTest(dir.path().join("r.json"))).unwrap();
    let mut s = core.settings();
    assert_eq!(s.connections, 8, "default from IDMan.exe 0x5006b7");
    s.server_limits = vec![xdm_lib::model::ServerLimit { host: "example.com".into(), connections: 2 }];
    core.save_settings(s).unwrap();
    assert_eq!(core.connections_for("https://dl.example.com/a.zip", 8), 2);
    assert_eq!(core.connections_for("https://example.com/a.zip", 8), 2);
    assert_eq!(core.connections_for("https://other.org/a.zip", 8), 8);
    assert_eq!(core.connections_for("https://example.com/a.zip", 1), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_access_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(AppPaths { data_dir: dir.path().to_path_buf(), resource_dir: None }, RunMode::SelfTest(dir.path().join("r.json"))).unwrap();
    assert!(!core.license.enabled());
    for step in selftest::license_free_checks(&core).await {
        assert!(step["passed"].as_bool().unwrap(), "{step}");
    }
    assert!(core.license.activate(&core.db, "XDMM-AAAAA-AAAAA-AAAAA-AAAAA").await.is_err());
    assert_eq!(core.license.requests_made(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn torrent_magnet_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(AppPaths { data_dir: dir.path().to_path_buf(), resource_dir: None }, RunMode::SelfTest(dir.path().join("r.json"))).unwrap();
    let step = selftest::torrent_roundtrip(&core).await;
    assert!(step["passed"].as_bool().unwrap(), "{step}");
    let rows = core.torrents.list();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].progress_bytes, rows[0].total_bytes);
    assert!(rows[0].state == "completed", "{}", rows[0].state);
    // Magnet analysis keeps the link as a torrent job (never converted).
    let a = core.analyze(xdm_lib::analysis::AnalyzeRequest { url: "magnet:?xt=urn:btih:202137c8cbd58be624b92e4d7a260db450b22618&dn=hello.txt".into(), ..Default::default() }).await;
    assert_eq!(a.kind, "torrent");
    assert_eq!(a.torrent.unwrap().info_hash.as_deref(), Some("202137c8cbd58be624b92e4d7a260db450b22618"));
}
