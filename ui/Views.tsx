import { useEffect, useMemo, useState } from "react";
import {
  Activity, CalendarDays, Combine, Gauge, History, ListOrdered, Play, Plus, RefreshCw, Save, Smartphone, Square, Trash2, Wifi, Zap, FileDown, AlertCircle, Info, Server,
} from "lucide-react";
import { save } from "@tauri-apps/plugin-dialog";
import { api, errText, fmtBytes, fmtDate, fmtSpeed, Queue, Snapshot } from "./api";
import { ICON, NetIcon, Switch, useToast } from "./common";

export function PageHead({ icon, title, sub, children }: { icon: React.ReactNode; title: string; sub?: string; children?: React.ReactNode }) {
  return (
    <div className="list-head">
      <div>
        <div className="list-title">{icon}{title}</div>
        {sub && <div className="list-sub">{sub}</div>}
      </div>
      <div className="row">{children}</div>
    </div>
  );
}

// ------------------------------------------------------------------ network

const MODES = [
  { id: "wifi", icon: <Wifi />, name: "Wi-Fi only", desc: "Downloads use only your Wi-Fi connection." },
  { id: "mobile", icon: <Smartphone />, name: "Mobile data only", desc: "Uses a phone connected by USB tethering or hotspot adapter." },
  { id: "automatic", icon: <Zap />, name: "Automatic", desc: "Uses your computer's main connection and fails over if it drops." },
  { id: "hybrid", icon: <Combine />, name: "Hybrid bonding", desc: "Splits each file across every connected network at once." },
];

