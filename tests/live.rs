//! Live tests against real, permitted internet sources. They need a network connection,
//! so they are opt-in: `cargo test --test live -- --ignored --nocapture`.

use xdm_lib::analysis::AnalyzeRequest;
use xdm_lib::core::{AppPaths, Core, RunMode};
use xdm_lib::media;
use std::sync::Arc;
use std::time::Duration;

fn core() -> (Arc<Core>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let c = Core::open(AppPaths { data_dir: dir.path().to_path_buf(), resource_dir: None }, RunMode::SelfTest(dir.path().join("r.json"))).unwrap();
    (c, dir)
}

async fn finish(core: &Arc<Core>, id: i64) -> xdm_lib::model::Download {
    let t = std::time::Instant::now();
    loop {
        core.tick(false);
        let d = core.get(id).unwrap();
        if matches!(d.status.as_str(), "completed" | "failed") && !core.is_running(id) {
            return d;
        }
        assert!(t.elapsed() < Duration::from_secs(900), "timed out: {} {:?}", d.status, d.stage);
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn probe(core: &Arc<Core>, d: &xdm_lib::model::Download) -> media::ProbeInfo {
    media::probe_file(&media::ffprobe_path(&core.settings()).unwrap(), &d.full_path()).await.unwrap()
}

/// Before the yt-dlp engine is installed: a YouTube link is recognised (real details from
/// YouTube's official oEmbed API) and the interface is told the engine would read it —
/// no broken or fake file.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn youtube_link_without_engine_is_recognised_not_faked() {
    let (core, _d) = core();
    let a = core.analyze(AnalyzeRequest { url: "https://youtu.be/j4Yprqe_Xs8?si=l5phbg0DwLUf0r7M".into(), ..Default::default() }).await;
    println!("kind={} title={:?} author={:?}", a.kind, a.provider.as_ref().and_then(|p| p.title.clone()), a.provider.as_ref().and_then(|p| p.author.clone()));
    assert_eq!(a.kind, "unsupported");
    assert!(a.needs_ytdlp);
    let p = a.provider.expect("provider details");
    assert!(p.title.is_some(), "oEmbed title");
    assert!(core.all().is_empty(), "nothing was downloaded");
}

/// The yt-dlp engine for real: the official release is downloaded and checked against the
/// release's SHA-256 list, then Big Buck Bunny on YouTube (Blender Foundation, CC BY 3.0)
/// is analysed and downloaded as video and as sound only, with a pause and resume.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ytdlp_engine_installs_and_downloads_from_youtube() {
    let (core, _d) = core();
    assert!(xdm_lib::ytdlp::find(&core).is_none(), "a fresh data folder has no engine");
    let st = xdm_lib::ytdlp::install(&core).await.expect("install yt-dlp");
    println!("yt-dlp {:?} at {:?} · JavaScript runtime: {:?}", st.version, st.path, st.js_runtime);
    assert!(st.managed && st.version.is_some());

    let a = core.analyze(AnalyzeRequest { url: "https://www.youtube.com/watch?v=aqz-KE-bpKQ".into(), ..Default::default() }).await;
    assert_eq!(a.kind, "media", "{:?}", a.message);
    let m = a.media.clone().unwrap();
    println!("YouTube: {:?} · {:?}s · {} options", m.title, m.duration, m.variants.len());
    for v in &m.variants {
        println!("  {:<24} {:<10} {:?}+{:?} size={:?} {}", v.label, v.id, v.vcodec, v.acodec, v.size, v.inputs[0].format.clone().unwrap_or_default());
    }
    assert_eq!(m.adapter, "ytdlp");
    assert!(m.duration.unwrap() > 600.0);
    let h264: Vec<_> = m.variants.iter().filter(|v| v.kind == "av" && v.vcodec.as_deref() == Some("h264") && v.height.is_some()).collect();
    assert!(h264.len() >= 3, "several real H.264 resolutions");
    assert!(m.variants.iter().any(|v| v.height.unwrap_or(0) >= 1080), "HD formats are listed");
    assert!(m.variants.iter().all(|v| v.kind == "audio" || v.height.is_some()), "every video row has a real resolution");

    // 360p H.264 + AAC as MP4 (no re-encoding), paused part-way and resumed.
    let v360 = h264.iter().find(|v| v.height == Some(360)).expect("360p H.264");
    let mut s = core.settings();
    s.speed_limit_kbps = 1500;
    core.save_settings(s).unwrap();
    let id = core.add_media(&a.id, &v360.id, "mp4", false, Some("bbb-youtube-360p".into()), None, None, false).unwrap();
    core.start(id).unwrap();
    let t = std::time::Instant::now();
    loop {
        core.tick(false);
        let d = core.get(id).unwrap();
        assert!(d.status != "failed", "{:?}", d.error);
        if d.downloaded > 3_000_000 {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(180), "no progress: {} {:?}", d.status, d.stage);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    core.pause(id);
    while core.is_running(id) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let paused = core.get(id).unwrap();
    let partial = xdm_lib::ytdlp::temp_files(std::path::Path::new(&paused.save_dir), id);
    println!("paused at {} bytes of {:?}; partial files: {:?}", paused.downloaded, paused.size, partial.iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect::<Vec<_>>());
    assert_eq!(paused.status, "paused");
    assert!(!partial.is_empty(), "partial files are kept for resuming");
    let mut s = core.settings();
    s.speed_limit_kbps = 0;
    core.save_settings(s).unwrap();
    core.start(id).unwrap();
    let d = finish(&core, id).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    let i = probe(&core, &d).await;
    println!("MP4: {} {:?} {:?} {:?}s {} bytes · {} · sha256={:?}", d.file_name, i.video().map(|s| (&s.codec_name, s.height)), i.audio().map(|s| &s.codec_name), i.duration, d.size.unwrap_or(0), d.verification, d.sha256);
    assert!(d.file_name.ends_with(".mp4"));
    assert_eq!(i.video().unwrap().codec_name, "h264");
    assert_eq!(i.video().unwrap().height, Some(360));
    assert_eq!(i.audio().unwrap().codec_name, "aac");
    assert!(i.duration.unwrap() > 600.0);
    assert!(xdm_lib::ytdlp::temp_files(std::path::Path::new(&d.save_dir), id).is_empty(), "no leftovers");

    // Sound only, converted to real MP3.
    let au = m.variants.iter().find(|v| v.kind == "audio").expect("a sound-only format");
    let id = core.add_media(&a.id, &au.id, "mp3", true, Some("bbb-youtube-audio".into()), None, None, false).unwrap();
    core.start(id).unwrap();
    let d = finish(&core, id).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    let i = probe(&core, &d).await;
    println!("MP3: {} {:?} {:?}s", d.file_name, i.audio().map(|s| &s.codec_name), i.duration);
    assert!(d.file_name.ends_with(".mp3"));
    assert_eq!(i.audio().unwrap().codec_name, "mp3");
    assert!(i.video().is_none());

    // Separate picture and sound tracks (VP9 + Opus) joined without re-encoding.
    let vp9 = m.variants.iter().find(|v| v.height == Some(144) && v.vcodec.as_deref() == Some("vp9") && v.separate_audio).expect("144p VP9 with separate sound");
    let id = core.add_media(&a.id, &vp9.id, "original", false, Some("bbb-youtube-144p".into()), None, None, false).unwrap();
    core.start(id).unwrap();
    let d = finish(&core, id).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    let i = probe(&core, &d).await;
    println!("Joined: {} {:?} {:?} {:?}s {} bytes", d.file_name, i.video().map(|s| (&s.codec_name, s.height)), i.audio().map(|s| &s.codec_name), i.duration, d.size.unwrap_or(0));
    assert_eq!(i.video().unwrap().codec_name, "vp9");
    assert_eq!(i.video().unwrap().height, Some(144));
    assert_eq!(i.audio().unwrap().codec_name, "opus");
    assert!(i.duration.unwrap() > 600.0);

    // Deleting a running download stops yt-dlp and leaves nothing behind.
    let big = h264.iter().find(|v| v.height == Some(720)).expect("720p H.264");
    let id = core.add_media(&a.id, &big.id, "mp4", false, Some("bbb-youtube-deleted".into()), None, None, false).unwrap();
    core.start(id).unwrap();
    let t = std::time::Instant::now();
    while core.get(id).map(|d| d.downloaded).unwrap_or(0) < 2_000_000 {
        core.tick(false);
        assert!(t.elapsed() < Duration::from_secs(120), "no progress before delete");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let dir = std::path::PathBuf::from(core.get(id).unwrap().save_dir);
    core.delete(id, true).unwrap();
    tokio::time::sleep(Duration::from_secs(8)).await;
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.contains("deleted") || n.contains(".ytdlp.")).collect();
    println!("after delete: leftovers {left:?}");
    assert!(left.is_empty(), "{left:?}");

    // A channel's uploads read as a list (nothing is downloaded from it here).
    let a = core.analyze(AnalyzeRequest { url: "https://www.youtube.com/@BlenderOfficial/videos".into(), ..Default::default() }).await;
    assert_eq!(a.kind, "playlist", "{:?}", a.message);
    let p = a.playlist.unwrap();
    println!("Channel list: {:?} · {} items{}", p.title, p.entries.len(), if p.truncated { " (cut at the limit)" } else { "" });
    assert!(p.entries.len() > 5);
    assert!(p.entries.iter().all(|e| e.url.starts_with("https://")));

    // One item from the list (the shortest), with the quality and format chosen for the
    // whole list: at most 360p, saved as MP4, in a folder named after the list.
    let pick = p.entries.iter().filter(|e| e.duration.unwrap_or(0.0) >= 20.0).min_by(|x, y| x.duration.partial_cmp(&y.duration).unwrap()).expect("an item with a known length");
    println!("List item: {:?} ({:?}s) {}", pick.title, pick.duration, pick.url);
    let ids = core.add_playlist(&a.id, &[pick.index], "360", "mp4", None, None, false).unwrap();
    assert_eq!(ids.len(), 1);
    core.start(ids[0]).unwrap();
    let d = finish(&core, ids[0]).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    let i = probe(&core, &d).await;
    println!("List item saved: {}/{} {:?} {:?} {:?}s {} bytes", std::path::Path::new(&d.save_dir).file_name().unwrap().to_string_lossy(), d.file_name, i.video().map(|s| (&s.codec_name, s.height)), i.audio().map(|s| &s.codec_name), i.duration, d.size.unwrap_or(0));
    assert!(d.file_name.ends_with(".mp4"));
    assert!(d.save_dir.ends_with("Blender - Videos"), "{}", d.save_dir);
    assert_eq!(i.video().unwrap().codec_name, "h264");
    assert!(i.video().unwrap().height.unwrap() <= 360);
    assert_eq!(i.audio().unwrap().codec_name, "aac");
    assert!((i.duration.unwrap() - pick.duration.unwrap()).abs() < 3.0);
}

/// Wikimedia Commons (official MediaWiki API): Big Buck Bunny, CC BY 3.0.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn wikimedia_commons_video_and_audio() {
    let (core, _d) = core();
    let a = core.analyze(AnalyzeRequest { url: "https://commons.wikimedia.org/wiki/File:Big_Buck_Bunny_4K.webm".into(), ..Default::default() }).await;
    assert_eq!(a.kind, "media", "{:?}", a.message);
    let m = a.media.clone().unwrap();
    let heights: Vec<_> = m.variants.iter().filter_map(|v| v.height).collect();
    println!("Commons variants: {:?}", m.variants.iter().map(|v| (v.label.clone(), v.vcodec.clone(), v.acodec.clone())).collect::<Vec<_>>());
    assert!(heights.len() >= 4, "several real resolutions: {heights:?}");
    let v240 = m.variants.iter().find(|v| v.height == Some(240)).expect("240p version");
    // WebM kept as it is (stream copy).
    let id = core.add_media(&a.id, &v240.id, "original", false, Some("bbb-240p".into()), None, None, false).unwrap();
    core.start(id).unwrap();
    let d = finish(&core, id).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    let i = probe(&core, &d).await;
    println!("WebM: {} {:?} {:?} {:?}s {}", d.file_name, i.video().map(|s| (&s.codec_name, s.height)), i.audio().map(|s| &s.codec_name), i.duration, d.verification);
    assert!(d.file_name.ends_with(".webm"));
    assert_eq!(i.video().unwrap().codec_name, "vp9");
    assert_eq!(i.audio().unwrap().codec_name, "opus");
    assert!(i.duration.unwrap() > 500.0);
    // Audio only, converted to M4A (Opus → AAC).
    let id = core.add_media(&a.id, &v240.id, "m4a", true, Some("bbb-audio".into()), None, None, false).unwrap();
    core.start(id).unwrap();
    let d = finish(&core, id).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    let i = probe(&core, &d).await;
    println!("M4A: {} {:?} {:?}s", d.file_name, i.audio().map(|s| &s.codec_name), i.duration);
    assert!(d.file_name.ends_with(".m4a"));
    assert_eq!(i.audio().unwrap().codec_name, "aac");
    assert!(i.video().is_none());
}

