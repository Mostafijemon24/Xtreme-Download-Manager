//! The download engine: probing, multi-connection segmented transfers with dynamic
//! segment splitting, single-stream fallback, retries, interface failover, pause/resume,
//! crash recovery and post-download verification.

use crate::core::{Core, Live};
use crate::model::{Download, Secrets, Segment};
use crate::net::Path as NetPath;
use crate::util;
use futures_util::StreamExt;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

/// Connections per download when nothing is set. From the original: when the registry
/// value MaxConnectionsNumber is missing, IDMan.exe stores 8 (0x5006b7).
pub const DEFAULT_CONNECTIONS: u32 = 8;
/// A connection with no data for this long is restarted. From the original: the connection
/// state machine sub_5935b0 restarts at 30 s since the last data (cmp 0x1e at 0x593c03 /
/// 0x593fe7; seconds measured by sub_569900).
pub const STALL_TIMEOUT_SECS: u64 = 30;
/// Free space kept in reserve beyond the file itself. From the original installer:
/// sub_401000 is called with 0x9c4000 = 10,240,000 bytes (0x401a83).
pub const DISK_SPACE_RESERVE: u64 = 0x9c4000;
pub const STALL_MESSAGE: &str = "Connection restarted because of timeout (no data for 30 seconds).";

/// Smallest piece a new segment may get when splitting (dynamic segmentation).
/// Not found in the original's code (searched); XDM's own value.
pub const MIN_SPLIT: u64 = 256 * 1024;
/// Below this size a file is fetched over a single connection.
pub const MIN_SEGMENTED_SIZE: u64 = 1024 * 1024;

#[derive(Debug, Clone, serde::Serialize)]
pub struct Probe {
    pub final_url: String,
    pub status: u16,
    pub size: Option<u64>,
    pub ranges: bool,
    pub mime: Option<String>,
    pub filename: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

#[derive(Debug)]
pub enum RunError {
    Stopped,
    Failed(String),
}

impl From<String> for RunError {
    fn from(s: String) -> Self {
        RunError::Failed(s)
    }
}

pub fn friendly_reqwest_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "The server stopped responding. XDM will retry; check your connection if this continues.".into()
    } else if e.is_connect() {
        "Couldn't connect to the server. Check your internet connection and try again.".into()
    } else if e.is_redirect() {
        "The link redirected too many times.".into()
    } else if e.is_body() || e.is_decode() {
        "The connection was interrupted while downloading.".into()
    } else {
        format!("Network error: {e}")
    }
}

pub fn friendly_status(code: u16) -> String {
    match code {
        401 | 407 => format!("The server asked for a login (HTTP {code}). Add the user name and password, or send the link again from your signed-in browser."),
        403 => "The server refused access (HTTP 403). The link may have expired or need you to be signed in. Send it again from your browser.".into(),
        404 | 410 => format!("The file wasn't found on the server (HTTP {code}). The link may be broken or expired."),
        416 => "The server couldn't resume from where the download stopped (HTTP 416).".into(),
        429 => "The server is limiting requests right now (HTTP 429). Try again in a few minutes.".into(),
        c if c >= 500 => format!("The server had a problem (HTTP {c})."),
        c => format!("The server answered with HTTP {c}."),
    }
}

pub fn apply_headers(mut rb: reqwest::RequestBuilder, d_referrer: Option<&str>, d_ua: Option<&str>, s: &Secrets) -> reqwest::RequestBuilder {
    if let Some(r) = d_referrer {
        rb = rb.header(reqwest::header::REFERER, r);
    }
    if let Some(ua) = d_ua {
        rb = rb.header(reqwest::header::USER_AGENT, ua);
    }
    if let Some(c) = &s.cookies {
        rb = rb.header(reqwest::header::COOKIE, c);
    }
    if let Some(u) = &s.auth_user {
        rb = rb.basic_auth(u, s.auth_pass.as_deref());
    }
    for (k, v) in &s.extra_headers {
        rb = rb.header(k.as_str(), v.as_str());
    }
    // Ranges must be byte-exact, so never accept compressed transfer.
    rb.header(reqwest::header::ACCEPT_ENCODING, "identity")
}