export function NetworkView({ snap }: { snap: Snapshot }) {
  const toast = useToast();
  const [refreshing, setRefreshing] = useState(false);
  const [limitMb, setLimitMb] = useState<number | null>(null);
  const ifs = snap.net.interfaces;
  const kinds = new Set(ifs.filter((i) => i.healthy).map((i) => i.kind));
  const refresh = async () => {
    setRefreshing(true);
    try { await api.netInterfaces(true); } catch (e) { toast("bad", errText(e)); }
    setRefreshing(false);
  };
  const used = snap.net.mobile_used;
  const limit = snap.net.mobile_limit;
  const frac = limit ? Math.min(1, used / limit) : 0;
  const saveLimit = async () => {
    if (limitMb == null) return;
    const s = await api.getSettings();
    try { await api.saveSettings({ ...s, mobile_limit_mb: Math.max(0, Math.round(limitMb)) }); toast("ok", "Mobile data limit saved"); setLimitMb(null); } catch (e) { toast("bad", errText(e)); }
  };
  return (
    <div className="page" data-testid="view-network">
      <PageHead icon={<Gauge />} title="Network Acceleration" sub="Choose which connections downloads use. Speeds below are measured from real traffic.">
        <button className="btn" onClick={refresh} disabled={refreshing}><RefreshCw {...ICON} className={refreshing ? "spin" : ""} />Check connections</button>
      </PageHead>
      <div className="grid4" style={{ marginBottom: 12 }}>
        {MODES.map((m) => {
          const unavailable = (m.id === "wifi" && !kinds.has("wifi")) || (m.id === "mobile" && !kinds.has("mobile")) || (m.id === "hybrid" && !snap.net.hybrid_available);
          return (
            <button key={m.id} className={`mode-card ${snap.net.mode === m.id ? "on" : ""}`} data-testid={`mode-${m.id}`} onClick={() => api.setNetworkMode(m.id).then(() => toast("ok", `${m.name} selected`)).catch((e) => toast("bad", errText(e)))}>
              <span className="t">{m.icon}{m.name}</span>
              <span className="d">{m.desc}</span>
              {unavailable && <span className="badge warn" style={{ alignSelf: "flex-start", marginTop: 4 }}>{m.id === "hybrid" ? "Needs two connections" : "Not connected"}</span>}
            </button>
          );
        })}
      </div>
      <div className="grid3" style={{ marginBottom: 12 }}>
        <div className="card">
          <div className="small muted">Combined throughput (measured)</div>
          <div className="bigstat">{fmtSpeed(snap.net.aggregate_speed)}</div>
          <div className="tiny muted">Sum of the bytes actually received on each connection over the last second.</div>
        </div>
        <div className="card">
          <div className="small muted">Mobile data this month</div>
          <div className="bigstat">{fmtBytes(used)}</div>
          <div className={`meter ${frac > 0.9 ? "bad" : frac > 0.7 ? "warn" : ""}`} style={{ margin: "8px 0" }}><i style={{ width: `${frac * 100}%` }} /></div>
          <div className="row">
            <span className="tiny muted">Limit</span>
            <input className="input" type="number" min={0} style={{ width: 96, height: 28 }} value={limitMb ?? Math.round(limit / 1048576)} onChange={(e) => setLimitMb(Number(e.target.value))} />
            <span className="tiny muted">MB</span>
            {limitMb != null && <button className="btn sm" onClick={saveLimit}><Save size={14} strokeWidth={1.75} />Save</button>}
          </div>
        </div>
        <div className="card">
          <div className="small muted">Bonding relay</div>
          <div style={{ fontWeight: 600, margin: "6px 0" }}>Not configured</div>
          <div className="tiny muted">Hybrid mode works by fetching different parts of a file over each connection (servers that support multi-part downloads). Combining connections for any other traffic needs a remote bonding relay — optional infrastructure described in the networking guide.</div>
        </div>
      </div>
      <div className="card">
        <h3><Activity />Connections</h3>
        <div className="list" data-testid="interfaces">
          {ifs.length === 0 && <div className="hint">No active network connections were found.</div>}
          {ifs.map((i) => (
            <div className="list-row" key={i.name}>
              <div className="iconbox"><NetIcon kind={i.kind} size={16} /></div>
              <div className="grow">
                <div className="row">{i.display}{i.is_default && <span className="badge info">Main</span>}{!i.healthy && <span className="badge bad">Not responding</span>}</div>
                <div className="tiny muted">{i.name} · {i.ipv4.join(", ")} · {i.kind === "wifi" ? "Wi-Fi" : i.kind === "mobile" ? "Mobile data" : i.kind === "ethernet" ? "Ethernet" : "Other"}</div>
              </div>
              <div style={{ width: 110 }} className="small"><div className="tiny muted">Latency</div>{i.latency_ms != null ? `${i.latency_ms} ms` : "—"}</div>
              <div style={{ width: 110 }} className="small"><div className="tiny muted">Speed now</div>{fmtSpeed(i.speed_bps)}</div>
              <div style={{ width: 110 }} className="small"><div className="tiny muted">This session</div>{fmtBytes(i.total_bytes)}</div>
            </div>
          ))}
        </div>
        {!kinds.has("mobile") && <div className="notice" style={{ marginTop: 12 }}><Info {...ICON} /><div>To add mobile data, connect your phone with a USB cable and turn on Personal Hotspot (iPhone) or USB tethering (Android), then press “Check connections”. A phone hotspot joined over Wi-Fi counts as Wi-Fi.</div></div>}
      </div>
    </div>
  );
}

// ------------------------------------------------------------------ queues & scheduler

const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

function emptyQueue(): Queue {
  return { id: 0, name: "", priority: 0, max_concurrent: 2, sequential: false, net_mode: null, schedule: { enabled: false, start: "02:00", stop: "07:00", days: [], repeat: "daily", once_date: null }, running: false };
}

