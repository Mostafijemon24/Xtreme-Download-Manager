//! Media processing with FFmpeg/FFprobe: probing, choosing stream copy vs real
//! transcoding per container, merging separate video and audio, progress and
//! verifying that the result really is playable media.

use crate::core::{Core, Live};
use crate::engine::{self, RunError};
use crate::model::{Download, Settings};
use crate::util;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use tokio::io::AsyncBufReadExt;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct MediaInput {
    pub url: String,
    /// file | hls | dash | ytdlp (a page address fetched with the yt-dlp engine)
    pub protocol: String,
    /// av | video | audio
    pub role: String,
    pub size: Option<u64>,
    /// FFmpeg stream selector inside the input, e.g. "m:id:video-720" for DASH.
    pub map: Option<String>,
    /// yt-dlp format selector for `ytdlp` inputs, e.g. "299+140/bv*[height<=1080]+ba/b".
    #[serde(default)]
    pub format: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct MediaJob {
    pub title: Option<String>,
    pub inputs: Vec<MediaInput>,
    /// mp4 mkv webm mov avi m4v | mp3 m4a aac wav flac opus ogg | original
    pub output: String,
    pub audio_only: bool,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub duration: Option<f64>,
    pub height: Option<u32>,
    pub category: String,
    pub thumbnail: Option<String>,
    pub adapter: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct StreamInfo {
    pub index: u32,
    pub codec_type: String,
    pub codec_name: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bit_rate: Option<u64>,
    pub channels: Option<u32>,
    pub sample_rate: Option<String>,
    pub id_tag: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct ProbeInfo {
    pub format_name: String,
    pub duration: Option<f64>,
    pub size: Option<u64>,
    pub bit_rate: Option<u64>,
    pub title: Option<String>,
    pub streams: Vec<StreamInfo>,
}

impl ProbeInfo {
    pub fn video(&self) -> Option<&StreamInfo> {
        self.streams.iter().find(|s| s.codec_type == "video" && !matches!(s.codec_name.as_str(), "mjpeg" | "png" | "bmp"))
    }
    pub fn audio(&self) -> Option<&StreamInfo> {
        self.streams.iter().find(|s| s.codec_type == "audio")
    }
}

fn find_tool(settings: &Settings, name: &str) -> Option<PathBuf> {
    // Android: only the copies that ship inside the app can be run.
    #[cfg(target_os = "android")]
    {
        let _ = settings;
        return crate::android::tools().map(|t| if name == "ffprobe" { t.ffprobe } else { t.ffmpeg });
    }
    #[cfg(not(target_os = "android"))]
    find_tool_on_computer(settings, name)
}

#[cfg(not(target_os = "android"))]
fn find_tool_on_computer(settings: &Settings, name: &str) -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = vec![];
    if !settings.ffmpeg_path.trim().is_empty() {
        let p = PathBuf::from(settings.ffmpeg_path.trim());
        if p.is_dir() {
            cands.push(p.join(name));
        } else if let Some(d) = p.parent() {
            cands.push(d.join(name));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            // Bundled sidecar (Tauri externalBin) or Resources folder next to the app.
            cands.push(d.join(name));
            cands.push(d.join("../Resources").join(name));
        }
    }
    for d in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "C:\\ffmpeg\\bin"] {
        cands.push(PathBuf::from(d).join(name));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&path) {
            cands.push(d.join(name));
        }
    }
    let exe_name = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    cands.into_iter().map(|p| if cfg!(windows) && p.extension().is_none() { p.with_file_name(&exe_name) } else { p }).find(|p| p.is_file())
}

pub fn ffmpeg_path(s: &Settings) -> Option<PathBuf> {
    find_tool(s, "ffmpeg")
}
pub fn ffprobe_path(s: &Settings) -> Option<PathBuf> {
    find_tool(s, "ffprobe")
}

