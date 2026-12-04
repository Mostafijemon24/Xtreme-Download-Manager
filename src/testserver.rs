//! Local HTTP server used by the automated tests, the self-test and the screenshot.
//! Serves deterministic files with byte ranges, optional throttling and injected
//! connection drops, real media generated with FFmpeg, and HTML pages.

use axum::body::{Body, Bytes};
use axum::extract::{Path as AxPath, Query, State};
use axum::http::{header, HeaderMap, Response, StatusCode};
use axum::routing::get;
use axum::Router;
use futures_util::stream;
use serde::Deserialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct St {
    static_dir: PathBuf,
    failures: Arc<Mutex<HashMap<String, u32>>>,
    stalls: Arc<Mutex<HashMap<String, Arc<std::sync::atomic::AtomicBool>>>>,
    hits: Arc<AtomicU32>,
}

#[derive(Deserialize)]
struct FileQ {
    size: Option<u64>,
    seed: Option<u64>,
    /// KB per second per connection.
    rate: Option<u64>,
    ranges: Option<u8>,
    fail_after: Option<u64>,
    fail_times: Option<u32>,
    /// Stop sending (without closing) after this many bytes, on the first request only.
    stall_after: Option<u64>,
    ctype: Option<String>,
}

pub fn byte_at(i: u64, seed: u64) -> u8 {
    ((i.wrapping_mul(2654435761) ^ seed.wrapping_mul(0x9E3779B97F4A7C15)) >> 7) as u8
}

pub fn expected_sha256(size: u64, seed: u64) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    let mut buf = Vec::with_capacity(1 << 16);
    let mut i = 0;
    while i < size {
        buf.clear();
        let end = (i + (1 << 16)).min(size);
        buf.extend((i..end).map(|x| byte_at(x, seed)));
        h.update(&buf);
        i = end;
    }
    hex::encode(h.finalize())
}

fn parse_range(h: &HeaderMap, size: u64) -> Option<(u64, u64)> {
    let r = h.get(header::RANGE)?.to_str().ok()?.strip_prefix("bytes=")?;
    let (a, b) = r.split_once('-')?;
    let start: u64 = a.trim().parse().ok()?;
    let end: u64 = if b.trim().is_empty() { size - 1 } else { b.trim().parse::<u64>().ok()?.min(size - 1) };
    (start <= end && start < size).then_some((start, end))
}

