//! Torrents: magnet links and .torrent files downloaded with a real BitTorrent engine
//! (librqbit), with progress, peers, pause/resume and optional seeding of the person's
//! own files. The engine starts only when a torrent is first used, so XDM makes no
//! BitTorrent network traffic otherwise.

use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, ListenerMode, ListenerOptions, Session, SessionOptions};
use serde::Serialize;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::OnceCell;

#[derive(Serialize, Clone, Debug, Default)]
pub struct TorrentRow {
    pub id: usize,
    pub name: String,
    pub info_hash: String,
    /// initializing | downloading | seeding | completed | paused | error
    pub state: String,
    pub progress_bytes: u64,
    pub total_bytes: u64,
    pub uploaded_bytes: u64,
    pub down_bps: f64,
    pub up_bps: f64,
    pub peers_live: u64,
    pub peers_seen: u64,
    pub error: Option<String>,
    pub output_dir: String,
    pub source: String,
    pub seeding: bool,
}

pub struct TorrentManager {
    session: OnceCell<Arc<Session>>,
    data_dir: PathBuf,
    /// Local-only mode for tests: no DHT, no trackers, loopback listener.
    local_only: bool,
    meta: Mutex<std::collections::HashMap<usize, (String, String, bool)>>,
}

/// Is this a magnet URI with a BitTorrent info hash?
pub fn is_magnet(s: &str) -> bool {
    let l = s.trim().to_ascii_lowercase();
    l.starts_with("magnet:?") && (l.contains("xt=urn:btih:") || l.contains("xt=urn:btmh:"))
}

impl TorrentManager {
    pub fn new(data_dir: &Path, local_only: bool) -> Self {
        TorrentManager { session: OnceCell::new(), data_dir: data_dir.to_path_buf(), local_only, meta: Mutex::new(Default::default()) }
    }

    pub fn started(&self) -> bool {
        self.session.get().is_some()
    }

