import React, { useEffect, useMemo, useState } from "react";
import {
  ArrowDownToLine, ExternalLink, Upload, Copy, Download as DlIcon, FolderOpen, Link2, ListOrdered, Magnet, MoreHorizontal, Pause, Pencil, Play, RotateCcw, Trash2, Activity, Info, Network, ShieldCheck, FileDown, AlertCircle, CheckCircle2,
} from "lucide-react";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { ask, save } from "@tauri-apps/plugin-dialog";
import { api, Download, errText, fmtBytes, fmtDate, fmtEta, fmtSpeed, progressOf, Queue, TorrentInfo } from "./api";
import { Dialog, FileIcon, ICON, Menu, MenuItem, NetIcon, StatusPill, typeLabel, useToast } from "./common";

function shortDir(p: string) {
  const parts = p.split(/[\\/]/).filter(Boolean);
  return parts.length > 2 ? `…/${parts.slice(-2).join("/")}` : p;
}

function host(u: string) {
  try {
    return new URL(u).host;
  } catch {
    return "";
  }
}

export function DownloadTable({ items, selected, onSelect, queues, ifaceKinds, onAdd }: { items: Download[]; selected: number | null; onSelect: (id: number | null) => void; queues: Queue[]; ifaceKinds: Record<string, string>; onAdd: () => void }) {
  const toast = useToast();
  const [menu, setMenu] = useState<{ x: number; y: number; d: Download } | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<Download | null>(null);
  const [renaming, setRenaming] = useState<Download | null>(null);

  const act = async (f: () => Promise<unknown>, ok?: string) => {
    try {
      await f();
      if (ok) toast("ok", ok);
    } catch (e) {
      toast("bad", errText(e));
    }
  };

  // Programs and installers are only opened after an explicit confirmation.
  const openFile = async (d: Download) => {
    if (["application"].includes(d.category) || /\.(sh|command|bat|cmd|ps1|exe|msi|app|pkg|dmg|jar|appimage)$/i.test(d.file_name)) {
      const ok = await ask(`“${d.file_name}” is a program or installer. Only open it if you trust where it came from.`, { title: "Open program?", kind: "warning", okLabel: "Open", cancelLabel: "Cancel" });
      if (!ok) return;
    }
    act(() => api.openFile(d.id));
  };

  const menuItems = (d: Download): MenuItem[] => {
    const running = ["downloading", "processing", "verifying"].includes(d.status);
    const items: MenuItem[] = [];
    if (running || d.status === "queued") items.push({ label: "Pause", icon: <Pause {...ICON} />, onClick: () => act(() => api.pause(d.id)), testId: "menu-pause" });
    if (d.status === "paused") items.push({ label: "Resume", icon: <Play {...ICON} />, onClick: () => act(() => api.start(d.id)), testId: "menu-resume" });
    if (d.status === "failed") items.push({ label: "Retry", icon: <RotateCcw {...ICON} />, onClick: () => act(() => api.start(d.id)) });
    if (d.status === "completed") {
      items.push({ label: "Open", icon: <ExternalLink {...ICON} />, onClick: () => openFile(d), testId: "menu-open" });
      items.push({ label: "Show in folder", icon: <FolderOpen {...ICON} />, onClick: () => act(() => api.reveal(d.id)) });
    }
    items.push({ label: "Copy link", icon: <Link2 {...ICON} />, onClick: () => act(() => writeText(d.url), "Link copied") });
    if (d.magnet) items.push({ label: "Copy magnet link", icon: <Magnet {...ICON} />, onClick: () => act(() => writeText(d.magnet!), "Magnet link copied") });
    items.push({ label: "Rename…", icon: <Pencil {...ICON} />, disabled: running, onClick: () => setRenaming(d) });
    items.push({ sep: true, label: "" });
    for (const q of queues) {
      items.push({ label: d.queue_id === q.id ? `In “${q.name}”` : `Move to “${q.name}”`, icon: <ListOrdered {...ICON} />, disabled: d.queue_id === q.id || d.status === "completed", onClick: () => act(() => api.setQueue(d.id, q.id), `Moved to ${q.name}`) });
    }
    if (d.queue_id) items.push({ label: "Remove from queue", icon: <ListOrdered {...ICON} />, onClick: () => act(() => api.setQueue(d.id, null)) });
    items.push({ sep: true, label: "" });
    items.push({ label: "Delete…", icon: <Trash2 {...ICON} />, danger: true, onClick: () => setConfirmDelete(d), testId: "menu-delete" });
    return items;
  };

  if (items.length === 0) {
    return (
      <div className="empty">
        <div>
          <div className="big"><ArrowDownToLine size={24} strokeWidth={1.75} /></div>
          <h3>Nothing here yet</h3>
          <div className="small" style={{ marginBottom: 16 }}>Add a link, paste one from the clipboard, or send it from your browser.</div>
          <button className="btn primary" onClick={onAdd}><Link2 {...ICON} />Add URL</button>
        </div>
      </div>
    );
  }

  return (
    <>
      <div className="table-wrap">
        <table className="dl" data-testid="download-table">
          <colgroup>
            <col className="c-name" /><col className="c-type" /><col className="c-size" /><col className="c-prog" /><col className="c-speed" /><col className="c-eta" /><col className="c-status" /><col className="c-net" /><col className="c-act" />
          </colgroup>
          <thead>
            <tr><th>Name</th><th>Type</th><th>Size</th><th>Progress</th><th>Speed</th><th>Time left</th><th>Status</th><th>Network</th><th /></tr>
          </thead>
          <tbody>
            {items.map((d) => {
              const p = progressOf(d);
              const cls = d.status === "completed" ? "done" : d.status === "paused" || d.status === "queued" ? "paused" : d.status === "failed" ? "failed" : d.status === "processing" || d.status === "verifying" ? "processing" : "";
              const nets = d.networks.length ? d.networks : [];
              return (
                <tr
                  key={d.id}
                  className={selected === d.id ? "sel" : ""}
                  data-testid={`row-${d.id}`}
                  data-status={d.status}
                  onClick={() => onSelect(d.id)}
                  onDoubleClick={() => d.status === "completed" && openFile(d)}
                  onContextMenu={(e) => { e.preventDefault(); onSelect(d.id); setMenu({ x: e.clientX, y: e.clientY, d }); }}
                >
                  <td data-col="name">
                    <div className="name-cell">
                      <FileIcon category={d.category} />
                      <div className="name-text">
                        <span className="n" title={d.file_name}>{d.file_name}</span>
                        <span className="h" title={`${d.url}\n→ ${d.save_dir}`}>{d.error ? d.error : d.note && d.status !== "completed" ? d.note : <>{host(d.url)} <span className="muted">→ {shortDir(d.save_dir)}</span></>}</span>
                      </div>
                    </div>
                  </td>
                  <td data-col="type">{typeLabel(d)}</td>
                  <td data-col="size">{fmtBytes(d.size)}</td>
                  <td data-col="prog">
                    <div className="prog" title={`${fmtBytes(d.downloaded)} of ${fmtBytes(d.size)}`}>
                      <div className={`bar ${cls}`}><i style={{ width: `${(p * 100).toFixed(1)}%` }} /></div>
                      <span className="pct">{d.size || d.status === "completed" || d.stage_progress != null ? `${Math.floor(p * 100)}%` : fmtBytes(d.downloaded)}</span>
                    </div>
                  </td>
                  <td data-col="speed">{d.status === "downloading" || d.status === "processing" ? fmtSpeed(d.speed) : "—"}</td>
                  <td data-col="eta">{d.status === "downloading" ? fmtEta(d.eta_secs) : "—"}</td>
                  <td data-col="status"><StatusPill d={d} /></td>
                  <td data-col="net">
                    {nets.length ? (
                      <span className="netcell" title={nets.join(", ")}>
                        {nets.slice(0, 2).map((n) => <NetIcon key={n} kind={ifaceKinds[n] ?? "other"} />)}
                        {nets.length > 1 ? "Hybrid" : ifaceKinds[nets[0]] === "wifi" ? "Wi-Fi" : ifaceKinds[nets[0]] === "mobile" ? "Mobile" : ifaceKinds[nets[0]] === "ethernet" ? "Ethernet" : nets[0]}
                      </span>
                    ) : <span className="muted">—</span>}
                  </td>
                  <td data-col="act">
                    <button className="btn ghost icon sm" title="Actions" aria-label="Actions" data-testid={`actions-${d.id}`} onClick={(e) => { e.stopPropagation(); onSelect(d.id); const r = (e.currentTarget as HTMLElement).getBoundingClientRect(); setMenu({ x: Math.max(8, r.right - 220), y: r.bottom + 4, d }); }}>
                      <MoreHorizontal {...ICON} />
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      {menu && <Menu x={menu.x} y={menu.y} items={menuItems(menu.d)} onClose={() => setMenu(null)} />}
      {confirmDelete && <DeleteDialog d={confirmDelete} onClose={() => setConfirmDelete(null)} onDone={() => { if (selected === confirmDelete.id) onSelect(null); }} />}
      {renaming && <RenameDialog d={renaming} onClose={() => setRenaming(null)} />}
    </>
  );
}

export function DeleteDialog({ d, onClose, onDone }: { d: Download; onClose: () => void; onDone: () => void }) {
  const toast = useToast();
  const [alsoFile, setAlsoFile] = useState(false);
  return (
    <Dialog title="Delete download" icon={<Trash2 size={18} strokeWidth={1.75} />} onClose={onClose}
      footer={<>
        <button className="btn" onClick={onClose}>Cancel</button>
        <button className="btn danger solid" data-testid="confirm-delete" onClick={async () => {
          try { await api.remove(d.id, alsoFile); toast("ok", "Deleted"); onDone(); } catch (e) { toast("bad", errText(e)); }
          onClose();
        }}>Delete</button>
      </>}>
      <div>Remove <b>{d.file_name}</b> from the list?</div>
      {d.status === "completed" ? (
        <label className="check"><input type="checkbox" checked={alsoFile} onChange={(e) => setAlsoFile(e.target.checked)} />Also delete the file from the disk</label>
      ) : <div className="hint">The partly downloaded data will be removed.</div>}
    </Dialog>
  );
}

function RenameDialog({ d, onClose }: { d: Download; onClose: () => void }) {
  const toast = useToast();
  const [name, setName] = useState(d.file_name);
  const submit = async () => {
    try { await api.rename(d.id, name); toast("ok", "Renamed"); onClose(); } catch (e) { toast("bad", errText(e)); }
  };
  return (
    <Dialog title="Rename" icon={<Pencil size={18} strokeWidth={1.75} />} onClose={onClose}
      footer={<><button className="btn" onClick={onClose}>Cancel</button><button className="btn primary" onClick={submit}>Rename</button></>}>
      <input className="input" autoFocus value={name} onChange={(e) => setName(e.target.value)} onKeyDown={(e) => e.key === "Enter" && submit()} />
      <div className="hint">The extension shows the file's real format; changing it doesn't convert the file.</div>
    </Dialog>
  );
}

export function DetailsPanel({ d, ifaceKinds }: { d: Download; ifaceKinds: Record<string, string> }) {
  const [tab, setTab] = useState<"progress" | "info" | "network" | "magnet">("progress");
  const [usage, setUsage] = useState<{ iface: string; kind: string; bytes: number }[]>([]);
  useEffect(() => {
    let live = true;
    const load = () => api.detail(d.id).then((r) => live && setUsage(r.net_usage)).catch(() => {});
    load();
    const t = setInterval(load, 2000);
    return () => { live = false; clearInterval(t); };
  }, [d.id]);

  const total = d.size ?? 0;
  return (
    <div className="details" data-testid="details">
      <div className="details-head">
        <div className="tabs">
          <button className={`tab ${tab === "progress" ? "on" : ""}`} onClick={() => setTab("progress")}><Activity size={14} strokeWidth={1.75} />Progress</button>
          <button className={`tab ${tab === "info" ? "on" : ""}`} onClick={() => setTab("info")}><Info size={14} strokeWidth={1.75} />File info</button>
          <button className={`tab ${tab === "network" ? "on" : ""}`} onClick={() => setTab("network")}><Network size={14} strokeWidth={1.75} />Network</button>
          <button className={`tab ${tab === "magnet" ? "on" : ""}`} data-testid="tab-magnet" onClick={() => setTab("magnet")}><Magnet size={14} strokeWidth={1.75} />Magnet link</button>
        </div>
        <div className="grow" />
        <span className="small muted" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", maxWidth: 360 }}>{d.file_name}</span>
      </div>
      <div className="details-body">
        {tab === "progress" && (
          <>
            <div className="metrics">
              <div className="metric"><div className="k">Downloaded</div><div className="v">{fmtBytes(d.downloaded)}</div></div>
              <div className="metric"><div className="k">Speed</div><div className="v">{d.status === "downloading" ? fmtSpeed(d.speed) : "—"}</div></div>
              <div className="metric"><div className="k">Average</div><div className="v">{fmtSpeed(d.avg_speed)}</div></div>
              <div className="metric"><div className="k">Peak</div><div className="v">{fmtSpeed(d.peak_speed)}</div></div>
              <div className="metric"><div className="k">Time left</div><div className="v">{d.status === "downloading" ? fmtEta(d.eta_secs) : "—"}</div></div>
              <div className="metric"><div className="k">Connections</div><div className="v">{d.active_segments} / {d.connections}</div></div>
            </div>
            {d.stage && <div className="small muted" style={{ marginBottom: 8 }}>Stage: {d.stage}{d.stage_progress != null ? ` · ${Math.floor(d.stage_progress * 100)}%` : ""}</div>}
            {total > 0 && d.segments.length > 0 ? (
              <>
                <div className="segmap" title="Each block is one part of the file; blue parts are being downloaded now">
                  {d.segments.map((s) => {
                    const len = s.end + 1 - s.start;
                    const done = Math.min(s.pos, len);
                    return (
                      <React.Fragment key={s.idx}>
                        <i className={done >= len ? "done" : "busy"} style={{ left: `${(s.start / total) * 100}%`, width: `${(done / total) * 100}%` }} />
                      </React.Fragment>
                    );
                  })}
                </div>
                <div className="seglist">
                  {d.segments.slice(0, 32).map((s) => {
                    const len = s.end + 1 - s.start;
                    return <span key={s.idx}>#{s.idx + 1} {Math.floor((Math.min(s.pos, len) / len) * 100)}% · {fmtBytes(len)}{s.iface ? ` · ${s.iface}` : ""}</span>;
                  })}
                </div>
              </>
            ) : (
              <div className="hint">{d.resumable === false && d.status !== "completed" && d.downloaded > 0 ? "This server doesn't support multi-part downloads, so one connection is used." : "Part-by-part progress appears here while the file downloads."}</div>
            )}
            {d.error && <div className="notice bad" style={{ marginTop: 12 }}><AlertCircle {...ICON} /><div>{d.error}</div></div>}
            {d.note && <div className="notice info" style={{ marginTop: 12 }}><Info {...ICON} /><div>{d.note}</div></div>}
          </>
        )}
        {tab === "info" && (
          <dl className="kv selectable">
            <dt>Address</dt><dd className="mono">{d.url}</dd>
            {d.final_url && d.final_url !== d.url && (<><dt>Final address</dt><dd className="mono">{d.final_url}</dd></>)}
            <dt>Source</dt><dd className="mono">{d.url}</dd>
            <dt>Saved to</dt><dd className="mono">{d.save_dir}/{d.file_name}</dd>
            <dt>Type</dt><dd>{d.mime ?? "—"} · {d.category}</dd>
            <dt>Size</dt><dd>{fmtBytes(d.size)}{d.size ? ` (${d.size.toLocaleString()} bytes)` : ""}</dd>
            <dt>Verification</dt><dd>{verificationText(d.verification)}</dd>
            <dt>SHA-256</dt><dd className="mono">{d.sha256 ?? "—"}</dd>
            <dt>Resume support</dt><dd>{d.resumable ? "Yes — multi-part and resumable" : "No — single connection"}</dd>
            <dt>Added</dt><dd>{fmtDate(d.created_at)}</dd>
            <dt>Completed</dt><dd>{fmtDate(d.completed_at)}</dd>
            <dt>Source</dt><dd>{d.source ?? "Added in XDM"}</dd>
            <dt>Time spent</dt><dd>{(d.elapsed_ms / 1000).toFixed(1)} s</dd>
          </dl>
        )}
        {tab === "network" && (
          <div className="stack">
            {usage.length === 0 ? <div className="hint">No network data recorded for this download yet.</div> : (
              <div className="list">
                {usage.map((u) => (
                  <div className="list-row" key={u.iface + u.kind}>
                    <div className="iconbox"><NetIcon kind={u.kind} size={16} /></div>
                    <div className="grow"><div>{u.kind === "wifi" ? "Wi-Fi" : u.kind === "mobile" ? "Mobile data" : u.kind === "ethernet" ? "Ethernet" : "Network"}</div><div className="tiny muted">{u.iface}</div></div>
                    <div className="mono">{fmtBytes(u.bytes)}</div>
                  </div>
                ))}
              </div>
            )}
            <div className="hint">Measured bytes received through each network. In Hybrid mode each part of the file is fetched over a different connection, so the totals show the real split.{Object.keys(ifaceKinds).length ? "" : ""}</div>
          </div>
        )}
        {tab === "magnet" && <MagnetPanel d={d} />}
      </div>
    </div>
  );
}

function verificationText(v: string) {
  return ({ pending: "Not verified yet", verified: "Size and SHA-256 checked", media_ok: "Size, SHA-256 and playable media checked", size_ok: "Size checked", failed: "Verification failed" } as Record<string, string>)[v] ?? v;
}

function MagnetPanel({ d }: { d: Download }) {
  const toast = useToast();
  const [authorized, setAuthorized] = useState(false);
  const [busy, setBusy] = useState(false);
  const [info, setInfo] = useState<TorrentInfo | null>(null);
  const magnet = info?.magnet ?? d.magnet;
  if (d.status !== "completed") {
    return <div className="notice"><Magnet {...ICON} /><div>A magnet link identifies a finished file by its content. It can be created once this download has completed and been verified.</div></div>;
  }
  return (
    <div className="stack">
      {magnet ? (
        <>
          <div className="row">
            <input className="input mono grow" readOnly value={magnet} data-testid="magnet-value" />
            <button className="btn" onClick={() => writeText(magnet).then(() => toast("ok", "Magnet link copied"))}><Copy {...ICON} />Copy</button>
            <button className="btn" onClick={async () => {
              const dest = await save({ defaultPath: `${d.file_name}.torrent`, filters: [{ name: "Torrent", extensions: ["torrent"] }] });
              if (dest) api.exportTorrent(d.id, dest).then((p) => toast("ok", `Saved ${p}`)).catch((e) => toast("bad", errText(e)));
            }}><FileDown {...ICON} />Export .torrent</button>
          </div>
          <dl className="kv selectable">
            <dt>Info hash</dt><dd className="mono">{info?.info_hash ?? d.info_hash}</dd>
            {info && (<><dt>Pieces</dt><dd>{info.pieces} × {fmtBytes(info.piece_length)}</dd></>)}
          </dl>
          <div className="notice"><ShieldCheck {...ICON} /><div>This link only describes the file. Nobody can download it unless someone shares (seeds) it. XDM shares only when you press Share, and you can stop at any time in Torrents.</div></div>
          <div><button className="btn" data-testid="magnet-seed" onClick={() => api.torrentSeed(d.id, true).then(() => toast("ok", "Sharing started — see Torrents")).catch((e) => toast("bad", errText(e)))}><Upload {...ICON} />Share (seed) this file</button></div>
        </>
      ) : (
        <>
          <div className="hint">Create a magnet link and .torrent file for this file so you can share it with a torrent app. Only do this for files you own or have permission to share.</div>
          <label className="check"><input type="checkbox" data-testid="magnet-authorize" checked={authorized} onChange={(e) => setAuthorized(e.target.checked)} />I own this file or have permission to share it.</label>
          <div><button className="btn primary" disabled={!authorized || busy} data-testid="magnet-create" onClick={async () => {
            setBusy(true);
            try { setInfo(await api.createMagnet(d.id, true)); toast("ok", "Magnet link created"); } catch (e) { toast("bad", errText(e)); }
            setBusy(false);
          }}><Magnet {...ICON} />{busy ? "Hashing the file…" : "Create magnet link"}</button></div>
        </>
      )}
    </div>
  );
}

export function useFiltered(all: Download[], view: string, query: string) {
  return useMemo(() => {
    const q = query.trim().toLowerCase();
    let v = all;
    const active = (d: Download) => ["downloading", "processing", "verifying"].includes(d.status);
    switch (view) {
      case "downloading": v = v.filter((d) => active(d)); break;
      case "completed": v = v.filter((d) => d.status === "completed"); break;
      case "paused": v = v.filter((d) => d.status === "paused"); break;
      case "queued": v = v.filter((d) => d.status === "queued" || d.status === "paused"); break;
      case "other": v = v.filter((d) => d.category === "other"); break;
      case "failed": v = v.filter((d) => d.status === "failed"); break;
      case "video": case "audio": case "document": case "image": case "archive": case "application": v = v.filter((d) => d.category === view); break;
    }
    if (q) v = v.filter((d) => d.file_name.toLowerCase().includes(q) || d.url.toLowerCase().includes(q));
    return [...v].sort((a, b) => b.id - a.id);
  }, [all, view, query]);
}

export const EmptyIcons = { DlIcon, CheckCircle2 };