/// Ask the server about a URL without downloading it: final address after redirects,
/// size, range support, type, name and validators.
pub async fn probe(client: &reqwest::Client, url: &str, referrer: Option<&str>, ua: Option<&str>, s: &Secrets) -> Result<Probe, String> {
    let rb = apply_headers(client.get(url), referrer, ua, s).header(reqwest::header::RANGE, "bytes=0-0");
    let resp = rb.send().await.map_err(|e| friendly_reqwest_error(&e))?;
    let status = resp.status().as_u16();
    if !(status == 200 || status == 206) {
        return Err(friendly_status(status));
    }
    let h = resp.headers();
    let get = |n: reqwest::header::HeaderName| h.get(n).and_then(|v| v.to_str().ok()).map(|s| s.to_string());
    let mut size = None;
    let mut ranges = false;
    if status == 206 {
        if let Some(cr) = get(reqwest::header::CONTENT_RANGE) {
            // bytes 0-0/12345
            if let Some(total) = cr.rsplit('/').next() {
                size = total.trim().parse::<u64>().ok();
                ranges = size.is_some();
            }
        }
    } else {
        size = resp.content_length().filter(|_| get(reqwest::header::CONTENT_ENCODING).map(|e| e == "identity").unwrap_or(true));
    }
    let mime = get(reqwest::header::CONTENT_TYPE).map(|m| m.split(';').next().unwrap_or("").trim().to_ascii_lowercase());
    let final_url = resp.url().to_string();
    let filename = get(reqwest::header::CONTENT_DISPOSITION)
        .and_then(|d| util::filename_from_disposition(&d))
        .or_else(|| url::Url::parse(&final_url).ok().and_then(|u| util::filename_from_url(&u)));
    Ok(Probe {
        final_url,
        status,
        size,
        ranges,
        mime,
        filename,
        etag: get(reqwest::header::ETAG),
        last_modified: get(reqwest::header::LAST_MODIFIED),
    })
}

/// Decide the saved file name from what the server said.
pub fn decide_name(p: &Probe, wanted: Option<&str>) -> String {
    let mut name = wanted
        .filter(|w| !w.trim().is_empty())
        .map(|w| w.to_string())
        .or_else(|| p.filename.clone())
        .unwrap_or_else(|| "download".into());
    name = util::sanitize_file_name(&name);
    if util::extension_of(&name).is_none() {
        if let Some(e) = p.mime.as_deref().and_then(util::ext_for_mime) {
            name = format!("{name}.{e}");
        }
    }
    name
}

fn init_segments(size: u64, connections: u32) -> Vec<Segment> {
    let n = connections.max(1) as u64;
    let n = n.min((size / MIN_SPLIT).max(1));
    let base = size / n;
    let mut v = vec![];
    let mut start = 0;
    for i in 0..n {
        let end = if i == n - 1 { size - 1 } else { start + base - 1 };
        v.push(Segment { idx: i as u32, start, end, pos: 0, iface: None, busy: false });
        start = end + 1;
    }
    v
}

/// Pick a segment for a worker: an idle unfinished one, or split the biggest running one.
fn claim_segment(segs: &mut Vec<Segment>, iface: &str) -> Option<usize> {
    if let Some(i) = segs.iter().position(|s| !s.busy && !s.done()) {
        segs[i].busy = true;
        segs[i].iface = Some(iface.to_string());
        return Some(i);
    }
    let (bi, rem) = segs
        .iter()
        .enumerate()
        .filter(|(_, s)| s.busy && !s.done())
        .map(|(i, s)| (i, s.remaining()))
        .max_by_key(|(_, r)| *r)?;
    if rem < MIN_SPLIT * 2 {
        return None;
    }
    let cur = segs[bi].start + segs[bi].pos;
    let mid = cur + rem / 2;
    let old_end = segs[bi].end;
    segs[bi].end = mid - 1;
    let idx = segs.iter().map(|s| s.idx).max().unwrap_or(0) + 1;
    segs.push(Segment { idx, start: mid, end: old_end, pos: 0, iface: Some(iface.to_string()), busy: true });
    Some(segs.len() - 1)
}

#[cfg(unix)]
fn write_at(f: &std::fs::File, buf: &[u8], off: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    f.write_all_at(buf, off)
}
#[cfg(windows)]
fn write_at(f: &std::fs::File, mut buf: &[u8], mut off: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = f.seek_write(buf, off)?;
        buf = &buf[n..];
        off += n as u64;
    }
    Ok(())
}