async fn files(State(st): State<St>, AxPath(name): AxPath<String>, Query(q): Query<FileQ>, headers: HeaderMap) -> Response<Body> {
    st.hits.fetch_add(1, Ordering::Relaxed);
    let size = q.size.unwrap_or(1 << 20);
    let seed = q.seed.unwrap_or(1);
    let ranges = q.ranges.unwrap_or(1) == 1;
    let (start, end, status) = match (ranges, parse_range(&headers, size)) {
        (true, Some((a, b))) => (a, b, StatusCode::PARTIAL_CONTENT),
        _ => (0, size - 1, StatusCode::OK),
    };
    let mut fail_at = None;
    if let (Some(fa), Some(ft)) = (q.fail_after, q.fail_times) {
        let mut f = st.failures.lock().unwrap();
        let n = f.entry(name.clone()).or_insert(0);
        if *n < ft {
            *n += 1;
            fail_at = Some(fa);
        }
    }
    // The first stream to actually pass `stall_after` bytes hangs.
    let stall_at = q.stall_after.filter(|_| !headers.contains_key(header::RANGE));
    let stall_used = st.stalls.lock().unwrap().entry(name.clone()).or_insert_with(|| Arc::new(std::sync::atomic::AtomicBool::new(false))).clone();
    let rate = q.rate.unwrap_or(0) * 1024;
    let chunk: u64 = if rate > 0 { (rate / 10).clamp(1024, 65536) } else { 65536 };
    let s = stream::unfold((start, 0u64), move |(pos, sent)| { let stall_used = stall_used.clone(); async move {
        if pos > end {
            return None;
        }
        if let Some(fa) = fail_at {
            if sent >= fa {
                return Some((Err(std::io::Error::new(std::io::ErrorKind::ConnectionReset, "injected failure")), (end + 1, sent)));
            }
        }
        if let Some(sa) = stall_at {
            if pos >= sa && !stall_used.swap(true, Ordering::SeqCst) {
                // Hang silently, as a dead connection does.
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
        }
        let n = chunk.min(end + 1 - pos);
        if rate > 0 {
            tokio::time::sleep(std::time::Duration::from_secs_f64(n as f64 / rate as f64)).await;
        }
        let data: Vec<u8> = (pos..pos + n).map(|i| byte_at(i, seed)).collect();
        Some((Ok::<Bytes, std::io::Error>(Bytes::from(data)), (pos + n, sent + n)))
    }});
    let ctype = q.ctype.unwrap_or_else(|| "application/octet-stream".into());
    let mut b = Response::builder().status(status).header(header::CONTENT_TYPE, ctype).header(header::CONTENT_LENGTH, end + 1 - start).header(header::ETAG, format!("\"{size}-{seed}\""));
    if ranges {
        b = b.header(header::ACCEPT_RANGES, "bytes");
        if status == StatusCode::PARTIAL_CONTENT {
            b = b.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
        }
    }
    b.body(Body::from_stream(s)).unwrap()
}

async fn static_file(State(st): State<St>, AxPath(path): AxPath<String>, headers: HeaderMap) -> Response<Body> {
    if path.contains("..") {
        return Response::builder().status(400).body(Body::empty()).unwrap();
    }
    let p = st.static_dir.join(&path);
    let Ok(data) = tokio::fs::read(&p).await else {
        return Response::builder().status(404).body(Body::from("not found")).unwrap();
    };
    let ext = crate::util::extension_of(&path).unwrap_or_default();
    let ctype = match ext.as_str() {
        "mp4" => "video/mp4",
        "m4a" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "webm" => "video/webm",
        "m3u8" => "application/vnd.apple.mpegurl",
        "ts" => "video/mp2t",
        "mpd" => "application/dash+xml",
        "m4s" => "video/iso.segment",
        "html" => "text/html; charset=utf-8",
        _ => "application/octet-stream",
    };
    let size = data.len() as u64;
    let (start, end, status) = match parse_range(&headers, size.max(1)) {
        Some((a, b)) => (a, b, StatusCode::PARTIAL_CONTENT),
        None => (0, size.saturating_sub(1), StatusCode::OK),
    };
    let mut b = Response::builder().status(status).header(header::CONTENT_TYPE, ctype).header(header::ACCEPT_RANGES, "bytes");
    if status == StatusCode::PARTIAL_CONTENT {
        b = b.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
    }
    let body = if size == 0 { vec![] } else { data[start as usize..=end as usize].to_vec() };
    b.body(Body::from(body)).unwrap()
}

async fn page() -> Response<Body> {
    let html = r#"<!doctype html><html><head><title>Sample clip — test page</title>
<meta property="og:title" content="Sample clip">
<meta property="og:video" content="/static/clip.mp4">
<meta property="og:video:type" content="video/mp4">
<meta property="og:image" content="/static/thumb.jpg">
</head><body><h1>Sample clip</h1><video controls src="/static/clip.mp4"></video>
<p><a href="/static/hls/master.m3u8">Stream</a></p></body></html>"#;
    Response::builder().header(header::CONTENT_TYPE, "text/html; charset=utf-8").body(Body::from(html)).unwrap()
}

async fn plain_page() -> Response<Body> {
    let html = "<!doctype html><html><head><title>Just text</title></head><body><p>No media here.</p></body></html>";
    Response::builder().header(header::CONTENT_TYPE, "text/html; charset=utf-8").body(Body::from(html)).unwrap()
}

/// A link that ends in .mp4 but is really a web page (a login wall, for example).
async fn fake_video() -> Response<Body> {
    let html = "<!doctype html><html><head><title>Sign in</title></head><body>Please sign in to watch.</body></html>";
    Response::builder().header(header::CONTENT_TYPE, "text/html").body(Body::from(html)).unwrap()
}

/// Same, but the server lies about the type: the signature check must catch it.
async fn lying_video() -> Response<Body> {
    let html = "<!DOCTYPE html>\n<html><head><title>Error</title></head><body>Access denied</body></html>";
    Response::builder().header(header::CONTENT_TYPE, "video/mp4").body(Body::from(html)).unwrap()
}

async fn redirect(AxPath(name): AxPath<String>) -> Response<Body> {
    Response::builder().status(302).header(header::LOCATION, format!("/files/{name}?size=3000000&seed=9")).body(Body::empty()).unwrap()
}

pub struct TestServer {
    pub base: String,
    pub addr: SocketAddr,
    pub static_dir: PathBuf,
    hits: Arc<AtomicU32>,
}

impl TestServer {
    pub fn hits(&self) -> u32 {
        self.hits.load(Ordering::Relaxed)
    }
}

pub async fn start(static_dir: &Path) -> anyhow::Result<TestServer> {
    std::fs::create_dir_all(static_dir)?;
    let hits = Arc::new(AtomicU32::new(0));
    let st = St { static_dir: static_dir.to_path_buf(), failures: Default::default(), stalls: Default::default(), hits: hits.clone() };
    let app = Router::new()
        .route("/files/{name}", get(files))
        .route("/static/{*path}", get(static_file))
        .route("/page.html", get(page))
        .route("/plain.html", get(plain_page))
        .route("/fake-video.mp4", get(fake_video))
        .route("/lying-video.mp4", get(lying_video))
        .route("/redirect/{name}", get(redirect))
        .with_state(st);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(TestServer { base: format!("http://{addr}"), addr, static_dir: static_dir.to_path_buf(), hits })
}

/// Make real test media with FFmpeg: an H.264/AAC clip, a thumbnail and a two-level HLS stream.
pub async fn generate_media(ffmpeg: &Path, dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir.join("hls"))?;
    let run = |args: Vec<String>| {
        let ff = ffmpeg.to_path_buf();
        async move {
            let out = tokio::process::Command::new(ff).args(&args).output().await?;
            if !out.status.success() {
                anyhow::bail!("ffmpeg failed: {}", String::from_utf8_lossy(&out.stderr));
            }
            Ok::<(), anyhow::Error>(())
        }
    };
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let clip = dir.join("clip.mp4");
    if !clip.exists() {
        let mut a = s(&["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=6", "-f", "lavfi", "-i", "sine=frequency=440:duration=6", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest", "-movflags", "+faststart"]);
        a.push(clip.to_string_lossy().into());
        run(a).await?;
    }
    let thumb = dir.join("thumb.jpg");
    if !thumb.exists() {
        let mut a = s(&["-hide_banner", "-loglevel", "error", "-y", "-i"]);
        a.push(clip.to_string_lossy().into());
        a.extend(s(&["-frames:v", "1", "-vf", "scale=320:-1"]));
        a.push(thumb.to_string_lossy().into());
        run(a).await?;
    }
    let master = dir.join("hls/master.m3u8");
    if !master.exists() {
        let mut a = s(&["-hide_banner", "-loglevel", "error", "-y", "-i"]);
        a.push(clip.to_string_lossy().into());
        a.extend(s(&[
            "-map", "0:v", "-map", "0:a", "-map", "0:v", "-map", "0:a", "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac", "-s:v:0", "640x360", "-s:v:1", "320x180", "-var_stream_map", "v:0,a:0 v:1,a:1", "-master_pl_name", "master.m3u8", "-f", "hls", "-hls_time", "2", "-hls_playlist_type", "vod", "-hls_segment_filename",
        ]));
        a.push(dir.join("hls/seg_%v_%03d.ts").to_string_lossy().into());
        a.push(dir.join("hls/stream_%v.m3u8").to_string_lossy().into());
        run(a).await?;
    }
    Ok(())
}
