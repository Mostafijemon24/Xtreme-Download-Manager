import { useState } from "react";
import { Download, FileQuestion, Film, FolderOpen, Magnet, Music, Pause, Play, Radar, ShieldAlert, Trash2, Upload, Users, X } from "lucide-react";
import { api, Detection, errText, fmtBytes, fmtDate, fmtSpeed, Snapshot, TorrentRow } from "./api";
import { Dialog, ICON, useToast } from "./common";
import { PageHead } from "./Views";

function host(u: string) {
  try {
    return new URL(u).host;
  } catch {
    return "";
  }
}

const TORRENT_STATE: Record<string, { label: string; cls: string }> = {
  initializing: { label: "Checking", cls: "processing" },
  downloading: { label: "Downloading", cls: "downloading" },
  seeding: { label: "Seeding", cls: "completed" },
  completed: { label: "Completed", cls: "completed" },
  paused: { label: "Paused", cls: "paused" },
  error: { label: "Error", cls: "failed" },
};

export function TorrentsView({ snap }: { snap: Snapshot }) {
  const toast = useToast();
  const [source, setSource] = useState("");
  const [busy, setBusy] = useState(false);
  const [removing, setRemoving] = useState<TorrentRow | null>(null);
  const [alsoFiles, setAlsoFiles] = useState(false);
  const add = async () => {
    if (!source.trim()) return;
    setBusy(true);
    try {
      await api.torrentAdd(source.trim());
      toast("ok", "Torrent added");
      setSource("");
    } catch (e) {
      toast("bad", errText(e));
    }
    setBusy(false);
  };
  const run = (f: () => Promise<unknown>) => f().catch((e) => toast("bad", errText(e)));
  return (
    <div className="page" data-testid="view-torrents">
      <PageHead icon={<Magnet />} title="Torrents" sub="Magnet links and .torrent files, downloaded with a real BitTorrent engine. Only download and share content you're allowed to." />
      <div className="card" style={{ marginBottom: 12 }}>
        <div className="row">
          <input className="input mono grow" placeholder="magnet:?xt=urn:btih:…  or  https://…/file.torrent" value={source} onChange={(e) => setSource(e.target.value)} onKeyDown={(e) => e.key === "Enter" && add()} data-testid="torrent-input" />
          <button className="btn primary" disabled={busy || !source.trim()} onClick={add}><Download {...ICON} />Add torrent</button>
        </div>
        <div className="hint" style={{ marginTop: 8 }}>Clicking a magnet link in your browser also opens it here (browser extension). To share a file you own, open it in your downloads, then Magnet link → Share.</div>
      </div>
      <div className="card">
        <div className="list" data-testid="torrent-list">
          {snap.torrents.length === 0 && <div className="hint">No torrents yet.</div>}
          {snap.torrents.map((t) => {
            const p = t.total_bytes ? t.progress_bytes / t.total_bytes : 0;
            const st = TORRENT_STATE[t.state] ?? { label: t.state, cls: "" };
            return (
              <div className="list-row" key={t.id} data-testid={`torrent-${t.id}`} data-state={t.state}>
                <div className="iconbox"><Magnet {...ICON} /></div>
                <div className="grow" style={{ minWidth: 0 }}>
                  <div className="row"><b style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{t.name}</b><span className={`status ${st.cls}`}>{st.label}</span></div>
                  <div className="prog" style={{ margin: "6px 0" }}><div className={`bar ${p >= 1 ? "done" : t.state === "paused" ? "paused" : ""}`}><i style={{ width: `${(p * 100).toFixed(1)}%` }} /></div><span className="pct">{Math.floor(p * 100)}%</span></div>
                  <div className="tiny muted">
                    {fmtBytes(t.progress_bytes)} of {fmtBytes(t.total_bytes)} · ↓ {fmtSpeed(t.down_bps)} · ↑ {fmtSpeed(t.up_bps)} · <Users size={11} strokeWidth={1.75} style={{ verticalAlign: -1 }} /> {t.peers_live} connected ({t.peers_seen} seen) · uploaded {fmtBytes(t.uploaded_bytes)}
                    {t.error ? <span style={{ color: "var(--danger)" }}> · {t.error}</span> : null}
                  </div>
                  <div className="tiny muted mono" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{t.info_hash} → {t.output_dir}</div>
                </div>
                {t.state === "paused" ? (
                  <button className="btn sm" onClick={() => run(() => api.torrentResume(t.id))}><Play size={14} strokeWidth={1.75} />Resume</button>
                ) : (
                  <button className="btn sm" onClick={() => run(() => api.torrentPause(t.id))}>{t.seeding ? <><Upload size={14} strokeWidth={1.75} />Stop sharing</> : <><Pause size={14} strokeWidth={1.75} />Pause</>}</button>
                )}
                <button className="btn ghost icon sm" title="Show folder" aria-label="Show folder" onClick={() => run(() => api.revealPath(t.output_dir))}><FolderOpen size={14} strokeWidth={1.75} /></button>
                <button className="btn ghost icon sm" title="Remove" aria-label="Remove" onClick={() => { setAlsoFiles(false); setRemoving(t); }}><Trash2 size={14} strokeWidth={1.75} /></button>
              </div>
            );
          })}
        </div>
      </div>
      {removing && (
        <Dialog title="Remove torrent" icon={<Trash2 size={18} strokeWidth={1.75} />} onClose={() => setRemoving(null)}
          footer={<><button className="btn" onClick={() => setRemoving(null)}>Cancel</button><button className="btn danger solid" onClick={() => { const t = removing; setRemoving(null); run(() => api.torrentRemove(t.id, alsoFiles)); }}>Remove</button></>}>
          <div>Remove <b>{removing.name}</b> from XDM?</div>
          {!removing.seeding && <label className="check"><input type="checkbox" checked={alsoFiles} onChange={(e) => setAlsoFiles(e.target.checked)} />Also delete its downloaded files</label>}
          {removing.seeding && <div className="hint">Your original file stays where it is.</div>}
        </Dialog>
      )}
    </div>
  );
}