struct WorkerCtx {
    core: Arc<Core>,
    live: Arc<Live>,
    id: i64,
    url: String,
    referrer: Option<String>,
    ua: Option<String>,
    secrets: Secrets,
    file: Arc<std::fs::File>,
    paths: Vec<NetPath>,
    max_retries: u32,
}

/// One connection: keeps claiming and downloading segments until nothing is left.
async fn segment_worker(w: Arc<WorkerCtx>, mut path_idx: usize) -> Result<(), String> {
    let mut failures = 0u32;
    loop {
        if w.live.cancel.is_cancelled() {
            return Ok(());
        }
        // Failover: move off an interface that keeps failing, or a mobile link over its limit.
        let mut path = w.paths[path_idx % w.paths.len()].clone();
        let over_limit = path.kind == "mobile" && w.core.mobile_limit_reached();
        if (w.core.net.is_down(&path.iface) || over_limit) && w.paths.len() > 1 {
            if let Some(alt) = (1..w.paths.len())
                .map(|k| (path_idx + k) % w.paths.len())
                .find(|&k| !w.core.net.is_down(&w.paths[k].iface) && !(w.paths[k].kind == "mobile" && w.core.mobile_limit_reached()))
            {
                path_idx = alt;
                path = w.paths[alt].clone();
            } else if over_limit {
                return Ok(());
            }
        } else if over_limit {
            return Err("The mobile data limit has been reached, so the download stopped. Raise the limit or switch to Wi-Fi.".into());
        }
        let claimed = {
            let mut segs = w.live.segs.lock().unwrap();
            claim_segment(&mut segs, &path.iface).map(|i| (i, segs[i].start + segs[i].pos, segs[i].end))
        };
        let Some((si, from, to)) = claimed else { return Ok(()) };
        w.live.active_workers.fetch_add(1, Ordering::Relaxed);
        let res = fetch_range(&w, &path, si, from, to).await;
        w.live.active_workers.fetch_sub(1, Ordering::Relaxed);
        {
            let mut segs = w.live.segs.lock().unwrap();
            if let Some(s) = segs.get_mut(si) {
                s.busy = false;
            }
        }
        match res {
            Ok(progressed) => {
                w.core.net.report_success(&path.iface);
                if progressed {
                    failures = 0;
                }
            }
            Err(e) => {
                if w.live.cancel.is_cancelled() {
                    return Ok(());
                }
                w.core.net.report_failure(&path.iface);
                failures += 1;
                if failures > w.max_retries {
                    return Err(e);
                }
                if w.paths.len() > 1 {
                    path_idx += 1;
                }
                w.live.set_note(format!("Connection problem, retrying ({failures}/{}): {e}", w.max_retries));
                let delay = Duration::from_millis((500u64 << failures.min(6)).min(30_000));
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = w.live.cancel.cancelled() => return Ok(()),
                }
            }
        }
    }
}

