//! Survey of the sites the yt-dlp engine knows, run through XDM's own link analysis.
//!
//! yt-dlp ships a public reference link for most of its site extractors. This test
//! analyses each of those links exactly as the Add URL window does (`Core::analyze`),
//! and for links that give a quality list it asks the engine for the first bytes of
//! the chosen format, so "works" means media really arrived, not only that a list was
//! shown. Nothing is kept: the few kilobytes fetched per site are deleted at once.
//!
//! It needs the internet and takes a long time, so it is opt-in and configured with
//! environment variables:
//!
//!   XDM_SOURCES_JSON   the list of sources: `[{"key","name","working","netrc","test":{"url","skip"}}]`
//!                      (made from yt-dlp's source with `scripts/list-ytdlp-sources.py`)
//!   XDM_SOURCES_OUT    where results go, one JSON object per line (default `target/sources-survey.jsonl`);
//!                      sources already in the file are skipped, so a run can be continued
//!   XDM_YTDLP          a yt-dlp program to use; without it the official release is installed
//!   XDM_SOURCES_JOBS   how many links are read at the same time (default 8)
//!   XDM_SOURCES_ONLY   comma-separated extractor keys, to check just those
//!   XDM_SOURCES_FETCH  "0" to skip fetching the first bytes
//!
//!   cargo test --test sources -- --ignored --nocapture

use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use xdm_lib::analysis::AnalyzeRequest;
use xdm_lib::core::{AppPaths, Core, RunMode};

/// Ask the engine for the first bytes of one format (yt-dlp's `--test` mode).
async fn first_bytes(bin: &Path, url: &str, selector: &str, dir: &Path) -> Result<u64, String> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(["--ignore-config", "--no-playlist", "--no-warnings", "--socket-timeout", "30", "--test", "--fixup", "never", "--no-part", "--no-simulate", "--color", "never"]);
    if let Some((name, path)) = xdm_lib::ytdlp::js_runtime() {
        cmd.args(["--js-runtimes", &format!("{name}:{}", path.display())]);
    }
    cmd.args(["-f", selector, "-o"]).arg(dir.join("x.%(ext)s")).args(["--", url]);
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    let out = match tokio::time::timeout(Duration::from_secs(150), child.wait_with_output()).await {
        Ok(o) => o.map_err(|e| e.to_string())?,
        Err(_) => return Err("timed out".into()),
    };
    let got: u64 = std::fs::read_dir(dir).map(|d| d.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()).unwrap_or(0);
    let _ = std::fs::remove_dir_all(dir);
    if got > 0 {
        return Ok(got);
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(err.lines().rev().find(|l| l.contains("ERROR")).unwrap_or("no bytes arrived").trim().chars().take(300).collect())
}

/// XDM's selector for a quality row, reduced to one stream per alternative, so the
/// partial files of `--test` never need joining: `137+140/bv*[height<=1080]+ba/b`
/// becomes `137/bv*[height<=1080]/b`. The fall-back alternatives are kept, as they are
/// in a real download.
fn single_stream(selector: &str) -> String {
    selector.split('/').map(|alt| alt.split('+').next().unwrap_or(alt)).collect::<Vec<_>>().join("/")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore]