static ENCODERS: OnceLock<String> = OnceLock::new();
fn has_encoder(ffmpeg: &Path, name: &str) -> bool {
    let list = ENCODERS.get_or_init(|| {
        std::process::Command::new(ffmpeg)
            .args(["-hide_banner", "-encoders"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default()
    });
    list.lines().any(|l| l.split_whitespace().nth(1) == Some(name))
}

fn parse_probe(v: &serde_json::Value) -> ProbeInfo {
    let f = &v["format"];
    let num = |x: &serde_json::Value| x.as_str().and_then(|s| s.parse::<f64>().ok());
    let mut info = ProbeInfo {
        format_name: f["format_name"].as_str().unwrap_or("").to_string(),
        duration: num(&f["duration"]).filter(|d| *d > 0.0),
        size: num(&f["size"]).map(|x| x as u64),
        bit_rate: num(&f["bit_rate"]).map(|x| x as u64),
        title: f["tags"]["title"].as_str().map(String::from),
        streams: vec![],
    };
    if let Some(arr) = v["streams"].as_array() {
        for s in arr {
            info.streams.push(StreamInfo {
                index: s["index"].as_u64().unwrap_or(0) as u32,
                codec_type: s["codec_type"].as_str().unwrap_or("").into(),
                codec_name: s["codec_name"].as_str().unwrap_or("").into(),
                width: s["width"].as_u64().map(|x| x as u32),
                height: s["height"].as_u64().map(|x| x as u32),
                bit_rate: num(&s["bit_rate"]).map(|x| x as u64).or_else(|| s["tags"]["variant_bitrate"].as_str().and_then(|b| b.parse().ok())),
                channels: s["channels"].as_u64().map(|x| x as u32),
                sample_rate: s["sample_rate"].as_str().map(String::from),
                id_tag: s["tags"]["id"].as_str().map(String::from),
            });
        }
    }
    info
}

pub async fn probe_file(ffprobe: &Path, file: &Path) -> Result<ProbeInfo, String> {
    run_probe(ffprobe, &[file.to_string_lossy().to_string()]).await
}

/// Probe a remote media address. Some servers (for example archive.org's data servers)
/// are slow to answer the first request, so allow 30 s and try twice before giving up.
pub async fn probe_url(ffprobe: &Path, url: &str, referrer: Option<&str>, cookies: Option<&str>) -> Result<ProbeInfo, String> {
    // Follow redirects with XDM's own HTTP client first: some redirecting hosts (for
    // example archive.org → its data servers) stall FFmpeg's own redirect handling.
    let resolved = resolve_redirects(url).await.unwrap_or_else(|| url.to_string());
    let url = resolved.as_str();
    match probe_url_once(ffprobe, url, referrer, cookies).await {
        Ok(i) => Ok(i),
        Err(_) => {
            tokio::time::sleep(std::time::Duration::from_millis(800)).await;
            probe_url_once(ffprobe, url, referrer, cookies).await
        }
    }
}

async fn resolve_redirects(url: &str) -> Option<String> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    let c = CLIENT.get_or_init(|| crate::net::build_client(None));
    let r = c.get(url).header(reqwest::header::RANGE, "bytes=0-0").timeout(std::time::Duration::from_secs(20)).send().await.ok()?;
    Some(r.url().to_string())
}

async fn probe_url_once(ffprobe: &Path, url: &str, referrer: Option<&str>, cookies: Option<&str>) -> Result<ProbeInfo, String> {
    let mut args = vec!["-user_agent".to_string(), crate::net::USER_AGENT.to_string(), "-rw_timeout".into(), "30000000".into()];
    let mut hdr = String::new();
    if let Some(r) = referrer {
        hdr.push_str(&format!("Referer: {r}\r\n"));
    }
    if let Some(c) = cookies {
        hdr.push_str(&format!("Cookie: {c}\r\n"));
    }
    if !hdr.is_empty() {
        args.push("-headers".into());
        args.push(hdr);
    }
    args.push(url.to_string());
    run_probe(ffprobe, &args).await
}

async fn run_probe(ffprobe: &Path, extra: &[String]) -> Result<ProbeInfo, String> {
    let mut cmd = tokio::process::Command::new(ffprobe);
    cmd.args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"]).args(extra).kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(70), cmd.output())
        .await
        .map_err(|_| "Reading the media information took too long.".to_string())?
        .map_err(|e| format!("Couldn't run FFprobe: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("The media couldn't be read: {}", err.lines().last().unwrap_or("unknown error")));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    Ok(parse_probe(&v))
}

// ---------------------------------------------------------------- conversion plan

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Plan {
    pub ext: String,
    pub video: Option<String>,
    pub audio: Option<String>,
    pub video_args: Vec<String>,
    pub audio_args: Vec<String>,
    pub extra: Vec<String>,
    /// "copy" (no quality loss) or "transcode"
    pub mode: String,
    pub description: String,
}

pub const VIDEO_OUTPUTS: [&str; 6] = ["mp4", "mkv", "webm", "mov", "m4v", "avi"];
pub const AUDIO_OUTPUTS: [&str; 7] = ["mp3", "m4a", "aac", "wav", "flac", "opus", "ogg"];

pub fn norm_codec_pub(c: &str) -> String {
    norm_codec(c)
}

fn norm_codec(c: &str) -> String {
    let c = c.to_ascii_lowercase();
    let c = c.split('.').next().unwrap_or("").to_string();
    match c.as_str() {
        "avc1" | "avc3" | "avc" | "h264" => "h264".into(),
        "hvc1" | "hev1" | "hevc" | "h265" => "hevc".into(),
        "av01" | "av1" => "av1".into(),
        "vp09" | "vp9" => "vp9".into(),
        "vp08" | "vp8" => "vp8".into(),
        "mp4a" | "aac" => "aac".into(),
        "mp3" | "mp4a.40.34" => "mp3".into(),
        "opus" => "opus".into(),
        "vorbis" => "vorbis".into(),
        "ac-3" | "ac3" => "ac3".into(),
        "ec-3" | "eac3" => "eac3".into(),
        "flac" => "flac".into(),
        "mp4v" | "mpeg4" => "mpeg4".into(),
        "theora" => "theora".into(),
        other => other.into(),
    }
}

/// Choose stream copy when the target container can hold the source codecs, otherwise
/// a real FFmpeg encode. Never "converts" by renaming an extension.
pub fn plan(ffmpeg: Option<&Path>, vcodec: Option<&str>, acodec: Option<&str>, output: &str, audio_only: bool) -> Result<Plan, String> {
    let v = vcodec.map(norm_codec);
    let a = acodec.map(norm_codec);
    let enc = |n: &str| ffmpeg.map(|f| has_encoder(f, n)).unwrap_or(true);
    let mut p = Plan { ext: output.to_string(), video: None, audio: None, video_args: vec![], audio_args: vec![], extra: vec![], mode: "copy".into(), description: String::new() };
    let copy = || vec!["copy".to_string()];
    if audio_only {
        let Some(a) = a.clone() else { return Err("This source has no audio track, so an audio file can't be made from it.".into()) };
        let out = if output == "original" {
            match a.as_str() {
                "aac" => "m4a",
                "mp3" => "mp3",
                "opus" => "opus",
                "vorbis" => "ogg",
                "flac" => "flac",
                _ => "mka",
            }
        } else {
            output
        };
        p.ext = out.into();
        let (args, target): (Vec<String>, &str) = match out {
            "mp3" if a == "mp3" => (copy(), "mp3"),
            "mp3" => {
                if !enc("libmp3lame") {
                    return Err("This FFmpeg can't make MP3 files (the MP3 encoder is missing).".into());
                }
                (vec!["libmp3lame".into(), "-q:a".into(), "2".into()], "mp3")
            }
            "m4a" | "aac" if a == "aac" => (copy(), "aac"),
            "m4a" | "aac" => (vec!["aac".into(), "-b:a".into(), "192k".into()], "aac"),
            "wav" => (vec!["pcm_s16le".into()], "pcm_s16le"),
            "flac" if a == "flac" => (copy(), "flac"),
            "flac" => (vec!["flac".into()], "flac"),
            "opus" if a == "opus" => (copy(), "opus"),
            "opus" => {
                if !enc("libopus") {
                    return Err("This FFmpeg can't make Opus files (the Opus encoder is missing).".into());
                }
                (vec!["libopus".into(), "-b:a".into(), "128k".into()], "opus")
            }
            "ogg" if a == "vorbis" || a == "opus" => (copy(), a.as_str()),
            "ogg" => {
                if !enc("libvorbis") {
                    return Err("This FFmpeg can't make OGG Vorbis files (the Vorbis encoder is missing).".into());
                }
                (vec!["libvorbis".into(), "-q:a".into(), "5".into()], "vorbis")
            }
            "mka" => (copy(), a.as_str()),
            other => return Err(format!("{} isn't a supported audio format.", other.to_uppercase())),
        };
        if args[0] != "copy" {
            p.mode = "transcode".into();
        }
        p.audio = Some(target.into());
        p.audio_args = args;
        p.description = if p.mode == "copy" { format!("Audio copied into {} without re-encoding", p.ext.to_uppercase()) } else { format!("Audio converted from {} to {}", a.to_uppercase(), target.to_uppercase()) };
        return Ok(p);
    }
    let Some(vc) = v.clone() else { return Err("This source has no video track. Choose an audio format instead.".into()) };
    let out = if output == "original" {
        match (vc.as_str(), a.as_deref()) {
            ("h264" | "hevc", None | Some("aac") | Some("mp3") | Some("ac3")) => "mp4",
            ("vp8" | "vp9" | "av1", None | Some("opus") | Some("vorbis")) => "webm",
            _ => "mkv",
        }
    } else {
        output
    };
    p.ext = out.into();
    let h264 = || -> Vec<String> {
        if enc("libx264") {
            vec!["libx264".into(), "-preset".into(), "veryfast".into(), "-crf".into(), "20".into(), "-pix_fmt".into(), "yuv420p".into()]
        } else if enc("h264_videotoolbox") {
            vec!["h264_videotoolbox".into(), "-b:v".into(), "6M".into()]
        } else {
            vec!["mpeg4".into(), "-q:v".into(), "3".into()]
        }
    };
    let aac = || vec!["aac".to_string(), "-b:a".into(), "192k".into()];
    let (vargs, vtarget, aargs, atarget): (Vec<String>, String, Vec<String>, Option<String>) = match out {
        "mp4" | "m4v" | "mov" => {
            let (va, vt) = if matches!(vc.as_str(), "h264" | "hevc") || (out == "mp4" && vc == "av1") || (out == "mov" && vc == "mpeg4") {
                let mut c = copy();
                if vc == "hevc" {
                    c.extend(["-tag:v".to_string(), "hvc1".to_string()]);
                }
                (c, vc.clone())
            } else {
                (h264(), "h264".to_string())
            };
            let (aa, at) = match a.as_deref() {
                None => (vec![], None),
                Some(x @ ("aac" | "mp3" | "ac3" | "alac")) => (copy(), Some(x.to_string())),
                Some(_) => (aac(), Some("aac".into())),
            };
            p.extra = vec!["-movflags".into(), "+faststart".into()];
            (va, vt, aa, at)
        }
        "mkv" => (copy(), vc.clone(), if a.is_some() { copy() } else { vec![] }, a.clone()),
        "webm" => {
            let (va, vt) = if matches!(vc.as_str(), "vp8" | "vp9" | "av1") {
                (copy(), vc.clone())
            } else {
                if !enc("libvpx-vp9") {
                    return Err("This FFmpeg can't make WebM video (the VP9 encoder is missing).".into());
                }
                (vec!["libvpx-vp9".into(), "-crf".into(), "32".into(), "-b:v".into(), "0".into(), "-row-mt".into(), "1".into(), "-deadline".into(), "realtime".into(), "-cpu-used".into(), "8".into()], "vp9".into())
            };
            let (aa, at) = match a.as_deref() {
                None => (vec![], None),
                Some(x @ ("opus" | "vorbis")) => (copy(), Some(x.to_string())),
                Some(_) => {
                    if !enc("libopus") {
                        return Err("This FFmpeg can't make WebM audio (the Opus encoder is missing).".into());
                    }
                    (vec!["libopus".into(), "-b:a".into(), "128k".into()], Some("opus".into()))
                }
            };
            (va, vt, aa, at)
        }
        "avi" => {
            let (va, vt) = if matches!(vc.as_str(), "mpeg4" | "h264" | "mjpeg") { (copy(), vc.clone()) } else { (vec!["mpeg4".into(), "-q:v".into(), "3".into()], "mpeg4".into()) };
            let (aa, at) = match a.as_deref() {
                None => (vec![], None),
                Some(x @ ("mp3" | "ac3")) => (copy(), Some(x.to_string())),
                Some(_) => {
                    if !enc("libmp3lame") {
                        return Err("This FFmpeg can't make AVI audio (the MP3 encoder is missing).".into());
                    }
                    (vec!["libmp3lame".into(), "-q:a".into(), "3".into()], Some("mp3".into()))
                }
            };
            (va, vt, aa, at)
        }
        other => return Err(format!("{} isn't a supported video format.", other.to_uppercase())),
    };
    if vargs.first().map(|s| s != "copy").unwrap_or(false) || aargs.first().map(|s| s != "copy").unwrap_or(false) {
        p.mode = "transcode".into();
    }
    p.video = Some(vtarget.clone());
    p.audio = atarget.clone();
    p.video_args = vargs;
    p.audio_args = aargs;
    p.description = if p.mode == "copy" {
        format!("Streams copied into {} without re-encoding", p.ext.to_uppercase())
    } else {
        format!("Converted with FFmpeg to {} ({}{})", p.ext.to_uppercase(), vtarget.to_uppercase(), atarget.map(|a| format!(" + {}", a.to_uppercase())).unwrap_or_default())
    };
    Ok(p)
}

pub fn temp_files(d: &Download) -> Vec<PathBuf> {
    let dir = PathBuf::from(&d.save_dir);
    let mut v = vec![d.temp_path()];
    for i in 0..4 {
        v.push(dir.join(format!(".{}.{i}.dpstream", d.file_name)));
    }
    v.push(dir.join(format!(".{}.dpmedia", d.file_name)));
    for ext in VIDEO_OUTPUTS.iter().chain(AUDIO_OUTPUTS.iter()).chain(["mka"].iter()) {
        v.push(dir.join(format!(".{}.dpmedia.{ext}", d.file_name)));
    }
    v.extend(crate::ytdlp::temp_files(&dir, d.id));
    v
}

impl Core {
    pub async fn run_media(self: &Arc<Self>, id: i64, live: Arc<Live>) -> Result<(), RunError> {
        let d = self.get(id).ok_or_else(|| RunError::Failed("Download not found".into()))?;
        let mut job: MediaJob = d.media.clone().and_then(|m| serde_json::from_value(m).ok()).ok_or_else(|| RunError::Failed("The media details for this download are missing. Add the link again.".into()))?;
        let settings = self.settings();
        let ffmpeg = ffmpeg_path(&settings);
        let ffprobe = ffprobe_path(&settings);
        let secrets = self.secrets_for(id);
        let mode = d.net_mode.clone().unwrap_or(settings.network_mode.clone());
        let (paths, note) = self.net.paths_for_mode(&mode, !self.mobile_limit_reached()).map_err(RunError::Failed)?;
        if let Some(n) = note {
            live.set_note(n);
        }
        std::fs::create_dir_all(&d.save_dir).map_err(|e| format!("Couldn't create the folder: {e}"))?;
        let dir = PathBuf::from(&d.save_dir);

        // 1) Download plain-file streams with the segmented engine.
        let mut local_inputs: Vec<(String, Option<String>)> = vec![];
        let total_known: u64 = job.inputs.iter().filter(|i| i.protocol == "file").filter_map(|i| i.size).sum();
        let mut done_before: u64 = 0;
        let only_file_copy = job.inputs.len() == 1 && job.inputs[0].protocol == "file" && job.output == "original";
        // HLS and DASH inputs are read over the network by FFmpeg itself.
        let remote_stream = job.inputs.iter().any(|i| matches!(i.protocol.as_str(), "hls" | "dash"));
        let mut fetched: Option<PathBuf> = None;
        for (i, inp) in job.inputs.iter().enumerate() {
            if inp.protocol == "ytdlp" {
                // The yt-dlp engine downloads (and joins) the chosen format into a hidden
                // temporary file; the steps below turn it into the requested file.
                if ffmpeg.is_none() {
                    return Err(RunError::Failed("FFmpeg isn't installed, so this video or audio can't be processed. Install FFmpeg (or set its location in Settings) and resume.".into()));
                }
                self.set_stage(id, "Downloading", None);
                let source_ip = if mode == "automatic" { None } else { self.net.interfaces(false).into_iter().find(|n| n.name == paths[0].iface).and_then(|n| n.ipv4.first().cloned()) };
                let net = crate::ytdlp::NetChoice { iface: &paths[0].iface, kind: &paths[0].kind, source_ip };
                let file = crate::ytdlp::fetch(self, &d, &live, inp, &secrets, net).await?;
                local_inputs.push((file.to_string_lossy().to_string(), None));
                fetched = Some(file);
                continue;
            }
            if inp.protocol != "file" {
                local_inputs.push((inp.url.clone(), inp.map.clone()));
                continue;
            }
            self.set_stage(id, if job.inputs.len() > 1 { if inp.role == "audio" { "Downloading audio" } else { "Downloading video" } } else { "Downloading" }, None);
            let p = engine::probe(&paths[0].client, &inp.url, d.referrer.as_deref(), d.user_agent.as_deref(), &secrets).await.map_err(RunError::Failed)?;
            if p.mime.as_deref().map(|m| m.contains("html")).unwrap_or(false) {
                return Err(RunError::Failed("The media address returned a web page instead of a video or audio stream, so nothing was saved.".into()));
            }
            let tmp = if only_file_copy { d.temp_path() } else { dir.join(format!(".{}.{i}.dpstream", d.file_name)) };
            self.update(id, |x| {
                x.size = Some(total_known.max(p.size.unwrap_or(0)));
                x.resumable = p.ranges;
            });
            let resume = if i == 0 { d.segments.clone() } else { vec![] };
            live.downloaded.store(done_before, Ordering::Relaxed);
            let sub_live = live.clone();
            self.transfer(id, &sub_live, &p.final_url, &tmp, &p, self.connections_for(&p.final_url, d.connections), paths.clone(), d.referrer.clone(), d.user_agent.clone(), secrets.clone(), resume).await?;
            done_before += p.size.unwrap_or(0);
            live.downloaded.store(done_before, Ordering::Relaxed);
            local_inputs.push((tmp.to_string_lossy().to_string(), inp.map.clone()));
        }

        // Nothing to convert: verify the file like any other download.
        if only_file_copy {
            self.finish_file(id, &d.temp_path()).await?;
            return Ok(());
        }

        let Some(ffmpeg) = ffmpeg else {
            return Err(RunError::Failed("FFmpeg isn't installed, so this video or audio can't be processed. Install FFmpeg (or set its location in Settings) and resume.".into()));
        };
        // What yt-dlp delivered decides the plan, not what was expected before the download
        // (a fallback format, or a playlist entry whose formats weren't known in advance).
        if let Some(file) = &fetched {
            let fp = ffprobe.as_ref().ok_or_else(|| RunError::Failed("FFprobe isn't installed, so the downloaded media can't be checked. Install FFmpeg (it includes FFprobe) and resume.".into()))?;
            let info = probe_file(fp, file).await.map_err(RunError::Failed)?;
            job.vcodec = info.video().map(|s| s.codec_name.clone());
            job.acodec = info.audio().map(|s| s.codec_name.clone());
            if info.duration.is_some() {
                job.duration = info.duration;
            }
            if job.vcodec.is_none() && job.acodec.is_none() {
                return Err(RunError::Failed("The downloaded file has no playable video or audio, so it was discarded.".into()));
            }
            if job.vcodec.is_none() && !job.audio_only {
                // The link turned out to be sound only: keep it as an audio file.
                job.audio_only = true;
                if VIDEO_OUTPUTS.contains(&job.output.as_str()) {
                    job.output = "original".into();
                }
            }
        }
        // 2) Process with FFmpeg.
        let plan = plan(Some(&ffmpeg), job.vcodec.as_deref(), job.acodec.as_deref(), &job.output, job.audio_only).map_err(RunError::Failed)?;
        let final_name = util::sanitize_file_name(&util::with_extension(&d.file_name, &plan.ext));
        let tmp_out = dir.join(format!(".{}.dpmedia.{}", d.file_name, plan.ext));
        self.update(id, |x| {
            x.status = "processing".into();
        });
        self.set_stage(id, if remote_stream { "Downloading stream" } else if plan.mode == "copy" { if fetched.is_some() { "Finishing" } else { "Merging" } } else { "Converting" }, Some(0.0));
        let mut args: Vec<String> = vec!["-hide_banner".into(), "-nostdin".into(), "-y".into(), "-loglevel".into(), "error".into()];
        for (src, _) in &local_inputs {
            if src.starts_with("http://") || src.starts_with("https://") {
                args.extend(["-user_agent".into(), d.user_agent.clone().unwrap_or_else(|| crate::net::USER_AGENT.into())]);
                let mut hdr = String::new();
                if let Some(r) = &d.referrer {
                    hdr.push_str(&format!("Referer: {r}\r\n"));
                }
                if let Some(c) = &secrets.cookies {
                    hdr.push_str(&format!("Cookie: {c}\r\n"));
                }
                if !hdr.is_empty() {
                    args.extend(["-headers".into(), hdr]);
                }
                args.extend(["-reconnect".into(), "1".into(), "-reconnect_streamed".into(), "1".into(), "-reconnect_delay_max".into(), "10".into()]);
            }
            args.extend(["-i".into(), src.clone()]);
        }
        // Stream mapping: first video from the video input, first audio from the audio input.
        let vin = job.inputs.iter().position(|i| i.role != "audio");
        let ain = job.inputs.iter().position(|i| i.role == "audio").or(vin);
        if !job.audio_only {
            if let Some(vi) = vin {
                let sel = job.inputs[vi].map.clone().map(|m| format!("{vi}:{m}")).unwrap_or(format!("{vi}:v:0"));
                args.extend(["-map".into(), sel]);
            }
        }
        if plan.audio.is_some() {
            if let Some(ai) = ain {
                let sel = match (&job.inputs[ai].map, job.inputs[ai].role.as_str()) {
                    (Some(m), "audio") => format!("{ai}:{m}"),
                    _ => format!("{ai}:a:0?"),
                };
                args.extend(["-map".into(), sel]);
            }
        }
        if !plan.video_args.is_empty() {
            args.push("-c:v".into());
            args.extend(plan.video_args.clone());
        }
        if plan.audio.is_some() {
            args.push("-c:a".into());
            args.extend(plan.audio_args.clone());
        } else {
            args.push("-an".into());
        }
        if job.audio_only {
            args.push("-vn".into());
        }
        args.push("-sn".into());
        args.extend(plan.extra.clone());
        if let Some(t) = &job.title {
            args.extend(["-metadata".into(), format!("title={t}")]);
        }
        args.extend(["-progress".into(), "pipe:1".into(), "-nostats".into()]);
        args.push(tmp_out.to_string_lossy().to_string());

        let mut child = tokio::process::Command::new(&ffmpeg)
            .args(&args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Couldn't start FFmpeg: {e}"))?;
        let stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let err_task = tokio::spawn(async move {
            let mut s = String::new();
            let _ = tokio::io::AsyncReadExt::read_to_string(&mut stderr, &mut s).await;
            s
        });
        let mut lines = tokio::io::BufReader::new(stdout).lines();
        let dur = job.duration.unwrap_or(0.0);
        loop {
            tokio::select! {
                l = lines.next_line() => {
                    match l {
                        Ok(Some(line)) => {
                            if let Some(v) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms=")) {
                                if let Ok(us) = v.trim().parse::<f64>() {
                                    if dur > 0.0 {
                                        let frac = (us / 1_000_000.0 / dur).clamp(0.0, 0.99);
                                        self.set_stage(id, self.get(id).and_then(|x| x.stage).as_deref().unwrap_or("Processing"), Some(frac));
                                    }
                                }
                            } else if let Some(v) = line.strip_prefix("total_size=") {
                                if let Ok(b) = v.trim().parse::<u64>() {
                                    if remote_stream {
                                        let prev = live.downloaded.swap(done_before + b, Ordering::Relaxed);
                                        let delta = (done_before + b).saturating_sub(prev);
                                        if delta > 0 {
                                            live.add_iface_bytes(&paths[0].iface, &paths[0].kind, delta);
                                            self.net.add_bytes(&paths[0].iface, delta);
                                        }
                                    }
                                }
                            }
                        }
                        _ => break,
                    }
                }
                _ = live.cancel.cancelled() => {
                    let _ = child.kill().await;
                    let _ = std::fs::remove_file(&tmp_out);
                    return Err(RunError::Stopped);
                }
            }
        }
        let status = child.wait().await.map_err(|e| e.to_string())?;
        let errtext = err_task.await.unwrap_or_default();
        if !status.success() {
            let _ = std::fs::remove_file(&tmp_out);
            let last = errtext.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("unknown error");
            return Err(RunError::Failed(format!("FFmpeg processing failed: {last}")));
        }

        // 3) Verify the output really has what was asked for.
        self.update(id, |x| x.status = "verifying".into());
        self.set_stage(id, "Verifying media", None);
        if let Some(fp) = &ffprobe {
            let info = probe_file(fp, &tmp_out).await.map_err(RunError::Failed)?;
            if !job.audio_only && info.video().is_none() {
                let _ = std::fs::remove_file(&tmp_out);
                return Err(RunError::Failed("The processed file has no video track, so it was discarded.".into()));
            }
            if plan.audio.is_some() && info.audio().is_none() {
                let _ = std::fs::remove_file(&tmp_out);
                return Err(RunError::Failed("The processed file is missing its audio track, so it was discarded.".into()));
            }
            if info.duration.unwrap_or(0.0) <= 0.0 {
                let _ = std::fs::remove_file(&tmp_out);
                return Err(RunError::Failed("The processed file has no playable length, so it was discarded.".into()));
            }
            if dur > 5.0 {
                let got = info.duration.unwrap_or(0.0);
                if got < dur * 0.9 {
                    let _ = std::fs::remove_file(&tmp_out);
                    return Err(RunError::Failed(format!("The processed file is shorter than the source ({got:.0}s of {dur:.0}s), so it was discarded. Resume to try again.")));
                }
            }
        }
        let t = tmp_out.clone();
        let sha = tokio::task::spawn_blocking(move || engine::sha256_file(&t)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let final_path = util::unique_path(&dir, &final_name);
        if !util::is_within(&dir, &final_path) {
            return Err(RunError::Failed("Refused an unsafe file location.".into()));
        }
        std::fs::rename(&tmp_out, &final_path).map_err(|e| format!("Couldn't move the file into place: {e}"))?;
        for (src, _) in &local_inputs {
            if !src.starts_with("http") {
                let _ = std::fs::remove_file(src);
            }
        }
        if fetched.is_some() {
            crate::ytdlp::remove_leftovers(&dir, id);
        }
        let size = std::fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
        let fname = final_path.file_name().unwrap().to_string_lossy().to_string();
        self.update(id, |x| {
            x.file_name = fname.clone();
            x.category = util::category_for(&fname, None).to_string();
            x.sha256 = Some(sha.clone());
            x.verification = if ffprobe.is_some() { "media_ok".into() } else { "verified".into() };
            x.size = Some(size);
            x.downloaded = size;
            x.mime = None;
            x.note = Some(plan.description.clone());
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_when_compatible() {
        let p = plan(None, Some("avc1.64001f"), Some("mp4a.40.2"), "mp4", false).unwrap();
        assert_eq!(p.mode, "copy");
        let p = plan(None, Some("h264"), Some("aac"), "mkv", false).unwrap();
        assert_eq!(p.mode, "copy");
    }
    #[test]
    fn transcode_when_needed() {
        let p = plan(None, Some("vp9"), Some("opus"), "mp4", false).unwrap();
        assert_eq!(p.mode, "transcode");
        assert_eq!(p.video.as_deref(), Some("h264"));
        assert_eq!(p.audio.as_deref(), Some("aac"));
        let p = plan(None, Some("h264"), Some("aac"), "webm", false).unwrap();
        assert_eq!(p.video.as_deref(), Some("vp9"));
    }
    #[test]
    fn audio_targets() {
        assert_eq!(plan(None, None, Some("aac"), "m4a", true).unwrap().mode, "copy");
        assert_eq!(plan(None, None, Some("aac"), "mp3", true).unwrap().mode, "transcode");
        assert_eq!(plan(None, Some("h264"), Some("opus"), "original", true).unwrap().ext, "opus");
        assert!(plan(None, Some("h264"), None, "mp3", true).is_err());
    }
}