/// Download bytes [from, to] of segment `si`. Returns whether any bytes arrived.
async fn fetch_range(w: &WorkerCtx, path: &NetPath, si: usize, from: u64, to: u64) -> Result<bool, String> {
    let rb = apply_headers(path.client.get(&w.url), w.referrer.as_deref(), w.ua.as_deref(), &w.secrets)
        .header(reqwest::header::RANGE, format!("bytes={from}-{to}"));
    let resp = tokio::select! {
        r = rb.send() => r.map_err(|e| friendly_reqwest_error(&e))?,
        _ = w.live.cancel.cancelled() => return Ok(false),
    };
    if resp.status().as_u16() != 206 {
        return Err(if resp.status().is_success() {
            "The server stopped accepting multi-part requests.".to_string()
        } else {
            friendly_status(resp.status().as_u16())
        });
    }
    // The server must answer with exactly the range asked for.
    let cr = resp.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if !cr.starts_with(&format!("bytes {from}-")) {
        return Err(format!("The server sent the wrong part of the file ({cr})."));
    }
    let mut stream = resp.bytes_stream();
    let mut progressed = false;
    loop {
        let chunk = tokio::select! {
            c = tokio::time::timeout(Duration::from_secs(STALL_TIMEOUT_SECS), stream.next()) => match c {
                Ok(c) => c,
                Err(_) => return Err(STALL_MESSAGE.into()),
            },
            _ = w.live.cancel.cancelled() => return Ok(progressed),
        };
        let Some(chunk) = chunk else { break };
        let chunk = chunk.map_err(|e| friendly_reqwest_error(&e))?;
        let (written, finished) = {
            let mut segs = w.live.segs.lock().unwrap();
            let s = &mut segs[si];
            let off = s.start + s.pos;
            if off > s.end {
                (0, true)
            } else {
                let room = (s.end + 1 - off) as usize;
                let n = room.min(chunk.len());
                write_at(&w.file, &chunk[..n], off).map_err(|e| format!("Couldn't write to the disk: {e}"))?;
                s.pos += n as u64;
                (n as u64, s.done())
            }
        };
        if written > 0 {
            progressed = true;
            w.live.downloaded.fetch_add(written, Ordering::Relaxed);
            w.live.add_iface_bytes(&path.iface, &path.kind, written);
            w.core.net.add_bytes(&path.iface, written);
            w.core.throttle(&w.live).await;
        }
        if finished {
            break;
        }
    }
    let segs = w.live.segs.lock().unwrap();
    if !segs[si].done() {
        return Err("The connection closed before this part finished.".into());
    }
    Ok(progressed)
}