async fn survey_ytdlp_sources() {
    let Ok(list) = std::env::var("XDM_SOURCES_JSON") else {
        eprintln!("XDM_SOURCES_JSON isn't set; nothing to survey (see the notes at the top of tests/sources.rs)");
        return;
    };
    let sources: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&list).expect("read the source list")).expect("parse the source list");
    let out_path = PathBuf::from(std::env::var("XDM_SOURCES_OUT").unwrap_or_else(|_| "target/sources-survey.jsonl".into()));
    let jobs: usize = std::env::var("XDM_SOURCES_JOBS").ok().and_then(|s| s.parse().ok()).unwrap_or(8);
    let only: Option<HashSet<String>> = std::env::var("XDM_SOURCES_ONLY").ok().map(|s| s.split(',').map(|k| k.trim().to_string()).collect());
    let fetch = std::env::var("XDM_SOURCES_FETCH").map(|v| v != "0").unwrap_or(true);

    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(AppPaths { data_dir: dir.path().to_path_buf(), resource_dir: None }, RunMode::SelfTest(dir.path().join("r.json"))).unwrap();
    match std::env::var("XDM_YTDLP") {
        Ok(p) => {
            let mut s = core.settings();
            s.ytdlp_path = p;
            core.save_settings(s).unwrap();
        }
        Err(_) => {
            xdm_lib::ytdlp::install(&core).await.expect("install yt-dlp");
        }
    }
    let bin = xdm_lib::ytdlp::find(&core).expect("a yt-dlp program");
    let st = xdm_lib::ytdlp::status(&core).await;
    eprintln!("yt-dlp {:?} at {} · JavaScript runtime: {:?}", st.version, bin.display(), st.js_runtime);

    let done: HashSet<String> = std::fs::read_to_string(&out_path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| v["key"].as_str().map(String::from))
        .collect();
    if let Some(p) = out_path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let file = Arc::new(Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(&out_path).expect("open the results file")));
    let todo: Vec<Value> = sources
        .into_iter()
        .filter(|s| s["test"]["url"].is_string())
        .filter(|s| !done.contains(s["key"].as_str().unwrap_or("")))
        .filter(|s| only.as_ref().map(|o| o.contains(s["key"].as_str().unwrap_or(""))).unwrap_or(true))
        .collect();
    eprintln!("{} sources to check ({} already in {})", todo.len(), done.len(), out_path.display());

    let total = todo.len();
    let gate = Arc::new(tokio::sync::Semaphore::new(jobs.max(1)));
    let counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let scratch = dir.path().join("fetch");
    let mut tasks = vec![];
    for s in todo {
        let (core, gate, file, counter, bin, scratch) = (core.clone(), gate.clone(), file.clone(), counter.clone(), bin.clone(), scratch.clone());
        tasks.push(tokio::spawn(async move {
            let _permit = gate.acquire_owned().await.unwrap();
            let key = s["key"].as_str().unwrap_or("").to_string();
            let url = s["test"]["url"].as_str().unwrap_or("").to_string();
            let t = Instant::now();
            let mut rec = json!({"key": key, "name": s["name"], "url": url, "marked_broken": !s["working"].as_bool().unwrap_or(true), "test_skip": s["test"]["skip"], "account_site": !s["netrc"].is_null()});
            match tokio::time::timeout(Duration::from_secs(240), core.analyze(AnalyzeRequest { url: url.clone(), ..Default::default() })).await {
                Err(_) => {
                    rec["kind"] = json!("timeout");
                }
                Ok(a) => {
                    rec["kind"] = json!(a.kind);
                    rec["message"] = json!(a.message);
                    if let Some(p) = &a.playlist {
                        rec["entries"] = json!(p.entries.len());
                    }
                    if let Some(m) = &a.media {
                        rec["adapter"] = json!(m.adapter);
                        rec["variants"] = json!(m.variants.len());
                        rec["top"] = json!(m.variants.first().map(|v| v.label.clone()));
                        let usable = m.variants.iter().any(|v| v.video_outputs.iter().chain(v.audio_outputs.iter()).any(|o| o.available));
                        rec["usable"] = json!(usable);
                        let sel = m.variants.first().and_then(|v| v.inputs.first()).and_then(|i| i.format.clone());
                        if let (true, "ytdlp", Some(sel)) = (fetch, m.adapter.as_str(), sel) {
                            match first_bytes(&bin, &url, &single_stream(&sel), &scratch.join(&key)).await {
                                Ok(n) => rec["fetched"] = json!(n),
                                Err(e) => rec["fetch_error"] = json!(e),
                            }
                        }
                    }
                }
            }
            rec["secs"] = json!((t.elapsed().as_secs_f64() * 10.0).round() / 10.0);
            let n = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            let mut f = file.lock().unwrap();
            let _ = writeln!(f, "{rec}");
            let _ = f.flush();
            if n % 50 == 0 || n == total {
                eprintln!("{n}/{total} checked");
            }
        }));
    }
    for t in tasks {
        let _ = t.await;
    }
    eprintln!("Results: {}", out_path.display());
}