function QueueEditor({ q, onSaved, onCancel }: { q: Queue; onSaved: () => void; onCancel?: () => void }) {
  const toast = useToast();
  const [v, setV] = useState<Queue>(q);
  useEffect(() => setV(q), [q]);
  const s = v.schedule;
  const setS = (p: Partial<Queue["schedule"]>) => setV({ ...v, schedule: { ...s, ...p } });
  return (
    <div className="stack">
      <div className="grid4">
        <div className="field"><label>Name</label><input className="input" value={v.name} onChange={(e) => setV({ ...v, name: e.target.value })} placeholder="e.g. Night downloads" /></div>
        <div className="field"><label>Priority</label><select className="input" value={v.priority} onChange={(e) => setV({ ...v, priority: Number(e.target.value) })}><option value={2}>High</option><option value={1}>Above normal</option><option value={0}>Normal</option><option value={-1}>Low</option></select></div>
        <div className="field"><label>At the same time</label><input className="input" type="number" min={1} max={10} disabled={v.sequential} value={v.max_concurrent} onChange={(e) => setV({ ...v, max_concurrent: Number(e.target.value) })} /></div>
        <div className="field"><label>Network</label><select className="input" value={v.net_mode ?? ""} onChange={(e) => setV({ ...v, net_mode: e.target.value || null })}><option value="">Same as app</option><option value="wifi">Wi-Fi only</option><option value="mobile">Mobile data only</option><option value="automatic">Automatic</option><option value="hybrid">Hybrid bonding</option></select></div>
      </div>
      <label className="check"><input type="checkbox" checked={v.sequential} onChange={(e) => setV({ ...v, sequential: e.target.checked })} />One at a time, in order (the next starts when the previous finishes)</label>
      <div className="row"><Switch on={s.enabled} onChange={(on) => setS({ enabled: on })} label="Schedule" /><span className="label">Run on a schedule</span></div>
      {s.enabled && (
        <div className="stack" style={{ paddingLeft: 40 }}>
          <div className="row wrap">
            <div className="segmented">
              {["daily", "weekly", "once"].map((r) => <button key={r} className={s.repeat === r ? "on" : ""} onClick={() => setS({ repeat: r })}>{r === "daily" ? "Every day" : r === "weekly" ? "Some days" : "Once"}</button>)}
            </div>
            <span className="label">Start</span><input className="input" type="time" style={{ width: 120 }} value={s.start ?? ""} onChange={(e) => setS({ start: e.target.value })} />
            <span className="label">Stop</span><input className="input" type="time" style={{ width: 120 }} value={s.stop ?? ""} onChange={(e) => setS({ stop: e.target.value || null })} />
            {s.repeat === "once" && <input className="input" type="date" style={{ width: 160 }} value={s.once_date ?? ""} onChange={(e) => setS({ once_date: e.target.value })} />}
          </div>
          {s.repeat === "weekly" && (
            <div className="row">{DAYS.map((d, i) => <button key={d} className={`fmt ${s.days.includes(i) ? "on" : ""}`} onClick={() => setS({ days: s.days.includes(i) ? s.days.filter((x) => x !== i) : [...s.days, i].sort() })}>{d}</button>)}</div>
          )}
          <div className="hint">Leave Stop empty to just start at that time. Overnight windows (e.g. 23:00–06:00) are supported. XDM must be open for the schedule to run.</div>
        </div>
      )}
      <div className="row">
        {onCancel && <button className="btn" onClick={onCancel}>Cancel</button>}
        <button className="btn primary" onClick={async () => {
          try { await api.saveQueue(v); toast("ok", "Queue saved"); onSaved(); } catch (e) { toast("bad", errText(e)); }
        }}><Save {...ICON} />Save queue</button>
      </div>
    </div>
  );
}