    async fn session(&self, default_dir: &Path) -> Result<Arc<Session>, String> {
        let dir = default_dir.to_path_buf();
        let local = self.local_only;
        let _ = &self.data_dir;
        self.session
            .get_or_try_init(|| async move {
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let opts = SessionOptions {
                    dht: if local { None } else { Some(DhtSessionConfig { persistence: None, ..Default::default() }) },
                    disable_trackers: local,
                    disable_local_service_discovery: local,
                    fastresume: false,
                    persistence: None,
                    listen: Some(ListenerOptions {
                        mode: ListenerMode::TcpOnly,
                        listen_addr: if local { "127.0.0.1:0".parse().unwrap() } else { "0.0.0.0:0".parse().unwrap() },
                        enable_upnp_port_forwarding: false,
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                Session::new_with_opts(dir, opts).await.map_err(|e| format!("The torrent engine couldn't start: {e:#}"))
            })
            .await
            .cloned()
    }

    pub fn listen_addr(&self) -> Option<SocketAddr> {
        self.session.get().and_then(|s| s.listen_addr())
    }

    /// Add a magnet link, a .torrent file's bytes, or a local .torrent path.
    pub async fn add(&self, source: &str, torrent_bytes: Option<Vec<u8>>, output_dir: &Path, initial_peers: Vec<SocketAddr>, seeding: bool) -> Result<usize, String> {
        let s = self.session(output_dir).await?;
        let add = match torrent_bytes {
            Some(b) => AddTorrent::TorrentFileBytes(b.into()),
            None if is_magnet(source) => AddTorrent::from_url(source.trim()),
            None => {
                let p = Path::new(source);
                if p.is_file() {
                    AddTorrent::TorrentFileBytes(std::fs::read(p).map_err(|e| e.to_string())?.into())
                } else {
                    return Err("That isn't a magnet link or a .torrent file.".into());
                }
            }
        };
        std::fs::create_dir_all(output_dir).map_err(|e| e.to_string())?;
        let opts = AddTorrentOptions {
            output_folder: Some(output_dir.to_string_lossy().into()),
            overwrite: true,
            initial_peers: if initial_peers.is_empty() { None } else { Some(initial_peers) },
            disable_trackers: self.local_only,
            ..Default::default()
        };
        let res = s.add_torrent(add, Some(opts)).await.map_err(|e| format!("The torrent couldn't be added: {e:#}"))?;
        let (id, _h) = match res {
            AddTorrentResponse::Added(id, h) | AddTorrentResponse::AlreadyManaged(id, h) => (id, h),
            AddTorrentResponse::ListOnly(_) => return Err("The torrent was only listed, not added.".into()),
        };
        self.meta.lock().unwrap().insert(id, (source.chars().take(500).collect(), output_dir.to_string_lossy().into(), seeding));
        Ok(id)
    }

    pub fn list(&self) -> Vec<TorrentRow> {
        let Some(s) = self.session.get() else { return vec![] };
        let meta = self.meta.lock().unwrap().clone();
        let handles: Vec<(usize, Arc<librqbit::ManagedTorrent>)> = s.with_torrents(|iter| iter.map(|(id, h)| (id, h.clone())).collect());
        let mut out = vec![];
        {
            for (id, h) in handles {
                let v = serde_json::to_value(h.stats()).unwrap_or_default();
                let num = |p: &str| v.pointer(p).and_then(|x| x.as_u64()).unwrap_or(0);
                let mib = |p: &str| v.pointer(p).and_then(|x| x.as_f64()).unwrap_or(0.0) * 1024.0 * 1024.0;
                let finished = v["finished"].as_bool().unwrap_or(false);
                let st = v["state"].as_str().unwrap_or("");
                let (source, out_dir, seeding) = meta.get(&id).cloned().unwrap_or_default();
                let state = match st {
                    "paused" => "paused",
                    "error" => "error",
                    "initializing" => "initializing",
                    _ if finished && seeding => "seeding",
                    _ if finished => "completed",
                    _ => "downloading",
                };
                out.push(TorrentRow {
                    id,
                    name: h.name().unwrap_or_else(|| "Fetching torrent details…".into()),
                    info_hash: h.info_hash().as_string(),
                    state: state.into(),
                    progress_bytes: num("/progress_bytes"),
                    total_bytes: num("/total_bytes"),
                    uploaded_bytes: num("/uploaded_bytes"),
                    down_bps: mib("/live/download_speed/mbps"),
                    up_bps: mib("/live/upload_speed/mbps"),
                    peers_live: num("/live/snapshot/peer_stats/live"),
                    peers_seen: num("/live/snapshot/peer_stats/seen"),
                    error: v["error"].as_str().map(String::from),
                    output_dir: out_dir,
                    source,
                    seeding,
                });
            }
        }
        out.sort_by_key(|r| std::cmp::Reverse(r.id));
        out
    }

    pub async fn pause(&self, id: usize) -> Result<(), String> {
        let s = self.session.get().ok_or("No torrents are running.")?;
        let h = s.get(id.into()).ok_or("Torrent not found")?;
        s.pause(&h).await.map_err(|e| e.to_string())
    }

    pub async fn resume(&self, id: usize) -> Result<(), String> {
        let s = self.session.get().ok_or("No torrents are running.")?;
        let h = s.get(id.into()).ok_or("Torrent not found")?;
        s.unpause(&h).await.map_err(|e| e.to_string())
    }

    /// Remove from XDM; files are only deleted when the person asked for it.
    pub async fn remove(&self, id: usize, delete_files: bool) -> Result<(), String> {
        let s = self.session.get().ok_or("No torrents are running.")?;
        s.delete(id.into(), delete_files).await.map_err(|e| e.to_string())?;
        self.meta.lock().unwrap().remove(&id);
        Ok(())
    }

    pub async fn wait_complete(&self, id: usize) -> Result<(), String> {
        let s = self.session.get().ok_or("No torrents are running.")?;
        let h = s.get(id.into()).ok_or("Torrent not found")?;
        h.wait_until_completed().await.map_err(|e| e.to_string())
    }

    pub async fn shutdown(&self) {
        if let Some(s) = self.session.get() {
            s.stop().await;
        }
    }
}

/// Default folder for torrent downloads.
pub fn default_dir(base: &str) -> PathBuf {
    PathBuf::from(base).join("Torrents")
}

impl crate::core::Core {
    /// Magnet link, .torrent address or local .torrent file → torrent engine.
    pub async fn add_torrent_source(self: &std::sync::Arc<Self>, source: &str) -> Result<usize, String> {
        let source = source.trim();
        let dir = default_dir(&self.settings().download_dir);
        if is_magnet(source) {
            return self.torrents.add(source, None, &dir, vec![], false).await;
        }
        if source.starts_with("http://") || source.starts_with("https://") {
            use futures_util::StreamExt;
            let resp = self.net.client_for(None).get(source).send().await.map_err(|e| crate::engine::friendly_reqwest_error(&e))?;
            if !resp.status().is_success() {
                return Err(crate::engine::friendly_status(resp.status().as_u16()));
            }
            let mut body = vec![];
            let mut st = resp.bytes_stream();
            while let Some(c) = st.next().await {
                body.extend_from_slice(&c.map_err(|e| crate::engine::friendly_reqwest_error(&e))?);
                if body.len() > 20 << 20 {
                    return Err("That .torrent file is too large to be real.".into());
                }
            }
            if crate::util::looks_like_html(&body) || crate::torrent::decode(&body).is_none() {
                return Err("That address didn't return a .torrent file (it sent a web page or other data).".into());
            }
            return self.torrents.add(source, Some(body), &dir, vec![], false).await;
        }
        self.torrents.add(source, None, &dir, vec![], false).await
    }

    /// Seed a finished download: build its torrent (verified) and hand it to the engine,
    /// which checks the existing file and then shares it.
    pub async fn seed_download(self: &std::sync::Arc<Self>, id: i64, authorized: bool) -> Result<usize, String> {
        let info = match self.get(id).and_then(|d| d.torrent_path.clone()) {
            Some(p) if std::path::Path::new(&p).exists() => p,
            _ => self.create_magnet(id, authorized).await?.torrent_path,
        };
        if !authorized {
            return Err("Confirm that you own this file or have permission to share it before seeding.".into());
        }
        let d = self.get(id).ok_or("Download not found")?;
        let bytes = std::fs::read(&info).map_err(|e| e.to_string())?;
        self.torrents.add(&d.magnet.clone().unwrap_or_default(), Some(bytes), std::path::Path::new(&d.save_dir), vec![], true).await
    }
}