export function DetectedView({ snap, onDownload }: { snap: Snapshot; onDownload: (d: Detection) => void }) {
  const toast = useToast();
  const list = snap.detections;
  return (
    <div className="page" data-testid="view-detected">
      <PageHead icon={<Radar />} title="Detected Media" sub="Videos, audio and files the XDM browser extension found on pages you visited. Nothing downloads until you choose.">
        <button className="btn" disabled={!list.length} onClick={() => api.detectionsClear().catch((e) => toast("bad", errText(e)))}><X {...ICON} />Clear list</button>
      </PageHead>
      <div className="card">
        <div className="list" data-testid="detected-list">
          {list.length === 0 && <div className="hint">Nothing detected yet. With the XDM extension installed, play or open a video, audio or file link in your browser and it appears here. Sites such as YouTube play video in pieces the extension can't pick up; for those, use “Send current page to XDM” in the extension's menu or paste the page address into Add URL, and the yt-dlp engine reads it. DRM-protected media (for example Netflix) shows as protected and can't be downloaded.</div>}
          {list.map((d) => (
            <div className="list-row" key={d.url} data-testid="detected-row">
              <div className="iconbox">{d.kind === "audio" ? <Music {...ICON} /> : d.kind === "video" ? <Film {...ICON} /> : d.url.startsWith("magnet:") ? <Magnet {...ICON} /> : <FileQuestion {...ICON} />}</div>
              <div className="grow" style={{ minWidth: 0 }}>
                <div style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}><b>{d.label || d.page_title || host(d.url)}</b></div>
                <div className="tiny muted" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                  {host(d.page_url) || host(d.url)} · {d.mime || d.kind}{d.size ? ` · ${fmtBytes(d.size)}` : ""} · {fmtDate(d.at)}{d.browser ? ` · ${d.browser}` : ""}
                </div>
              </div>
              {d.protected ? (
                <span className="badge bad" title="This media is protected (DRM) and can't be downloaded."><ShieldAlert />Protected</span>
              ) : (
                <button className="btn primary sm" data-testid="detected-download" onClick={() => onDownload(d)}><Download size={14} strokeWidth={1.75} />Download…</button>
              )}
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