export function QueuesView({ snap, scheduler }: { snap: Snapshot; scheduler?: boolean }) {
  const toast = useToast();
  const [editing, setEditing] = useState<Queue | null>(null);
  const counts = useMemo(() => {
    const m: Record<number, { waiting: number; active: number; done: number }> = {};
    for (const d of snap.downloads) {
      if (d.queue_id == null) continue;
      const e = (m[d.queue_id] ??= { waiting: 0, active: 0, done: 0 });
      if (d.status === "completed") e.done++;
      else if (["downloading", "processing", "verifying"].includes(d.status)) e.active++;
      else e.waiting++;
    }
    return m;
  }, [snap.downloads]);
  const act = (f: () => Promise<unknown>, ok: string) => f().then(() => toast("ok", ok)).catch((e) => toast("bad", errText(e)));
  return (
    <div className="page" data-testid={scheduler ? "view-scheduler" : "view-queues"}>
      <PageHead icon={scheduler ? <CalendarDays /> : <ListOrdered />} title={scheduler ? "Scheduler" : "Queues"} sub={scheduler ? "Start and stop queues automatically at set times." : "Group downloads, set priorities and how many run at once."}>
        <button className="btn primary" onClick={() => setEditing(emptyQueue())}><Plus {...ICON} />New queue</button>
      </PageHead>
      {editing && editing.id === 0 && <div className="card" style={{ marginBottom: 12 }}><h3><Plus />New queue</h3><QueueEditor q={editing} onSaved={() => setEditing(null)} onCancel={() => setEditing(null)} /></div>}
      {snap.queues.map((q) => {
        const c = counts[q.id] ?? { waiting: 0, active: 0, done: 0 };
        const s = q.schedule;
        return (
          <div className="card" key={q.id} data-testid={`queue-${q.id}`}>
            <div className="row">
              <div className="iconbox">{scheduler ? <CalendarDays {...ICON} /> : <ListOrdered {...ICON} />}</div>
              <div className="grow">
                <div className="row"><b>{q.name}</b>{q.running ? <span className="badge ok">Running</span> : <span className="badge">Stopped</span>}{s.enabled && <span className="badge info">{s.repeat === "weekly" ? s.days.map((d) => DAYS[d]).join(" ") || "Weekly" : s.repeat === "once" ? s.once_date : "Daily"} {s.start}{s.stop ? `–${s.stop}` : ""}</span>}</div>
                <div className="tiny muted">{c.active} downloading · {c.waiting} waiting · {c.done} done · {q.sequential ? "one at a time" : `${q.max_concurrent} at once`} · {q.net_mode ? `network: ${q.net_mode}` : "app network setting"}{q.last_started ? ` · last started ${fmtDate(q.last_started)}` : ""}</div>
              </div>
              {q.running ? <button className="btn" onClick={() => act(() => api.stopQueue(q.id), "Queue stopped")}><Square {...ICON} />Stop</button> : <button className="btn" onClick={() => act(() => api.startQueue(q.id), "Queue started")}><Play {...ICON} />Start</button>}
              <button className="btn" onClick={() => setEditing(editing?.id === q.id ? null : q)}>{editing?.id === q.id ? "Close" : scheduler ? "Edit schedule" : "Edit"}</button>
              <button className="btn ghost icon" title="Delete queue" aria-label="Delete queue" onClick={() => act(() => api.deleteQueue(q.id), "Queue deleted")}><Trash2 {...ICON} /></button>
            </div>
            {editing?.id === q.id && <div style={{ marginTop: 16 }}><QueueEditor q={q} onSaved={() => setEditing(null)} /></div>}
          </div>
        );
      })}
      {snap.queues.length > 0 && !scheduler && <div className="hint" style={{ marginTop: 12 }}>To put a download in a queue, choose the queue when adding it, or use “Move to” in its actions menu.</div>}
    </div>
  );
}

// ------------------------------------------------------------------ history & analytics

