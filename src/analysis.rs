//! Intelligent link analysis: decide what a URL really is before downloading it, and
//! offer only formats that exist or can genuinely be produced.
//!
//! Adapters (each independent, see `ADAPTERS`):
//! - direct: a file served directly (type from headers + signature, never the URL alone)
//! - html5: web pages that publish media openly (HTML5 <video>/<audio>, Open Graph, JSON-LD)
//! - hls: HLS playlists (.m3u8) — variants and alternate audio; DRM is refused
//! - dash: DASH manifests (.mpd) — representations; DRM and live streams are refused
//! - archive_org: Internet Archive items via its official metadata API
//! - wikimedia: Wikimedia Commons files via the official MediaWiki API
//! Providers without an authorised download method are reported honestly.

use crate::core::Core;
use crate::engine;
use crate::media::{self, MediaInput, ProbeInfo, AUDIO_OUTPUTS, VIDEO_OUTPUTS};
use crate::model::Secrets;
use crate::util;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Serialize, Clone, Debug)]
pub struct Step {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct OutputChoice {
    pub ext: String,
    pub mode: String,
    pub description: String,
    pub available: bool,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Variant {
    pub id: String,
    pub label: String,
    /// av | video | audio
    pub kind: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub bitrate: Option<u64>,
    /// Exact size in bytes when the server or API states it. Never estimated.
    pub size: Option<u64>,
    pub container: Option<String>,
    pub inputs: Vec<MediaInput>,
    pub separate_audio: bool,
    pub video_outputs: Vec<OutputChoice>,
    pub audio_outputs: Vec<OutputChoice>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct MediaInfo {
    pub title: Option<String>,
    pub thumbnail: Option<String>,
    pub duration: Option<f64>,
    pub adapter: String,
    pub provider: String,
    pub variants: Vec<Variant>,
    pub has_separate_audio: bool,
    pub has_combined: bool,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct FileInfo {
    pub file_name: String,
    pub size: Option<u64>,
    pub mime: Option<String>,
    pub category: String,
    pub resumable: bool,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Analysis {
    pub id: String,
    pub input_url: String,
    pub final_url: Option<String>,
    /// file | media | page | unsupported | error
    pub kind: String,
    pub steps: Vec<Step>,
    pub message: Option<String>,
    pub file: Option<FileInfo>,
    pub media: Option<MediaInfo>,
    pub page_title: Option<String>,
    /// A magnet link or .torrent file, handed to the torrent engine.
    pub torrent: Option<TorrentRef>,
    /// What an official API says about a link from a service XDM can't download from.
    pub provider: Option<ProviderInfo>,
    /// A playlist or channel read by the yt-dlp engine (kind = "playlist").
    pub playlist: Option<crate::ytdlp::PlaylistInfo>,
    /// True when installing the yt-dlp engine would let XDM read this link.
    pub needs_ytdlp: bool,
    #[serde(skip)]
    pub referrer: Option<String>,
    #[serde(skip)]
    pub cookies: Option<String>,
    #[serde(skip)]
    pub user_agent: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct TorrentRef {
    /// magnet URI or http(s) address of a .torrent file
    pub source: String,
    pub name: Option<String>,
    pub info_hash: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct ProviderInfo {
    pub name: String,
    pub title: Option<String>,
    pub author: Option<String>,
    pub thumbnail: Option<String>,
    /// Official ways to get the media, as (label, address).
    pub official_options: Vec<(String, String)>,
}

/// Read a magnet URI's info hash and display name.
pub fn parse_magnet(m: &str) -> Option<TorrentRef> {
    let u = url::Url::parse(m.trim()).ok()?;
    if u.scheme() != "magnet" {
        return None;
    }
    let mut r = TorrentRef { source: m.trim().to_string(), ..Default::default() };
    for (k, v) in u.query_pairs() {
        match k.as_ref() {
            "xt" => {
                let v = v.to_ascii_lowercase();
                if let Some(h) = v.strip_prefix("urn:btih:").or_else(|| v.strip_prefix("urn:btmh:")) {
                    r.info_hash = Some(h.to_string());
                }
            }
            "dn" => r.name = Some(v.to_string()),
            _ => {}
        }
    }
    r.info_hash.as_ref()?;
    Some(r)
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct AnalyzeRequest {
    pub url: String,
    pub referrer: Option<String>,
    pub cookies: Option<String>,
    pub user_agent: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct AdapterInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
}

pub const ADAPTERS: &[AdapterInfo] = &[
    AdapterInfo { id: "direct", name: "Direct files", description: "Any file a server sends directly. The real type is checked from the server's headers and the file's own signature." },
    AdapterInfo { id: "html5", name: "Web pages with open media", description: "Pages that publish their video or audio openly (HTML5 video/audio, Open Graph and schema.org tags)." },
    AdapterInfo { id: "hls", name: "HLS streams (.m3u8)", description: "Unprotected HLS playlists: every quality level and separate audio tracks. DRM-protected and live streams are refused." },
    AdapterInfo { id: "dash", name: "DASH streams (.mpd)", description: "Unprotected DASH manifests: video and audio representations, merged with FFmpeg. DRM and live streams are refused." },
    AdapterInfo { id: "archive_org", name: "Internet Archive", description: "archive.org items through the official metadata API (public-domain and openly licensed media)." },
    AdapterInfo { id: "wikimedia", name: "Wikimedia Commons", description: "Commons media files and their official transcodes through the MediaWiki API." },
    AdapterInfo { id: "ytdlp", name: "Video and music sites (yt-dlp engine)", description: "YouTube, Vimeo, TikTok, Instagram, X, Facebook, Twitch, SoundCloud, Bilibili, Reddit and the other sites the open-source yt-dlp project supports: single videos, playlists and channels, with your browser's sign-in when a site needs it. Needs the yt-dlp engine (installed from this page). DRM-protected and live streams are refused." },
];

/// How XDM treats a well-known media service.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ProviderKind {
    /// Streams are encrypted with DRM. Always refused.
    Drm,
    /// Media is served through the site's own player. Read with the yt-dlp engine.
    Engine,
}

/// Well-known media services whose pages don't publish plain media files.
fn known_provider(host: &str) -> Option<(&'static str, ProviderKind)> {
    use ProviderKind::{Drm, Engine};
    let h = host.trim_start_matches("www.").trim_start_matches("m.");
    let table: &[(&str, &str, ProviderKind)] = &[
        ("youtube.com", "YouTube", Engine),
        ("youtu.be", "YouTube", Engine),
        ("youtube-nocookie.com", "YouTube", Engine),
        ("vimeo.com", "Vimeo", Engine),
        ("tiktok.com", "TikTok", Engine),
        ("instagram.com", "Instagram", Engine),
        ("facebook.com", "Facebook", Engine),
        ("fb.watch", "Facebook", Engine),
        ("twitter.com", "X (Twitter)", Engine),
        ("x.com", "X (Twitter)", Engine),
        ("twitch.tv", "Twitch", Engine),
        ("dailymotion.com", "Dailymotion", Engine),
        ("soundcloud.com", "SoundCloud", Engine),
        ("reddit.com", "Reddit", Engine),
        ("bilibili.com", "Bilibili", Engine),
        ("b23.tv", "Bilibili", Engine),
        ("pinterest.com", "Pinterest", Engine),
        ("threads.net", "Threads", Engine),
        ("bsky.app", "Bluesky", Engine),
        ("rumble.com", "Rumble", Engine),
        ("odysee.com", "Odysee", Engine),
        ("kick.com", "Kick", Engine),
        ("bandcamp.com", "Bandcamp", Engine),
        ("mixcloud.com", "Mixcloud", Engine),
        ("ted.com", "TED", Engine),
        ("vk.com", "VK", Engine),
        ("ok.ru", "OK", Engine),
        ("udemy.com", "Udemy", Engine),
        ("netflix.com", "Netflix", Drm),
        ("primevideo.com", "Prime Video", Drm),
        ("disneyplus.com", "Disney+", Drm),
        ("hulu.com", "Hulu", Drm),
        ("max.com", "Max", Drm),
        ("hbomax.com", "Max", Drm),
        ("spotify.com", "Spotify", Drm),
        ("tv.apple.com", "Apple TV", Drm),
        ("music.apple.com", "Apple Music", Drm),
        ("peacocktv.com", "Peacock", Drm),
        ("paramountplus.com", "Paramount+", Drm),
        ("crunchyroll.com", "Crunchyroll", Drm),
    ];
    table.iter().find(|(d, _, _)| h == *d || h.ends_with(&format!(".{d}"))).map(|(_, n, k)| (*n, *k))
}

/// Public, documented metadata for links XDM can't read yet (no yt-dlp engine installed).
/// YouTube and Vimeo publish oEmbed endpoints for exactly this (title, author, thumbnail).
async fn provider_details(client: &reqwest::Client, name: &str, url: &str) -> ProviderInfo {
    let mut info = ProviderInfo { name: name.to_string(), ..Default::default() };
    let oembed = match name {
        "YouTube" => Some(format!("https://www.youtube.com/oembed?format=json&url={}", percent_encoding::utf8_percent_encode(url, percent_encoding::NON_ALPHANUMERIC))),
        "Vimeo" => Some(format!("https://vimeo.com/api/oembed.json?url={}", percent_encoding::utf8_percent_encode(url, percent_encoding::NON_ALPHANUMERIC))),
        _ => None,
    };
    if let Some(o) = oembed {
        if let Ok(r) = client.get(&o).timeout(std::time::Duration::from_secs(10)).send().await {
            if let Ok(v) = r.json::<serde_json::Value>().await {
                info.title = v["title"].as_str().map(String::from);
                info.author = v["author_name"].as_str().map(String::from);
                info.thumbnail = v["thumbnail_url"].as_str().map(String::from);
            }
        }
    }
    info
}

fn drm_message(name: &str) -> String {
    format!("{name} protects its streams with DRM (encrypted video that only {name}'s own apps may play). XDM doesn't bypass copy protection, so this can't be downloaded. Use {name}'s own offline feature instead.")
}

fn engine_missing_message(name: &str) -> String {
    format!("{name} serves its media through its own player rather than as plain files. XDM reads it with the yt-dlp engine, which isn't installed yet. Install it below (one click; the download is checked against yt-dlp's published checksum), then analyse the link again.")
}

struct Ctx {
    client: reqwest::Client,
    secrets: Secrets,
    referrer: Option<String>,
    ua: Option<String>,
    ffprobe: Option<std::path::PathBuf>,
    ffmpeg: Option<std::path::PathBuf>,
}

impl Ctx {
    fn get(&self, url: &str) -> reqwest::RequestBuilder {
        engine::apply_headers(self.client.get(url), self.referrer.as_deref(), self.ua.as_deref(), &self.secrets)
    }
    async fn text(&self, url: &str, limit: usize) -> Result<(String, String), String> {
        use futures_util::StreamExt;
        let resp = self.get(url).send().await.map_err(|e| engine::friendly_reqwest_error(&e))?;
        if !resp.status().is_success() {
            return Err(engine::friendly_status(resp.status().as_u16()));
        }
        let final_url = resp.url().to_string();
        let mut body = Vec::new();
        let mut s = resp.bytes_stream();
        while let Some(c) = s.next().await {
            let c = c.map_err(|e| engine::friendly_reqwest_error(&e))?;
            body.extend_from_slice(&c);
            if body.len() > limit {
                break;
            }
        }
        Ok((final_url, String::from_utf8_lossy(&body).to_string()))
    }
}

fn step(a: &mut Analysis, name: &str, ok: bool, detail: impl Into<String>) {
    a.steps.push(Step { name: name.into(), ok, detail: detail.into() });
}

pub(crate) fn outputs_for(ffmpeg: Option<&std::path::Path>, vcodec: Option<&str>, acodec: Option<&str>) -> (Vec<OutputChoice>, Vec<OutputChoice>) {
    let mut vo = vec![];
    if vcodec.is_some() {
        for ext in std::iter::once("original").chain(VIDEO_OUTPUTS.iter().copied()) {
            match media::plan(ffmpeg, vcodec, acodec, ext, false) {
                Ok(p) => vo.push(OutputChoice { ext: if ext == "original" { format!("original:{}", p.ext) } else { ext.into() }, mode: p.mode, description: p.description, available: true }),
                Err(e) => vo.push(OutputChoice { ext: ext.into(), mode: "unavailable".into(), description: e, available: false }),
            }
        }
    }
    let mut ao = vec![];
    if acodec.is_some() {
        for ext in std::iter::once("original").chain(AUDIO_OUTPUTS.iter().copied()) {
            match media::plan(ffmpeg, vcodec, acodec, ext, true) {
                Ok(p) => ao.push(OutputChoice { ext: if ext == "original" { format!("original:{}", p.ext) } else { ext.into() }, mode: p.mode, description: p.description, available: true }),
                Err(e) => ao.push(OutputChoice { ext: ext.into(), mode: "unavailable".into(), description: e, available: false }),
            }
        }
    }
    if ffmpeg.is_none() {
        for o in vo.iter_mut().chain(ao.iter_mut()) {
            if o.mode != "copy" || !o.ext.starts_with("original") {
                o.available = false;
                o.description = "Needs FFmpeg, which isn't installed.".into();
            }
        }
    }
    (vo, ao)
}

fn finalize_variant(ctx: &Ctx, mut v: Variant) -> Variant {
    let (vo, ao) = outputs_for(ctx.ffmpeg.as_deref(), v.vcodec.as_deref(), v.acodec.as_deref());
    v.video_outputs = if v.kind == "audio" { vec![] } else { vo };
    v.audio_outputs = ao;
    if v.label.is_empty() {
        v.label = match (v.kind.as_str(), v.height) {
            ("audio", _) => format!("Audio{}", v.acodec.as_ref().map(|c| format!(" · {}", c.to_uppercase())).unwrap_or_default()),
            (_, Some(h)) => format!("{h}p"),
            _ => "Original quality".into(),
        };
    }
    v
}

fn variant_from_probe(id: &str, url: &str, protocol: &str, info: &ProbeInfo, size: Option<u64>, container: Option<String>) -> Variant {
    let vs = info.video();
    let au = info.audio();
    Variant {
        id: id.into(),
        label: String::new(),
        kind: if vs.is_some() { if au.is_some() { "av".into() } else { "video".into() } } else { "audio".into() },
        width: vs.and_then(|s| s.width),
        height: vs.and_then(|s| s.height),
        vcodec: vs.map(|s| s.codec_name.clone()),
        acodec: au.map(|s| s.codec_name.clone()),
        bitrate: info.bit_rate,
        size,
        container,
        inputs: vec![MediaInput { url: url.into(), protocol: protocol.into(), role: if vs.is_some() { "av".into() } else { "audio".into() }, size, map: None, format: None }],
        separate_audio: false,
        ..Default::default()
    }
}

fn resolve(base: &str, rel: &str) -> Option<String> {
    let rel = html_escape::decode_html_entities(rel.trim()).to_string();
    if rel.starts_with("blob:") || rel.starts_with("data:") || rel.is_empty() {
        return None;
    }
    let u = url::Url::parse(base).ok()?.join(&rel).ok()?;
    matches!(u.scheme(), "http" | "https").then(|| u.to_string())
}

fn parse_iso_duration(s: &str) -> Option<f64> {
    let re = Regex::new(r"^P(?:(\d+)D)?(?:T(?:(\d+)H)?(?:(\d+)M)?(?:([\d.]+)S)?)?$").ok()?;
    let c = re.captures(s.trim())?;
    let g = |i| c.get(i).and_then(|m| m.as_str().parse::<f64>().ok()).unwrap_or(0.0);
    let total = g(1) * 86400.0 + g(2) * 3600.0 + g(3) * 60.0 + g(4);
    (total > 0.0).then_some(total)
}

// ---------------------------------------------------------------- HLS

fn hls_attr(line: &str, key: &str) -> Option<String> {
    let re = Regex::new(&format!(r#"(?:^|,|:){key}=("([^"]*)"|[^,]*)"#)).ok()?;
    let c = re.captures(line)?;
    Some(c.get(2).or(c.get(1))?.as_str().trim_matches('"').to_string())
}

fn hls_codecs(codecs: &str) -> (Option<String>, Option<String>) {
    let mut v = None;
    let mut a = None;
    for c in codecs.split(',') {
        let c = c.trim().to_ascii_lowercase();
        let p = c.split('.').next().unwrap_or("");
        match p {
            "avc1" | "avc3" => v = Some("h264".into()),
            "hvc1" | "hev1" => v = Some("hevc".into()),
            "av01" => v = Some("av1".into()),
            "vp09" => v = Some("vp9".into()),
            "mp4a" => a = Some(if c == "mp4a.40.34" || c == "mp4a.6b" { "mp3".into() } else { "aac".into() }),
            "ac-3" => a = Some("ac3".into()),
            "ec-3" => a = Some("eac3".into()),
            "opus" => a = Some("opus".into()),
            "flac" | "fLaC" => a = Some("flac".into()),
            _ => {}
        }
    }
    (v, a)
}

fn hls_protected(media_playlist: &str) -> bool {
    media_playlist.lines().any(|l| {
        let u = l.to_ascii_uppercase();
        (u.starts_with("#EXT-X-KEY") || u.starts_with("#EXT-X-SESSION-KEY"))
            && (u.contains("SAMPLE-AES") || u.contains("STREAMINGKEYDELIVERY") || u.contains("WIDEVINE") || u.contains("PLAYREADY") || u.contains("KEYFORMAT=\"COM.") || u.contains("SKD://"))
    })
}

async fn adapter_hls(ctx: &Ctx, a: &mut Analysis, url: &str) -> Result<MediaInfo, String> {
    let (final_url, body) = ctx.text(url, 4 << 20).await?;
    if !body.trim_start().starts_with("#EXTM3U") {
        return Err("This address isn't a valid HLS playlist.".into());
    }
    if hls_protected(&body) {
        return Err("This stream is protected with DRM. XDM doesn't bypass copy protection.".into());
    }
    let mut info = MediaInfo { adapter: "hls".into(), provider: "HLS stream".into(), ..Default::default() };
    let lines: Vec<&str> = body.lines().collect();
    let mut audio_groups: std::collections::HashMap<String, (String, Option<String>)> = Default::default();
    for l in &lines {
        if l.starts_with("#EXT-X-MEDIA:") && hls_attr(l, "TYPE").as_deref() == Some("AUDIO") {
            if let (Some(g), Some(u)) = (hls_attr(l, "GROUP-ID"), hls_attr(l, "URI")) {
                if let Some(abs) = resolve(&final_url, &u) {
                    let default = hls_attr(l, "DEFAULT").as_deref() == Some("YES");
                    if default || !audio_groups.contains_key(&g) {
                        audio_groups.insert(g, (abs, hls_attr(l, "NAME")));
                    }
                }
            }
        }
    }
    let is_master = lines.iter().any(|l| l.starts_with("#EXT-X-STREAM-INF"));
    let mut first_media: Option<String> = None;
    if is_master {
        let mut i = 0;
        let mut n = 0;
        while i < lines.len() {
            let l = lines[i];
            if l.starts_with("#EXT-X-STREAM-INF") {
                let uri = lines[i + 1..].iter().find(|x| !x.trim().is_empty() && !x.starts_with('#')).map(|s| s.trim().to_string());
                if let Some(abs) = uri.and_then(|u| resolve(&final_url, &u)) {
                    let (w, h) = hls_attr(l, "RESOLUTION").and_then(|r| r.split_once('x').map(|(a, b)| (a.parse().ok(), b.parse().ok()))).unwrap_or((None, None));
                    let (mut vc, mut ac) = hls_attr(l, "CODECS").map(|c| hls_codecs(&c)).unwrap_or((None, None));
                    let audio = hls_attr(l, "AUDIO").and_then(|g| audio_groups.get(&g).cloned());
                    if vc.is_none() && h.is_some() {
                        vc = Some("h264".into());
                    }
                    if ac.is_none() && audio.is_some() {
                        ac = Some("aac".into());
                    }
                    let mut inputs = vec![MediaInput { url: abs.clone(), protocol: "hls".into(), role: if audio.is_some() { "video".into() } else { "av".into() }, size: None, map: None, format: None }];
                    if let Some((au, _)) = &audio {
                        inputs.push(MediaInput { url: au.clone(), protocol: "hls".into(), role: "audio".into(), size: None, map: None, format: None });
                    }
                    first_media.get_or_insert(abs.clone());
                    let v = Variant {
                        id: format!("hls-{n}"),
                        label: String::new(),
                        kind: if vc.is_some() || h.is_some() { "av".into() } else { "audio".into() },
                        width: w,
                        height: h,
                        vcodec: vc,
                        acodec: ac,
                        bitrate: hls_attr(l, "BANDWIDTH").and_then(|b| b.parse().ok()),
                        size: None,
                        container: Some("hls".into()),
                        separate_audio: audio.is_some(),
                        inputs,
                        ..Default::default()
                    };
                    info.variants.push(finalize_variant(ctx, v));
                    n += 1;
                }
            }
            i += 1;
        }
        // Audio-only renditions.
        for (k, (au, name)) in audio_groups.iter() {
            info.variants.push(finalize_variant(
                ctx,
                Variant {
                    id: format!("hls-audio-{k}"),
                    label: format!("Audio track{}", name.as_ref().map(|n| format!(" · {n}")).unwrap_or_default()),
                    kind: "audio".into(),
                    acodec: Some("aac".into()),
                    container: Some("hls".into()),
                    inputs: vec![MediaInput { url: au.clone(), protocol: "hls".into(), role: "audio".into(), size: None, map: None, format: None }],
                    ..Default::default()
                },
            ));
        }
    } else {
        first_media = Some(final_url.clone());
    }
    // Inspect one media playlist: DRM, live, duration.
    if let Some(m) = &first_media {
        let mbody = if m == &final_url { body.clone() } else { ctx.text(m, 4 << 20).await.map(|x| x.1).unwrap_or_default() };
        if hls_protected(&mbody) {
            return Err("This stream is protected with DRM. XDM doesn't bypass copy protection.".into());
        }
        if !mbody.contains("#EXT-X-ENDLIST") && !mbody.is_empty() {
            return Err("This is a live stream. XDM downloads finished recordings only.".into());
        }
        let dur: f64 = mbody.lines().filter_map(|l| l.strip_prefix("#EXTINF:")).filter_map(|v| v.split(',').next()?.trim().parse::<f64>().ok()).sum();
        if dur > 0.0 {
            info.duration = Some(dur);
        }
    }
    if !is_master {
        // A single media playlist: read the real stream details with FFprobe.
        let pi = match &ctx.ffprobe {
            Some(fp) => media::probe_url(fp, &final_url, ctx.referrer.as_deref(), ctx.secrets.cookies.as_deref()).await.ok(),
            None => None,
        };
        let v = match pi {
            Some(pi) => {
                let mut v = variant_from_probe("hls-0", &final_url, "hls", &pi, None, Some("hls".into()));
                v.inputs[0].protocol = "hls".into();
                v
            }
            None => Variant { id: "hls-0".into(), kind: "av".into(), vcodec: Some("h264".into()), acodec: Some("aac".into()), inputs: vec![MediaInput { url: final_url.clone(), protocol: "hls".into(), role: "av".into(), size: None, map: None, format: None }], ..Default::default() },
        };
        info.variants.push(finalize_variant(ctx, v));
    }
    info.variants.sort_by_key(|v| (v.kind == "audio", std::cmp::Reverse(v.height.unwrap_or(0)), std::cmp::Reverse(v.bitrate.unwrap_or(0))));
    step(a, "Formats", true, format!("{} quality option(s) in the playlist", info.variants.len()));
    Ok(info)
}

// ---------------------------------------------------------------- DASH

async fn adapter_dash(ctx: &Ctx, a: &mut Analysis, url: &str) -> Result<MediaInfo, String> {
    let (final_url, body) = ctx.text(url, 8 << 20).await?;
    let doc = roxmltree::Document::parse(&body).map_err(|_| "This address isn't a valid DASH manifest.".to_string())?;
    let root = doc.root_element();
    if root.attribute("type") == Some("dynamic") {
        return Err("This is a live stream. XDM downloads finished recordings only.".into());
    }
    if doc.descendants().any(|n| n.tag_name().name() == "ContentProtection") {
        return Err("This stream is protected with DRM. XDM doesn't bypass copy protection.".into());
    }
    let mut info = MediaInfo { adapter: "dash".into(), provider: "DASH stream".into(), duration: root.attribute("mediaPresentationDuration").and_then(parse_iso_duration), ..Default::default() };
    // Use FFprobe's view of the manifest so stream indexes match what FFmpeg will map.
    let fp = ctx.ffprobe.as_ref().ok_or("FFprobe isn't installed, so DASH streams can't be analysed.")?;
    let pi = media::probe_url(fp, &final_url, ctx.referrer.as_deref(), ctx.secrets.cookies.as_deref()).await?;
    let videos: Vec<_> = pi.streams.iter().filter(|s| s.codec_type == "video").collect();
    let audios: Vec<_> = pi.streams.iter().filter(|s| s.codec_type == "audio").collect();
    let best_audio = audios.iter().max_by_key(|s| s.bit_rate.unwrap_or(0)).copied();
    for v in &videos {
        let mut inputs = vec![MediaInput { url: final_url.clone(), protocol: "dash".into(), role: "video".into(), size: None, map: Some(format!("{}", v.index)), format: None }];
        if let Some(au) = best_audio {
            inputs.push(MediaInput { url: final_url.clone(), protocol: "dash".into(), role: "audio".into(), size: None, map: Some(format!("{}", au.index)), format: None });
        }
        info.variants.push(finalize_variant(
            ctx,
            Variant {
                id: format!("dash-v{}", v.index),
                kind: "av".into(),
                width: v.width,
                height: v.height,
                vcodec: Some(v.codec_name.clone()),
                acodec: best_audio.map(|s| s.codec_name.clone()),
                bitrate: v.bit_rate,
                container: Some("dash".into()),
                separate_audio: best_audio.is_some(),
                inputs,
                ..Default::default()
            },
        ));
    }
    for au in &audios {
        info.variants.push(finalize_variant(
            ctx,
            Variant {
                id: format!("dash-a{}", au.index),
                kind: "audio".into(),
                acodec: Some(au.codec_name.clone()),
                bitrate: au.bit_rate,
                container: Some("dash".into()),
                inputs: vec![MediaInput { url: final_url.clone(), protocol: "dash".into(), role: "audio".into(), size: None, map: Some(format!("{}", au.index)), format: None }],
                label: format!("Audio · {}{}", au.codec_name.to_uppercase(), au.bit_rate.map(|b| format!(" · {} kbps", b / 1000)).unwrap_or_default()),
                ..Default::default()
            },
        ));
    }
    if info.variants.is_empty() {
        return Err("No video or audio was found in this DASH manifest.".into());
    }
    info.variants.sort_by_key(|v| (v.kind == "audio", std::cmp::Reverse(v.height.unwrap_or(0))));
    step(a, "Formats", true, format!("{} representation(s)", info.variants.len()));
    Ok(info)
}

// ---------------------------------------------------------------- direct media

async fn adapter_direct_media(ctx: &Ctx, a: &mut Analysis, url: &str, p: &engine::Probe) -> Result<MediaInfo, String> {
    let fp = ctx.ffprobe.as_ref().ok_or("FFprobe isn't installed, so the media details can't be read. The file can still be saved as it is.")?;
    let pi = media::probe_url(fp, url, ctx.referrer.as_deref(), ctx.secrets.cookies.as_deref()).await?;
    if pi.streams.is_empty() {
        return Err("The file doesn't contain readable video or audio.".into());
    }
    let ext = p.filename.as_deref().and_then(util::extension_of);
    let v = variant_from_probe("direct-0", url, "file", &pi, p.size, ext);
    step(a, "Formats", true, format!("{}{}", v.vcodec.clone().map(|c| format!("video {} ", c.to_uppercase())).unwrap_or_default(), v.acodec.clone().map(|c| format!("audio {}", c.to_uppercase())).unwrap_or_default()));
    Ok(MediaInfo {
        title: pi.title.clone().or_else(|| p.filename.as_deref().map(util::stem_of)),
        duration: pi.duration,
        adapter: "direct".into(),
        provider: url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default(),
        variants: vec![finalize_variant(ctx, v)],
        ..Default::default()
    })
}

// ---------------------------------------------------------------- HTML pages

fn meta(html: &str, prop: &str) -> Vec<String> {
    let mut out = vec![];
    let re = Regex::new(r#"(?is)<meta\b[^>]*>"#).unwrap();
    let pr = Regex::new(r#"(?is)\b(?:property|name|itemprop)\s*=\s*["']([^"']+)["']"#).unwrap();
    let cr = Regex::new(r#"(?is)\bcontent\s*=\s*["']([^"']*)["']"#).unwrap();
    for m in re.find_iter(html) {
        let t = m.as_str();
        if let (Some(p), Some(c)) = (pr.captures(t), cr.captures(t)) {
            if p[1].eq_ignore_ascii_case(prop) {
                out.push(c[1].to_string());
            }
        }
    }
    out
}

fn page_candidates(html: &str, base: &str) -> (Vec<String>, Vec<&'static str>) {
    let mut c: Vec<String> = vec![];
    for k in ["og:video:secure_url", "og:video:url", "og:video", "og:audio:secure_url", "og:audio", "twitter:player:stream", "contentUrl"] {
        for v in meta(html, k) {
            if let Some(u) = resolve(base, &v) {
                c.push(u);
            }
        }
    }
    let tag = Regex::new(r#"(?is)<(?:video|audio|source)\b[^>]*?\bsrc\s*=\s*["']([^"']+)["']"#).unwrap();
    for m in tag.captures_iter(html) {
        if let Some(u) = resolve(base, &m[1]) {
            c.push(u);
        }
    }
    let ld = Regex::new(r#""contentUrl"\s*:\s*"([^"]+)""#).unwrap();
    for m in ld.captures_iter(html) {
        if let Some(u) = resolve(base, &m[1].replace("\\/", "/")) {
            c.push(u);
        }
    }
    let href = Regex::new(r#"(?is)\bhref\s*=\s*["']([^"']+\.(?:mp4|webm|mkv|mov|m4v|mp3|m4a|ogg|opus|flac|wav|m3u8|mpd)(?:\?[^"']*)?)["']"#).unwrap();
    for m in href.captures_iter(html) {
        if let Some(u) = resolve(base, &m[1]) {
            c.push(u);
        }
    }
    let mut seen = std::collections::HashSet::new();
    c.retain(|u| seen.insert(u.clone()));
    c.truncate(8);
    // Embedded players of well-known services (their media isn't on this page itself).
    let ifr = Regex::new(r#"(?is)<iframe\b[^>]*?\bsrc\s*=\s*["']([^"']+)["']"#).unwrap();
    let mut embedded = vec![];
    for m in ifr.captures_iter(html) {
        if let Some(h) = resolve(base, &m[1]).and_then(|u| url::Url::parse(&u).ok()).and_then(|u| u.host_str().map(String::from)) {
            if let Some((n, _)) = known_provider(&h) {
                if !embedded.contains(&n) {
                    embedded.push(n);
                }
            }
        }
    }
    (c, embedded)
}

fn page_title(html: &str) -> Option<String> {
    meta(html, "og:title").into_iter().next().or_else(|| {
        Regex::new(r"(?is)<title[^>]*>(.*?)</title>").unwrap().captures(html).map(|c| html_escape::decode_html_entities(c[1].trim()).to_string())
    }).filter(|t| !t.trim().is_empty())
}

async fn adapter_html(ctx: &Ctx, a: &mut Analysis, url: &str) -> Result<MediaInfo, String> {
    let (final_url, html) = ctx.text(url, 5 << 20).await?;
    let title = page_title(&html);
    a.page_title = title.clone();
    let thumb = meta(&html, "og:image").into_iter().next().and_then(|t| resolve(&final_url, &t));
    let duration = meta(&html, "og:video:duration").into_iter().next().and_then(|d| d.parse().ok()).or_else(|| meta(&html, "duration").into_iter().next().and_then(|d| parse_iso_duration(&d)));
    let (cands, embedded) = page_candidates(&html, &final_url);
    step(a, "Page scan", !cands.is_empty(), format!("{} media address(es) published on the page", cands.len()));
    let mut info = MediaInfo { title: title.clone(), thumbnail: thumb, duration, adapter: "html5".into(), provider: url::Url::parse(&final_url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default(), ..Default::default() };
    let mut errors = vec![];
    for (i, c) in cands.iter().enumerate() {
        let lower = c.to_ascii_lowercase();
        let path = lower.split('?').next().unwrap_or("");
        let sub = if path.ends_with(".m3u8") {
            let mut tmp = Analysis::default();
            adapter_hls(ctx, &mut tmp, c).await.map(|m| m.variants)
        } else if path.ends_with(".mpd") {
            let mut tmp = Analysis::default();
            adapter_dash(ctx, &mut tmp, c).await.map(|m| m.variants)
        } else {
            match engine::probe(&ctx.client, c, Some(&final_url), ctx.ua.as_deref(), &ctx.secrets).await {
                Ok(p) => {
                    let mime = p.mime.clone().unwrap_or_default();
                    if mime.contains("html") {
                        Err("not media (web page)".to_string())
                    } else if mime.contains("mpegurl") {
                        let mut tmp = Analysis::default();
                        adapter_hls(ctx, &mut tmp, c).await.map(|m| m.variants)
                    } else if mime.contains("dash+xml") {
                        let mut tmp = Analysis::default();
                        adapter_dash(ctx, &mut tmp, c).await.map(|m| m.variants)
                    } else {
                        let mut tmp = Analysis::default();
                        adapter_direct_media(ctx, &mut tmp, &p.final_url, &p).await.map(|m| {
                            if info.duration.is_none() {
                                info.duration = m.duration;
                            }
                            m.variants
                        })
                    }
                }
                Err(e) => Err(e),
            }
        };
        match sub {
            Ok(vs) => {
                for mut v in vs {
                    v.id = format!("p{i}-{}", v.id);
                    if !info.variants.iter().any(|x| x.inputs.first().map(|i| &i.url) == v.inputs.first().map(|i| &i.url) && x.height == v.height && x.kind == v.kind) {
                        info.variants.push(v);
                    }
                }
            }
            Err(e) => errors.push(e),
        }
    }
    if info.variants.is_empty() {
        let mut msg = "This link opens a web page, and no downloadable video or audio was found on it. XDM won't save the page under a video name.".to_string();
        if !embedded.is_empty() {
            msg = format!("This page plays media from {} in an embedded player, so the media isn't on the page itself. XDM reads such players with the yt-dlp engine (Settings → Video & audio).", embedded.join(", "));
        } else if let Some(e) = errors.iter().find(|e| e.contains("DRM") || e.contains("live")) {
            msg = e.clone();
        }
        return Err(msg);
    }
    info.variants.sort_by_key(|v| (v.kind == "audio", std::cmp::Reverse(v.height.unwrap_or(0))));
    Ok(info)
}

// ---------------------------------------------------------------- Internet Archive

async fn adapter_archive_org(ctx: &Ctx, a: &mut Analysis, item: &str) -> Result<MediaInfo, String> {
    let api = format!("https://archive.org/metadata/{item}");
    let (_, body) = ctx.text(&api, 16 << 20).await?;
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|_| "The Internet Archive returned an unexpected answer.".to_string())?;
    let files = v["files"].as_array().ok_or("This Internet Archive item has no files, or it doesn't exist.")?;
    let title = v["metadata"]["title"].as_str().map(String::from);
    let mut info = MediaInfo { title, thumbnail: Some(format!("https://archive.org/services/img/{item}")), adapter: "archive_org".into(), provider: "Internet Archive".into(), ..Default::default() };
    let mut probes = vec![];
    for f in files {
        let name = f["name"].as_str().unwrap_or("");
        let fmt = f["format"].as_str().unwrap_or("").to_ascii_lowercase();
        let ext = util::extension_of(name).unwrap_or_default();
        let cat = util::category_for_ext(&ext);
        if cat != "video" && cat != "audio" {
            continue;
        }
        if fmt.contains("thumb") || fmt.contains("preview") && cat == "video" && fmt.contains("animated") {
            continue;
        }
        if info.duration.is_none() {
            info.duration = f["length"].as_str().and_then(|l| l.parse::<f64>().ok().or_else(|| {
                let p: Vec<f64> = l.split(':').filter_map(|x| x.parse().ok()).collect();
                (!p.is_empty()).then(|| p.iter().fold(0.0, |acc, x| acc * 60.0 + x))
            }));
        }
        let url = format!("https://archive.org/download/{item}/{}", percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC).to_string().replace("%2F", "/"));
        let size = f["size"].as_str().and_then(|s| s.parse().ok());
        probes.push((name.to_string(), url, size, ext));
        if probes.len() >= 6 {
            break;
        }
    }
    if probes.is_empty() {
        return Err("This Internet Archive item has no video or audio files.".into());
    }
    let fp = ctx.ffprobe.clone();
    let mut handles = vec![];
    let gate = std::sync::Arc::new(tokio::sync::Semaphore::new(3));
    for (name, url, size, ext) in probes {
        let fp = fp.clone();
        let gate = gate.clone();
        handles.push(tokio::spawn(async move {
            let _permit = gate.acquire_owned().await;
            let pi = match &fp {
                Some(fp) => media::probe_url(fp, &url, None, None).await.ok(),
                None => None,
            };
            (name, url, size, ext, pi)
        }));
    }
    let total = handles.len();
    let mut unreadable = vec![];
    for (i, h) in handles.into_iter().enumerate() {
        if let Ok((name, url, size, ext, pi)) = h.await {
            let Some(pi) = pi else {
                unreadable.push(name);
                continue;
            };
            let mut v = variant_from_probe(&format!("ia-{i}"), &url, "file", &pi, size, Some(ext.clone()));
            v.label = format!("{} · {}", v.height.map(|h| format!("{h}p")).unwrap_or_else(|| if v.kind == "audio" { "Audio".into() } else { "Video".into() }), name);
            info.variants.push(finalize_variant(ctx, v));
        }
    }
    if info.variants.is_empty() {
        return Err("The media files in this item couldn't be read.".into());
    }
    info.variants.sort_by_key(|v| (v.kind == "audio", std::cmp::Reverse(v.height.unwrap_or(0))));
    step(a, "Formats", unreadable.is_empty(), format!("{} of {total} media file(s) from the Internet Archive API{}", info.variants.len(), if unreadable.is_empty() { String::new() } else { format!(" — couldn't read: {}", unreadable.join(", ")) }));
    Ok(info)
}

// ---------------------------------------------------------------- Wikimedia Commons

async fn adapter_wikimedia(ctx: &Ctx, a: &mut Analysis, title: &str) -> Result<MediaInfo, String> {
    let api = format!(
        "https://commons.wikimedia.org/w/api.php?action=query&format=json&formatversion=2&prop=videoinfo&viprop=url|size|mime|derivatives|mediatype&titles={}",
        percent_encoding::utf8_percent_encode(title, percent_encoding::NON_ALPHANUMERIC)
    );
    let (_, body) = ctx.text(&api, 4 << 20).await?;
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|_| "Wikimedia Commons returned an unexpected answer.".to_string())?;
    let vi = &v["query"]["pages"][0]["videoinfo"][0];
    if vi.is_null() {
        return Err("That Wikimedia Commons file wasn't found.".into());
    }
    let mut info = MediaInfo { title: Some(title.trim_start_matches("File:").to_string()), adapter: "wikimedia".into(), provider: "Wikimedia Commons".into(), ..Default::default() };
    // Each entry: (address, exact size, label, height, width, codecs stated by the API).
    let mut list: Vec<(String, Option<u64>, String, Option<u32>, Option<u32>, Vec<String>)> = vec![];
    if let Some(u) = vi["url"].as_str() {
        list.push((u.into(), vi["size"].as_u64(), "Original upload".into(), vi["height"].as_u64().map(|x| x as u32), vi["width"].as_u64().map(|x| x as u32), vec![]));
    }
    if let Some(ds) = vi["derivatives"].as_array() {
        for d in ds {
            let Some(src) = d["src"].as_str() else { continue };
            if src.ends_with(".mpd") || src == vi["url"].as_str().unwrap_or("") || list.iter().any(|x| x.0 == src) {
                continue;
            }
            let t = d["type"].as_str().unwrap_or("");
            let codecs: Vec<String> = t.split("codecs=").nth(1).map(|c| c.trim_matches(|ch| ch == '"' || ch == '\'' || ch == ' ').split(',').map(|x| x.trim().trim_matches('"').to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
            list.push((src.into(), None, d["shorttitle"].as_str().or(d["title"].as_str()).unwrap_or("Transcode").into(), d["height"].as_u64().map(|x| x as u32), d["width"].as_u64().map(|x| x as u32), codecs));
        }
    }
    let total = list.len();
    let fp = ctx.ffprobe.clone();
    let mut unreadable = vec![];
    let mut probes = 0;
    for (i, (u, size, label, height, width, codecs)) in list.into_iter().enumerate() {
        let ext = util::extension_of(u.split('?').next().unwrap_or(""));
        let (mut vcodec, mut acodec) = (None, None);
        for c in &codecs {
            let n = media::norm_codec_pub(c);
            match n.as_str() {
                "h264" | "hevc" | "av1" | "vp9" | "vp8" | "theora" | "mpeg4" => vcodec = Some(n),
                "aac" | "mp3" | "opus" | "vorbis" | "flac" => acodec = Some(n),
                _ => {}
            }
        }
        // The API states video and audio codecs for most versions; read the file only
        // when it doesn't, one at a time, so Wikimedia's servers aren't hammered.
        if vcodec.is_none() || acodec.is_none() {
            let Some(fp) = &fp else { unreadable.push(label); continue };
            if probes > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            }
            probes += 1;
            match media::probe_url(fp, &u, None, None).await {
                Ok(pi) => {
                    if info.duration.is_none() {
                        info.duration = pi.duration;
                    }
                    let mut v = variant_from_probe(&format!("wm-{i}"), &u, "file", &pi, size, ext);
                    v.label = format!("{} · {}", v.height.map(|h| format!("{h}p")).unwrap_or_else(|| "Audio".into()), label);
                    info.variants.push(finalize_variant(ctx, v));
                }
                Err(e) => {
                    crate::startup::log_line(&format!("commons probe failed for {u}: {e}"));
                    unreadable.push(format!("{label} ({})", u.rsplit('/').next().unwrap_or("")));
                }
            }
            continue;
        }
        let v = Variant {
            id: format!("wm-{i}"),
            label: format!("{} · {}", height.map(|h| format!("{h}p")).unwrap_or_else(|| "Audio".into()), label),
            kind: "av".into(),
            width,
            height,
            vcodec,
            acodec,
            size,
            container: ext,
            inputs: vec![MediaInput { url: u.clone(), protocol: "file".into(), role: "av".into(), size, map: None, format: None }],
            ..Default::default()
        };
        info.variants.push(finalize_variant(ctx, v));
    }
    if info.variants.is_empty() {
        return Err("No playable media was found for this Commons file.".into());
    }
    info.variants.sort_by_key(|v| (v.kind == "audio", std::cmp::Reverse(v.height.unwrap_or(0))));
    step(a, "Formats", unreadable.is_empty(), format!("{} of {total} version(s) from the Wikimedia API (codecs and sizes as the API states them){}", info.variants.len(), if unreadable.is_empty() { String::new() } else { format!(" — couldn't read: {}", unreadable.join(", ")) }));
    Ok(info)
}

// ---------------------------------------------------------------- entry point

impl Core {
    pub async fn analyze(self: &Arc<Self>, req: AnalyzeRequest) -> Analysis {
        let mut a = Analysis { id: uuid::Uuid::new_v4().to_string(), input_url: req.url.trim().to_string(), kind: "error".into(), referrer: req.referrer.clone(), cookies: req.cookies.clone(), user_agent: req.user_agent.clone(), ..Default::default() };
        let res = self.analyze_inner(&mut a, &req).await;
        if let Err(m) = res {
            if a.kind == "error" || a.kind.is_empty() {
                a.kind = if m.contains("DRM") || m.contains("doesn't offer") || m.contains("live stream") || m.contains("doesn't allow") { "unsupported".into() } else if a.final_url.is_some() && m.contains("web page") { "page".into() } else { "error".into() };
            }
            a.message = Some(m);
        }
        self.analyses.lock().unwrap().insert(a.id.clone(), a.clone());
        a
    }

    async fn analyze_inner(self: &Arc<Self>, a: &mut Analysis, req: &AnalyzeRequest) -> Result<(), String> {
        // Step 1: validate.
        let u = match url::Url::parse(&a.input_url) {
            Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => u,
            Ok(u) if u.scheme() == "magnet" => {
                let Some(t) = parse_magnet(&a.input_url) else {
                    step(a, "Validate link", false, "magnet link without an info hash");
                    return Err("This magnet link has no BitTorrent info hash (xt=urn:btih:…), so it can't be used.".into());
                };
                step(a, "Validate link", true, format!("magnet link · info hash {}", t.info_hash.clone().unwrap_or_default()));
                step(a, "File or page", true, "torrent (BitTorrent network)");
                a.kind = "torrent".into();
                a.torrent = Some(t);
                return Ok(());
            }
            _ => {
                step(a, "Validate link", false, "not a web address");
                return Err("Invalid URL: that doesn't look like a web address. Links start with http:// or https://.".into());
            }
        };
        step(a, "Validate link", true, u.host_str().unwrap_or("").to_string());
        let host = u.host_str().unwrap_or("").to_ascii_lowercase();
        let engine = crate::ytdlp::find(self);
        match known_provider(&host) {
            Some((name, ProviderKind::Drm)) => {
                step(a, "Provider", false, format!("{name}: DRM-protected streams"));
                a.kind = "unsupported".into();
                a.provider = Some(ProviderInfo { name: name.to_string(), ..Default::default() });
                return Err(drm_message(name));
            }
            Some((name, ProviderKind::Engine)) => {
                let Some(bin) = &engine else {
                    step(a, "Provider", false, format!("{name}: needs the yt-dlp engine"));
                    a.kind = "unsupported".into();
                    a.needs_ytdlp = true;
                    // Show what the service's own public metadata API says, so the person
                    // sees the link was recognised.
                    let info = provider_details(&self.net.client_for(None), name, &a.input_url).await;
                    if let Some(t) = &info.title {
                        step(a, "Official metadata", true, format!("“{t}”{}", info.author.as_ref().map(|x| format!(" by {x}")).unwrap_or_default()));
                    }
                    a.page_title = info.title.clone();
                    a.provider = Some(info);
                    return Err(engine_missing_message(name));
                };
                step(a, "Provider", true, format!("{name} (yt-dlp engine)"));
                return match self.analyze_with_engine(a, bin, req, Some(name)).await {
                    Ok(()) => Ok(()),
                    Err(crate::ytdlp::YtError::Unsupported) => Err(format!("yt-dlp doesn't support this {name} address. Open the video or playlist itself and use that link.")),
                    Err(crate::ytdlp::YtError::Failed(m)) => Err(m),
                };
            }
            None => {}
        }
        let settings = self.settings();
        let ctx = Ctx {
            client: self.net.client_for(None),
            secrets: Secrets { cookies: req.cookies.clone(), ..Default::default() },
            referrer: req.referrer.clone(),
            ua: req.user_agent.clone(),
            ffprobe: media::ffprobe_path(&settings),
            ffmpeg: media::ffmpeg_path(&settings),
        };
        // Provider adapters with official APIs.
        let path = u.path().to_string();
        if host.ends_with("archive.org") {
            if let Some(item) = path.strip_prefix("/details/").map(|s| s.split('/').next().unwrap_or("").to_string()).filter(|s| !s.is_empty()) {
                step(a, "Provider", true, "Internet Archive (official metadata API)");
                let m = adapter_archive_org(&ctx, a, &item).await?;
                a.final_url = Some(a.input_url.clone());
                a.kind = "media".into();
                a.media = Some(m);
                return Ok(());
            }
        }
        if host == "commons.wikimedia.org" {
            if let Some(t) = path.strip_prefix("/wiki/").filter(|t| t.starts_with("File:")) {
                let t = percent_encoding::percent_decode_str(t).decode_utf8_lossy().to_string();
                step(a, "Provider", true, "Wikimedia Commons (official API)");
                let m = adapter_wikimedia(&ctx, a, &t).await?;
                a.final_url = Some(a.input_url.clone());
                a.kind = "media".into();
                a.media = Some(m);
                return Ok(());
            }
        }
        // Steps 2-5: follow redirects, read headers.
        let p = match engine::probe(&ctx.client, &a.input_url, req.referrer.as_deref(), req.user_agent.as_deref(), &ctx.secrets).await {
            Ok(p) => p,
            Err(e) => {
                step(a, "Contact server", false, e.clone());
                // Some media sites turn away anything that isn't a browser or their own
                // player; the yt-dlp engine may still know the site.
                if let Some(bin) = &engine {
                    match self.analyze_with_engine(a, bin, req, None).await {
                        Ok(()) => return Ok(()),
                        Err(crate::ytdlp::YtError::Failed(m)) => return Err(m),
                        Err(crate::ytdlp::YtError::Unsupported) => {}
                    }
                }
                return Err(e);
            }
        };
        a.final_url = Some(p.final_url.clone());
        step(a, "Follow redirects", true, if p.final_url != a.input_url { format!("→ {}", p.final_url) } else { "no redirect".into() });
        let mime = p.mime.clone().unwrap_or_default();
        step(a, "Content-Type", !mime.is_empty(), if mime.is_empty() { "not stated".into() } else { mime.clone() });
        step(a, "Content-Disposition", true, p.filename.clone().unwrap_or_else(|| "none".into()));
        step(a, "Size & resume", true, format!("{} · {}", p.size.map(util::human_bytes).unwrap_or_else(|| "unknown size".into()), if p.ranges { "multi-part supported" } else { "single connection" }));
        let lower_path = url::Url::parse(&p.final_url).map(|u| u.path().to_ascii_lowercase()).unwrap_or_default();
        // Step 6: file or page?
        if mime.contains("bittorrent") || lower_path.ends_with(".torrent") {
            step(a, "File or page", true, ".torrent file — opened with the torrent engine");
            a.kind = "torrent".into();
            a.torrent = Some(TorrentRef { source: p.final_url.clone(), name: p.filename.clone(), info_hash: None });
            return Ok(());
        }
        if mime.contains("mpegurl") || lower_path.ends_with(".m3u8") {
            step(a, "File or page", true, "HLS playlist");
            let m = adapter_hls(&ctx, a, &p.final_url).await?;
            a.kind = "media".into();
            a.media = Some(m);
            return Ok(());
        }
        if mime.contains("dash+xml") || lower_path.ends_with(".mpd") {
            step(a, "File or page", true, "DASH manifest");
            let m = adapter_dash(&ctx, a, &p.final_url).await?;
            a.kind = "media".into();
            a.media = Some(m);
            return Ok(());
        }
        if mime == "text/html" || mime == "application/xhtml+xml" {
            step(a, "File or page", true, "web page — looking for media published on it");
            // A site yt-dlp has its own extractor for is read with it first: that gives
            // every real quality, where the page itself usually shows one preview file.
            let mut engine_said: Option<String> = None;
            if let Some(bin) = &engine {
                match self.analyze_with_engine_opts(a, bin, req, None, true).await {
                    Ok(()) => return Ok(()),
                    Err(crate::ytdlp::YtError::Unsupported) => {}
                    Err(crate::ytdlp::YtError::Failed(m)) => {
                        step(a, "yt-dlp engine", false, "knows this site, but couldn't read this link");
                        engine_said = Some(m);
                    }
                }
            }
            match adapter_html(&ctx, a, &p.final_url).await {
                Ok(m) => {
                    a.kind = "media".into();
                    a.media = Some(m);
                    return Ok(());
                }
                Err(e) => {
                    // Nothing published openly on the page: the site may be one the yt-dlp
                    // engine knows (its own player, or an embedded one).
                    let protected = e.contains("DRM") || e.contains("live");
                    if let Some(m) = engine_said {
                        // The site's own extractor already explained what is wrong.
                        a.kind = if protected || m.contains("DRM") || m.contains("live stream") { "unsupported".into() } else { "error".into() };
                        return Err(m);
                    }
                    if !protected {
                        match &engine {
                            Some(bin) => match self.analyze_with_engine(a, bin, req, None).await {
                                Ok(()) => return Ok(()),
                                Err(crate::ytdlp::YtError::Failed(m)) => {
                                    a.kind = if m.contains("DRM") || m.contains("live stream") { "unsupported".into() } else { "error".into() };
                                    return Err(m);
                                }
                                Err(crate::ytdlp::YtError::Unsupported) => step(a, "yt-dlp engine", false, "this site isn't one yt-dlp supports"),
                            },
                            None => a.needs_ytdlp = true,
                        }
                    }
                    a.kind = if protected { "unsupported".into() } else { "page".into() };
                    a.file = Some(FileInfo { file_name: util::sanitize_file_name(&format!("{}.html", a.page_title.clone().unwrap_or_else(|| "page".into()))), size: p.size, mime: Some(mime.clone()), category: "document".into(), resumable: false });
                    return Err(e);
                }
            }
        }
        // A player's own address (a script, a feed, an API answer) rather than a file to
        // keep: when yt-dlp has an extractor for exactly this address, it is media. Asking
        // costs a fraction of a second and no network when it doesn't.
        if ["json", "javascript", "ecmascript", "xml", "text/plain"].iter().any(|k| mime.contains(k)) {
            if let Some(bin) = &engine {
                match self.analyze_with_engine_opts(a, bin, req, None, true).await {
                    Ok(()) => return Ok(()),
                    Err(crate::ytdlp::YtError::Unsupported) => {}
                    Err(crate::ytdlp::YtError::Failed(_)) => step(a, "yt-dlp engine", false, "knows this address, but couldn't read it; offered as a plain file"),
                }
            }
        }
        let name = engine::decide_name(&p, None);
        let category = util::category_for(&name, p.mime.as_deref()).to_string();
        a.file = Some(FileInfo { file_name: name.clone(), size: p.size, mime: p.mime.clone(), category: category.clone(), resumable: p.ranges });
        if mime.starts_with("video/") || mime.starts_with("audio/") || category == "video" || category == "audio" {
            step(a, "File or page", true, "direct media file");
            match adapter_direct_media(&ctx, a, &p.final_url, &p).await {
                Ok(m) => {
                    a.kind = "media".into();
                    a.media = Some(m);
                }
                Err(e) => {
                    a.kind = "file".into();
                    step(a, "Formats", false, e);
                }
            }
            return Ok(());
        }
        step(a, "File or page", true, format!("direct file ({})", util::category_folder(&category)));
        a.kind = "file".into();
        Ok(())
    }

    /// Read a link with the yt-dlp engine and fill in the analysis: a single video or
    /// track with its real formats, or the entries of a playlist or channel.
    async fn analyze_with_engine(self: &Arc<Self>, a: &mut Analysis, bin: &std::path::Path, req: &AnalyzeRequest, provider: Option<&str>) -> Result<(), crate::ytdlp::YtError> {
        self.analyze_with_engine_opts(a, bin, req, provider, false).await
    }

    /// As `analyze_with_engine`; with `dedicated_only` just yt-dlp's site-specific
    /// extractors are asked (see `ytdlp::analyze`).
    async fn analyze_with_engine_opts(self: &Arc<Self>, a: &mut Analysis, bin: &std::path::Path, req: &AnalyzeRequest, provider: Option<&str>, dedicated_only: bool) -> Result<(), crate::ytdlp::YtError> {
        match crate::ytdlp::analyze(self, bin, &a.input_url, req.cookies.as_deref(), req.referrer.as_deref(), dedicated_only).await? {
            crate::ytdlp::Found::Media(mut m) => {
                if let Some(p) = provider {
                    m.provider = p.to_string();
                }
                step(a, "Formats", true, format!("{} quality option(s) read by the yt-dlp engine", m.variants.len()));
                a.page_title = m.title.clone();
                a.final_url = Some(a.input_url.clone());
                a.kind = "media".into();
                a.media = Some(m);
            }
            crate::ytdlp::Found::Playlist(mut p) => {
                if let Some(name) = provider {
                    p.provider = name.to_string();
                }
                step(a, "Playlist", true, format!("{}{} item(s) read by the yt-dlp engine", if p.truncated { "first " } else { "" }, p.entries.len()));
                a.page_title = p.title.clone();
                a.final_url = Some(a.input_url.clone());
                a.kind = "playlist".into();
                a.playlist = Some(p);
            }
        }
        Ok(())
    }

    /// Queue the chosen entries of an analysed playlist; each becomes its own download.
    /// `quality` is "best", a maximum height such as "1080", or "audio".
    #[allow(clippy::too_many_arguments)]
    pub fn add_playlist(self: &Arc<Self>, analysis_id: &str, indexes: &[usize], quality: &str, output: &str, save_dir: Option<String>, queue_id: Option<i64>, start: bool) -> Result<Vec<i64>, String> {
        let a = self.analyses.lock().unwrap().get(analysis_id).cloned().ok_or("This analysis has expired. Analyse the link again.")?;
        let p = a.playlist.as_ref().ok_or("There's no playlist in this link.")?;
        let audio_only = quality == "audio";
        if !(audio_only || quality == "best" || quality.parse::<u32>().is_ok()) {
            return Err("That quality isn't available.".into());
        }
        let known = if audio_only { AUDIO_OUTPUTS.contains(&output) } else { VIDEO_OUTPUTS.contains(&output) };
        if !(known || output == "original") {
            return Err("That output format isn't available.".into());
        }
        if media::ffmpeg_path(&self.settings()).is_none() {
            return Err("FFmpeg isn't installed, so these videos can't be processed. Install FFmpeg or set its location in Settings.".into());
        }
        let selector = crate::ytdlp::preset_selector(quality, output);
        // The real container is set when each file is finished; this is only the name shown meanwhile.
        let ext = if output != "original" { output } else if audio_only { "m4a" } else { "mkv" };
        let category = if audio_only { "audio" } else { "video" };
        // Keep a playlist together in its own folder unless the person chose one.
        let dir = save_dir.filter(|s| !s.trim().is_empty()).or_else(|| {
            let folder = util::sanitize_file_name(p.title.as_deref().unwrap_or("").trim());
            (!folder.is_empty()).then(|| std::path::Path::new(&self.default_dir_for(category)).join(folder).to_string_lossy().to_string())
        });
        let mut ids = vec![];
        for e in indexes.iter().filter_map(|i| p.entries.get(*i)) {
            let job = media::MediaJob {
                title: Some(e.title.clone()),
                inputs: vec![MediaInput { url: e.url.clone(), protocol: "ytdlp".into(), role: if audio_only { "audio".into() } else { "av".into() }, size: None, map: None, format: Some(selector.clone()) }],
                output: output.to_string(),
                audio_only,
                vcodec: None,
                acodec: None,
                duration: e.duration,
                height: quality.parse().ok(),
                category: category.into(),
                thumbnail: None,
                adapter: Some("ytdlp".into()),
            };
            ids.push(self.add(crate::core::AddRequest {
                url: e.page.clone(),
                file_name: Some(format!("{}.{ext}", util::sanitize_file_name(&e.title))),
                save_dir: dir.clone(),
                queue_id,
                start,
                referrer: a.referrer.clone(),
                cookies: a.cookies.clone(),
                user_agent: a.user_agent.clone(),
                source: Some("media:ytdlp".into()),
                media: Some(serde_json::to_value(&job).map_err(|e| e.to_string())?),
                ..Default::default()
            })?);
        }
        if ids.is_empty() {
            return Err("Choose at least one item.".into());
        }
        Ok(ids)
    }

    /// Turn an analysed media option into a queued download.
    pub fn add_media(self: &Arc<Self>, analysis_id: &str, variant_id: &str, output: &str, audio_only: bool, file_name: Option<String>, save_dir: Option<String>, queue_id: Option<i64>, start: bool) -> Result<i64, String> {
        let a = self.analyses.lock().unwrap().get(analysis_id).cloned().ok_or("This analysis has expired. Analyse the link again.")?;
        let m = a.media.as_ref().ok_or("There's no media in this link.")?;
        let v = m.variants.iter().find(|v| v.id == variant_id).ok_or("That quality option isn't available any more.")?;
        let choices = if audio_only { &v.audio_outputs } else { &v.video_outputs };
        let choice = choices.iter().find(|c| c.ext == output || c.ext.split(':').next() == Some(output)).ok_or("That output format isn't available for this option.")?;
        if !choice.available {
            return Err(choice.description.clone());
        }
        let out = if choice.ext.starts_with("original") { "original".to_string() } else { choice.ext.clone() };
        let ext = choice.ext.split(':').nth(1).unwrap_or(&choice.ext).to_string();
        // A single file kept as it is: name it after the real file's container.
        let title = file_name.clone().map(|f| util::stem_of(&f)).or_else(|| m.title.clone()).unwrap_or_else(|| "media".into());
        let base = util::sanitize_file_name(&title);
        let name = format!("{base}.{ext}");
        let job = media::MediaJob {
            title: m.title.clone(),
            inputs: v.inputs.clone(),
            output: out,
            audio_only,
            vcodec: v.vcodec.clone(),
            acodec: v.acodec.clone(),
            duration: m.duration,
            height: v.height,
            category: if audio_only || v.kind == "audio" { "audio".into() } else { "video".into() },
            thumbnail: m.thumbnail.clone(),
            adapter: Some(m.adapter.clone()),
        };
        let size = if v.inputs.iter().all(|i| i.protocol == "file") { v.inputs.iter().map(|i| i.size).sum::<Option<u64>>() } else { None };
        self.add(crate::core::AddRequest {
            url: a.final_url.clone().unwrap_or(a.input_url.clone()),
            file_name: Some(name),
            save_dir,
            queue_id,
            start,
            referrer: a.referrer.clone().or(a.final_url.clone()),
            cookies: a.cookies.clone(),
            user_agent: a.user_agent.clone(),
            source: Some(format!("media:{}", m.adapter)),
            size,
            media: Some(serde_json::to_value(&job).map_err(|e| e.to_string())?),
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hls_attrs() {
        let l = r#"#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720,CODECS="avc1.64001f,mp4a.40.2",AUDIO="aud""#;
        assert_eq!(hls_attr(l, "BANDWIDTH").unwrap(), "2000000");
        assert_eq!(hls_attr(l, "RESOLUTION").unwrap(), "1280x720");
        assert_eq!(hls_attr(l, "AUDIO").unwrap(), "aud");
        assert_eq!(hls_codecs("avc1.64001f,mp4a.40.2"), (Some("h264".into()), Some("aac".into())));
    }
    #[test]
    fn drm_detection() {
        assert!(hls_protected("#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\""));
        assert!(!hls_protected("#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\""));
    }
    #[test]
    fn page_scan() {
        let html = r#"<html><head><meta property="og:title" content="Clip"><meta property="og:video" content="/v/clip.mp4"></head><body><video src="blob:x"></video><iframe src="https://www.youtube.com/embed/x"></iframe></body></html>"#;
        let (c, b) = page_candidates(html, "https://example.com/watch");
        assert_eq!(c, vec!["https://example.com/v/clip.mp4".to_string()]);
        assert_eq!(b, vec!["YouTube"], "embedded players are recognised");
        assert_eq!(page_title(html).unwrap(), "Clip");
    }
    #[test]
    fn magnets() {
        let t = parse_magnet("magnet:?xt=urn:btih:202137C8CBD58BE624B92E4D7A260DB450B22618&dn=hello.txt").unwrap();
        assert_eq!(t.info_hash.as_deref(), Some("202137c8cbd58be624b92e4d7a260db450b22618"));
        assert_eq!(t.name.as_deref(), Some("hello.txt"));
        assert!(parse_magnet("magnet:?dn=x").is_none());
        assert!(parse_magnet("https://example.com").is_none());
    }
    #[test]
    fn providers() {
        assert_eq!(known_provider("www.youtube.com"), Some(("YouTube", ProviderKind::Engine)));
        assert_eq!(known_provider("music.youtube.com"), Some(("YouTube", ProviderKind::Engine)));
        assert_eq!(known_provider("open.spotify.com"), Some(("Spotify", ProviderKind::Drm)));
        assert_eq!(known_provider("www.netflix.com"), Some(("Netflix", ProviderKind::Drm)));
        assert_eq!(known_provider("example.com"), None);
        assert_eq!(known_provider("notyoutube.com"), None);
        assert_eq!(parse_iso_duration("PT1M30.5S"), Some(90.5));
    }
}