impl Core {
    /// Fetch a URL to `dest` (a temp file) using the segmented engine. Used by both
    /// ordinary downloads and media streams. Updates `live` as it goes.
    pub async fn transfer(self: &Arc<Self>, id: i64, live: &Arc<Live>, url: &str, dest: &std::path::Path, probe: &Probe, connections: u32, paths: Vec<NetPath>, referrer: Option<String>, ua: Option<String>, secrets: Secrets, resume_segments: Vec<Segment>) -> Result<(), RunError> {
        let max_retries = self.settings().max_retries;
        let size = probe.size;
        if let Some(sz) = size {
            if probe.ranges && sz >= MIN_SEGMENTED_SIZE && connections > 1 {
                let file = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(dest).map_err(|e| format!("Couldn't create the file: {e}"))?;
                let existing = file.metadata().map(|m| m.len()).unwrap_or(0);
                let mut segs = resume_segments;
                let valid = existing == sz && !segs.is_empty() && segs.iter().all(|s| s.end < sz);
                if !valid {
                    segs = init_segments(sz, connections);
                    live.downloaded.store(0, Ordering::Relaxed);
                } else {
                    let done: u64 = segs.iter().map(|s| s.pos.min(s.len())).sum();
                    live.downloaded.store(done, Ordering::Relaxed);
                }
                if existing != sz {
                    file.set_len(sz).map_err(|e| format!("Couldn't reserve disk space: {e}"))?;
                }
                for s in segs.iter_mut() {
                    s.busy = false;
                }
                *live.segs.lock().unwrap() = segs;
                let ctx = Arc::new(WorkerCtx {
                    core: self.clone(),
                    live: live.clone(),
                    id,
                    url: url.to_string(),
                    referrer,
                    ua,
                    secrets,
                    file: Arc::new(file),
                    paths: paths.clone(),
                    max_retries,
                });
                let mut handles = vec![];
                for i in 0..connections as usize {
                    let c = ctx.clone();
                    handles.push(tokio::spawn(async move { segment_worker(c, i).await }));
                    // Stagger connection setup a little, as servers dislike bursts.
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
                let mut last_err = None;
                for h in handles {
                    match h.await {
                        Ok(Err(e)) => last_err = Some(e),
                        Err(e) => last_err = Some(format!("Internal error: {e}")),
                        _ => {}
                    }
                }
                let _ = ctx.id;
                if live.cancel.is_cancelled() {
                    return Err(RunError::Stopped);
                }
                let all_done = live.segs.lock().unwrap().iter().all(|s| s.done());
                if !all_done {
                    return Err(RunError::Failed(last_err.unwrap_or_else(|| "The download stopped before it finished.".into())));
                }
                ctx.file.sync_all().map_err(|e| format!("Couldn't save the file: {e}"))?;
                return Ok(());
            }
        }
        self.single_stream(live, url, dest, probe, &paths, referrer, ua, secrets, max_retries).await
    }

    async fn single_stream(self: &Arc<Self>, live: &Arc<Live>, url: &str, dest: &std::path::Path, probe: &Probe, paths: &[NetPath], referrer: Option<String>, ua: Option<String>, secrets: Secrets, max_retries: u32) -> Result<(), RunError> {
        use std::io::Write;
        let mut failures = 0u32;
        let mut path_idx = 0usize;
        *live.segs.lock().unwrap() = vec![];
        loop {
            let path = &paths[path_idx % paths.len()];
            let existing = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
            let resume_from = if probe.ranges && existing > 0 { existing } else { 0 };
            let mut rb = apply_headers(path.client.get(url), referrer.as_deref(), ua.as_deref(), &secrets);
            if resume_from > 0 {
                rb = rb.header(reqwest::header::RANGE, format!("bytes={resume_from}-"));
                if let Some(e) = &probe.etag {
                    rb = rb.header(reqwest::header::IF_RANGE, e);
                }
            }
            let attempt: Result<(), String> = async {
                let resp = tokio::select! {
                    r = rb.send() => r.map_err(|e| friendly_reqwest_error(&e))?,
                    _ = live.cancel.cancelled() => return Ok(()),
                };
                let st = resp.status().as_u16();
                let append = st == 206 && resume_from > 0;
                if !(st == 200 || st == 206) {
                    return Err(friendly_status(st));
                }
                let mut f = std::fs::OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(dest).map_err(|e| format!("Couldn't create the file: {e}"))?;
                live.downloaded.store(if append { resume_from } else { 0 }, Ordering::Relaxed);
                *live.segs.lock().unwrap() = vec![Segment { idx: 0, start: 0, end: probe.size.map(|s| s.saturating_sub(1)).unwrap_or(u64::MAX - 1), pos: live.downloaded.load(Ordering::Relaxed), iface: Some(path.iface.clone()), busy: true }];
                live.active_workers.store(1, Ordering::Relaxed);
                let mut stream = resp.bytes_stream();
                loop {
                    let c = tokio::select! {
                        c = tokio::time::timeout(Duration::from_secs(STALL_TIMEOUT_SECS), stream.next()) => match c {
                            Ok(c) => c,
                            Err(_) => { live.active_workers.store(0, Ordering::Relaxed); return Err(STALL_MESSAGE.to_string()) }
                        },
                        _ = live.cancel.cancelled() => { live.active_workers.store(0, Ordering::Relaxed); return Ok(()) },
                    };
                    let Some(c) = c else { break };
                    let c = c.map_err(|e| friendly_reqwest_error(&e))?;
                    f.write_all(&c).map_err(|e| format!("Couldn't write to the disk: {e}"))?;
                    let n = c.len() as u64;
                    live.downloaded.fetch_add(n, Ordering::Relaxed);
                    if let Some(s) = live.segs.lock().unwrap().get_mut(0) {
                        s.pos += n;
                    }
                    live.add_iface_bytes(&path.iface, &path.kind, n);
                    self.net.add_bytes(&path.iface, n);
                    self.throttle(live).await;
                }
                live.active_workers.store(0, Ordering::Relaxed);
                f.sync_all().map_err(|e| format!("Couldn't save the file: {e}"))?;
                if let Some(sz) = probe.size {
                    let got = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
                    if got < sz {
                        return Err("The connection closed before the file finished.".into());
                    }
                }
                Ok(())
            }
            .await;
            if live.cancel.is_cancelled() {
                return Err(RunError::Stopped);
            }
            match attempt {
                Ok(()) => {
                    if let Some(s) = live.segs.lock().unwrap().get_mut(0) {
                        s.busy = false;
                        if probe.size.is_none() {
                            s.end = s.pos.saturating_sub(1);
                        }
                    }
                    return Ok(());
                }
                Err(e) => {
                    self.net.report_failure(&path.iface);
                    failures += 1;
                    if failures > max_retries {
                        return Err(RunError::Failed(e));
                    }
                    path_idx += 1;
                    live.set_note(format!("Connection problem, retrying ({failures}/{max_retries}): {e}"));
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis((500u64 << failures.min(6)).min(30_000))) => {}
                        _ = live.cancel.cancelled() => return Err(RunError::Stopped),
                    }
                }
            }
        }
    }

    /// Run an ordinary file download from start (or resume) to a verified file.
    pub async fn run_file(self: &Arc<Self>, id: i64, live: Arc<Live>) -> Result<(), RunError> {
        let d = self.get(id).ok_or_else(|| RunError::Failed("Download not found".into()))?;
        let secrets = self.secrets_for(id);
        let settings = self.settings();
        let mode = d.net_mode.clone().unwrap_or(settings.network_mode.clone());
        let (paths, note) = self.net.paths_for_mode(&mode, !self.mobile_limit_reached()).map_err(RunError::Failed)?;
        if let Some(n) = note {
            live.set_note(n);
        }
        self.set_stage(id, "Contacting server", None);
        let p = probe(&paths[0].client, &d.url, d.referrer.as_deref(), d.user_agent.as_deref(), &secrets).await.map_err(RunError::Failed)?;
        // A web page is never saved under a file or media name.
        let ext = util::extension_of(&d.file_name).unwrap_or_default();
        if p.mime.as_deref().map(|m| m == "text/html" || m == "application/xhtml+xml").unwrap_or(false) && !matches!(ext.as_str(), "html" | "htm") {
            return Err(RunError::Failed("This link opens a web page, not a file. Use Add URL so XDM can look for videos or files on that page.".into()));
        }
        // Revalidate: did the remote file change since we started?
        let mut resume = d.segments.clone();
        let changed = (d.downloaded > 0 || !resume.is_empty())
            && (d.size != p.size
                || (d.etag.is_some() && p.etag.is_some() && d.etag != p.etag)
                || (d.last_modified.is_some() && p.last_modified.is_some() && d.last_modified != p.last_modified));
        if changed {
            resume.clear();
            let _ = std::fs::remove_file(d.temp_path());
            live.set_note("The file changed on the server, so the download started over.".into());
        }
        self.update(id, |x| {
            x.final_url = Some(p.final_url.clone());
            x.size = p.size;
            x.mime = p.mime.clone();
            x.resumable = p.ranges;
            x.etag = p.etag.clone();
            x.last_modified = p.last_modified.clone();
            if changed {
                x.downloaded = 0;
                x.segments.clear();
            }
        });
        let d = self.get(id).unwrap();
        std::fs::create_dir_all(&d.save_dir).map_err(|e| format!("Couldn't create the folder {}: {e}", d.save_dir))?;
        if let Some(sz) = p.size {
            let have = std::fs::metadata(d.temp_path()).map(|m| m.len()).unwrap_or(0).min(sz);
            let need = sz.saturating_sub(if p.ranges { d.downloaded.min(have) } else { 0 });
            if let Ok(free) = fs4::available_space(&d.save_dir) {
                if free < need + DISK_SPACE_RESERVE {
                    return Err(RunError::Failed(format!("Not enough disk space: {} needed, {} free. Free up space or choose another folder in Settings.", util::human_bytes(need), util::human_bytes(free))));
                }
            }
        }
        self.set_stage(id, "Downloading", None);
        let temp = d.temp_path();
        let conns = self.connections_for(&p.final_url, d.connections);
        self.transfer(id, &live, &p.final_url, &temp, &p, conns, paths, d.referrer.clone(), d.user_agent.clone(), secrets, resume).await?;
        self.finish_file(id, &temp).await
    }

    /// Verify a finished temp file and move it into place.
    pub async fn finish_file(self: &Arc<Self>, id: i64, temp: &std::path::Path) -> Result<(), RunError> {
        self.update(id, |x| x.status = "verifying".into());
        self.set_stage(id, "Verifying file", None);
        let d = self.get(id).unwrap();
        let len = std::fs::metadata(temp).map(|m| m.len()).map_err(|e| format!("The downloaded file is missing: {e}"))?;
        if let Some(sz) = d.size {
            if len != sz {
                return Err(RunError::Failed(format!("Size check failed: expected {} bytes, got {len}. The download will restart if you resume it.", sz)));
            }
        }
        let mut head = vec![0u8; 8192];
        {
            use std::io::Read;
            let mut f = std::fs::File::open(temp).map_err(|e| e.to_string())?;
            let n = f.read(&mut head).unwrap_or(0);
            head.truncate(n);
        }
        let mut name = d.file_name.clone();
        let ext = util::extension_of(&name).unwrap_or_default();
        if util::looks_like_html(&head) && !matches!(ext.as_str(), "html" | "htm" | "xml" | "txt" | "svg") {
            let _ = std::fs::remove_file(temp);
            return Err(RunError::Failed("The server sent a web page instead of the file, so nothing was saved. The link may need you to sign in, or it isn't a direct download link.".into()));
        }
        // Signature check: never keep a misleading extension (e.g. WebM saved as .mp4).
        let mut note = None;
        if let Some(kind) = infer::get(&head) {
            let actual = kind.extension();
            let confident = matches!(kind.matcher_type(), infer::MatcherType::Video | infer::MatcherType::Audio | infer::MatcherType::Image)
                || matches!(actual, "pdf" | "zip" | "rar" | "7z" | "gz" | "xz" | "bz2" | "zst");
            if confident && !ext.is_empty() && !util::same_family(&ext, actual) && !(ext == "tar" && actual == "gz") {
                note = Some(format!("The file is really {} (not {}), so it was saved with the correct extension.", actual.to_uppercase(), ext.to_uppercase()));
                name = util::with_extension(&name, actual);
            } else if ext.is_empty() {
                name = format!("{name}.{actual}");
            }
            self.update(id, |x| {
                if x.mime.as_deref().map(|m| m == "application/octet-stream" || m.is_empty()).unwrap_or(true) {
                    x.mime = Some(kind.mime_type().to_string());
                }
            });
        }
        // Checksum.
        let t = temp.to_path_buf();
        let sha = tokio::task::spawn_blocking(move || sha256_file(&t)).await.map_err(|e| e.to_string())?.map_err(|e| format!("Couldn't read the file to verify it: {e}"))?;
        let dir = std::path::PathBuf::from(&d.save_dir);
        let final_path = util::unique_path(&dir, &name);
        if !util::is_within(&dir, &final_path) {
            return Err(RunError::Failed("Refused an unsafe file location.".into()));
        }
        std::fs::rename(temp, &final_path).map_err(|e| format!("Couldn't move the file into place: {e}"))?;
        let final_name = final_path.file_name().unwrap().to_string_lossy().to_string();
        let category = util::category_for(&final_name, d.mime.as_deref()).to_string();
        let mut verification = "verified".to_string();
        if (category == "video" || category == "audio") && self.settings().verify_media {
            if let Some(fp) = crate::media::ffprobe_path(&self.settings()) {
                self.set_stage(id, "Checking media", None);
                match crate::media::probe_file(&fp, &final_path).await {
                    Ok(info) if info.duration.unwrap_or(0.0) > 0.0 || !info.streams.is_empty() => verification = "media_ok".into(),
                    _ => note = Some("The file downloaded completely, but it couldn't be read as media. It may be damaged at the source.".into()),
                }
            }
        }
        self.update(id, |x| {
            x.file_name = final_name.clone();
            x.category = category.clone();
            x.sha256 = Some(sha.clone());
            x.verification = verification.clone();
            if note.is_some() {
                x.note = note.clone();
            }
        });
        Ok(())
    }
}

pub fn sha256_file(p: &std::path::Path) -> std::io::Result<String> {
    use sha2::Digest;
    use std::io::Read;
    let mut f = std::fs::File::open(p)?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

pub fn new_download(url: &str) -> Download {
    Download {
        url: url.to_string(),
        status: "queued".into(),
        kind: "file".into(),
        created_at: util::now(),
        connections: DEFAULT_CONNECTIONS,
        verification: "pending".into(),
        category: "other".into(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn segments_cover_file() {
        let s = init_segments(10_000_000, 8);
        assert_eq!(s.len(), 8);
        assert_eq!(s[0].start, 0);
        assert_eq!(s.last().unwrap().end, 9_999_999);
        for w in s.windows(2) {
            assert_eq!(w[0].end + 1, w[1].start);
        }
    }
    #[test]
    fn split_largest() {
        let mut s = init_segments(4 * 1024 * 1024, 1);
        assert_eq!(claim_segment(&mut s, "a"), Some(0));
        let i = claim_segment(&mut s, "b").unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].end + 1, s[i].start);
        assert_eq!(s[i].end, 4 * 1024 * 1024 - 1);
    }
}