export function HistoryView({ snap }: { snap: Snapshot }) {
  const toast = useToast();
  const [report, setReport] = useState<Awaited<ReturnType<typeof api.usageReport>> | null>(null);
  useEffect(() => {
    const load = () => api.usageReport(14).then(setReport).catch(() => {});
    load();
    const t = setInterval(load, 5000);
    return () => clearInterval(t);
  }, []);
  const done = snap.downloads.filter((d) => d.status === "completed").sort((a, b) => (b.completed_at ?? 0) - (a.completed_at ?? 0));
  const totalBytes = done.reduce((s, d) => s + (d.size ?? 0), 0);
  const peak = Math.max(0, ...snap.downloads.map((d) => d.peak_speed));
  const days = useMemo(() => {
    const out: { day: string; wifi: number; mobile: number; other: number }[] = [];
    for (let i = 13; i >= 0; i--) {
      const d = new Date(Date.now() - i * 86400000);
      const key = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
      out.push({ day: key, wifi: 0, mobile: 0, other: 0 });
    }
    for (const r of report?.by_day ?? []) {
      const e = out.find((o) => o.day === r.day);
      if (!e) continue;
      if (r.kind === "wifi") e.wifi += r.bytes;
      else if (r.kind === "mobile") e.mobile += r.bytes;
      else e.other += r.bytes;
    }
    return out;
  }, [report]);
  const max = Math.max(1, ...days.map((d) => d.wifi + d.mobile + d.other));
  const sum = (k: "wifi" | "mobile" | "other") => days.reduce((s, d) => s + d[k], 0);
  return (
    <div className="page" data-testid="view-history">
      <PageHead icon={<History />} title="Download History" sub="Finished downloads, data used per network and recent activity.">
        <button className="btn" onClick={async () => {
          const p = await save({ defaultPath: "XDM-report.csv", filters: [{ name: "CSV", extensions: ["csv"] }] });
          if (p) api.exportReport(p).then((r) => toast("ok", `Report saved to ${r}`)).catch((e) => toast("bad", errText(e)));
        }}><FileDown {...ICON} />Export report</button>
      </PageHead>
      <div className="grid4" style={{ marginBottom: 12 }}>
        <div className="card"><div className="small muted">Completed</div><div className="bigstat">{done.length}</div></div>
        <div className="card"><div className="small muted">Total downloaded</div><div className="bigstat">{fmtBytes(totalBytes)}</div></div>
        <div className="card"><div className="small muted">Peak speed</div><div className="bigstat">{fmtSpeed(peak)}</div></div>
        <div className="card"><div className="small muted">Today</div><div className="bigstat">{fmtBytes(snap.stats.downloaded_today)}</div></div>
      </div>
      <div className="grid2" style={{ marginBottom: 12 }}>
        <div className="card">
          <h3><Activity />Data by network — last 14 days</h3>
          <div className="chart">
            {days.map((d) => (
              <div className="col" key={d.day} title={`${d.day}: Wi-Fi ${fmtBytes(d.wifi)}, mobile ${fmtBytes(d.mobile)}, other ${fmtBytes(d.other)}`}>
                <i style={{ height: `${(d.wifi / max) * 110}px`, background: "var(--primary)" }} />
                <i style={{ height: `${(d.mobile / max) * 110}px`, background: "var(--audio)" }} />
                <i style={{ height: `${(d.other / max) * 110}px`, background: "var(--faint)" }} />
              </div>
            ))}
          </div>
          <div className="row small" style={{ marginTop: 8, gap: 16 }}>
            <span className="row"><i style={{ width: 8, height: 8, borderRadius: 2, background: "var(--primary)" }} />Wi-Fi {fmtBytes(sum("wifi"))}</span>
            <span className="row"><i style={{ width: 8, height: 8, borderRadius: 2, background: "var(--audio)" }} />Mobile {fmtBytes(sum("mobile"))}</span>
            <span className="row"><i style={{ width: 8, height: 8, borderRadius: 2, background: "var(--faint)" }} />Ethernet & other {fmtBytes(sum("other"))}</span>
          </div>
        </div>
        <div className="card">
          <h3><Server />Recent activity</h3>
          <div className="list" style={{ maxHeight: 180, overflow: "auto" }}>
            {(report?.events ?? []).slice(0, 40).map((e, i) => (
              <div className="list-row" key={i} style={{ minHeight: 32 }}>
                {e.kind === "failed" ? <AlertCircle size={14} strokeWidth={1.75} color="var(--danger)" /> : <Info size={14} strokeWidth={1.75} color="var(--muted)" />}
                <span className="grow small">{e.message}</span>
                <span className="tiny muted">{fmtDate(e.at)}</span>
              </div>
            ))}
            {!report?.events.length && <div className="hint">Nothing yet.</div>}
          </div>
        </div>
      </div>
      <div className="card">
        <h3><History />Completed downloads</h3>
        <div className="list">
          {done.slice(0, 200).map((d) => (
            <div className="list-row" key={d.id}>
              <div className="grow"><div>{d.file_name}</div><div className="tiny muted">{fmtDate(d.completed_at)} · {fmtBytes(d.size)} · average {fmtSpeed(d.avg_speed)} · {d.verification === "media_ok" ? "media verified" : "SHA-256 verified"}</div></div>
              <button className="btn sm" onClick={() => api.reveal(d.id).catch((e) => toast("bad", errText(e)))}>Show in folder</button>
            </div>
          ))}
          {!done.length && <div className="hint">No finished downloads yet.</div>}
        </div>
      </div>
    </div>
  );
}