/// Internet Archive (official metadata API): "Popeye for President" (1956), public domain.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn internet_archive_mp4_and_mp3() {
    let (core, _d) = core();
    let a = core.analyze(AnalyzeRequest { url: "https://archive.org/details/Popeye_forPresident".into(), ..Default::default() }).await;
    assert_eq!(a.kind, "media", "{:?}", a.message);
    let m = a.media.clone().unwrap();
    println!("Archive variants: {:?}", m.variants.iter().map(|v| (v.label.clone(), v.vcodec.clone(), v.acodec.clone(), v.size)).collect::<Vec<_>>());
    let mp4 = m.variants.iter().find(|v| v.label.contains("512kb.mp4")).expect("the 512kb MP4");
    let id = core.add_media(&a.id, &mp4.id, "mp4", false, Some("popeye".into()), None, None, false).unwrap();
    core.start(id).unwrap();
    let d = finish(&core, id).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    let i = probe(&core, &d).await;
    println!("MP4: {} {:?} {:?} {:?}s sha256={:?}", d.file_name, i.video().map(|s| (&s.codec_name, s.height)), i.audio().map(|s| &s.codec_name), i.duration, d.sha256);
    assert!(d.file_name.ends_with(".mp4"));
    assert!(i.video().is_some() && i.audio().is_some());
    let id = core.add_media(&a.id, &mp4.id, "mp3", true, Some("popeye-audio".into()), None, None, false).unwrap();
    core.start(id).unwrap();
    let d = finish(&core, id).await;
    assert_eq!(d.status, "completed", "{:?}", d.error);
    let i = probe(&core, &d).await;
    println!("MP3: {} {:?} {:?}s", d.file_name, i.audio().map(|s| &s.codec_name), i.duration);
    assert_eq!(i.audio().unwrap().codec_name, "mp3");
    assert!(i.video().is_none());
}
