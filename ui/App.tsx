import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AlertCircle, AppWindow, Archive, PanelLeft, ArrowDownToLine, CalendarDays, CheckCircle2, Combine, Download, File, FileText, Film, Gauge, History, Image, KeyRound, LayoutGrid, Link2, ListOrdered, Loader2, Music, Pause, Play, RotateCcw, Magnet, Radar, Search, Settings as SettingsIcon, Smartphone, Trash2, Wifi, Zap, Inbox, Clock, Info,
} from "lucide-react";
import { api, Download as Dl, errText, fmtBytes, fmtSpeed, Settings, Snapshot } from "./api";
import { ICON, Menu, MenuItem, ToastHost, useToast } from "./common";
import { DeleteDialog, DetailsPanel, DownloadTable, useFiltered } from "./Downloads";
import { AddPrefill, AddUrlDialog } from "./AddUrl";
import { licenseChip, LicenseDialog } from "./License";
import { HistoryView, NetworkView, QueuesView } from "./Views";
import { SettingsView } from "./Settings";
import { runScreenshot, runSelfTest } from "./drivers";
import { DetectedView, TorrentsView } from "./Media";

export type ViewId =
  | "all" | "downloading" | "completed" | "video" | "audio" | "queued" | "scheduled" | "failed" | "torrents" | "categories" | "settings" | "detected" | "history" | "network" | "queues";

type NavItem = { id: ViewId; label: string; icon: React.ReactNode };
const NAV: { group: string; items: NavItem[] }[] = [
  { group: "Downloads", items: [
    { id: "all", label: "All Downloads", icon: <Inbox /> },
    { id: "downloading", label: "Downloading", icon: <ArrowDownToLine /> },
    { id: "completed", label: "Completed", icon: <CheckCircle2 /> },
    { id: "video", label: "Video Downloads", icon: <Film /> },
    { id: "audio", label: "Audio Downloads", icon: <Music /> },
    { id: "queued", label: "Queued", icon: <ListOrdered /> },
    { id: "scheduled", label: "Scheduled", icon: <CalendarDays /> },
    { id: "failed", label: "Failed", icon: <AlertCircle /> },
    { id: "torrents", label: "Torrents", icon: <Magnet /> },
    { id: "categories", label: "Categories", icon: <LayoutGrid /> },
    { id: "settings", label: "Settings", icon: <SettingsIcon /> },
  ] },
  { group: "Tools", items: [
    { id: "detected", label: "Detected Media", icon: <Radar /> },
    { id: "history", label: "Download History", icon: <History /> },
    { id: "network", label: "Network Acceleration", icon: <Gauge /> },
  ] },
];
export const ALL_NAV = NAV.flatMap((g) => g.items);
export const MAIN_NAV_COUNT = NAV[0].items.length;

const CATEGORIES: { id: string; label: string; icon: React.ReactNode }[] = [
  { id: "video", label: "Video", icon: <Film size={14} strokeWidth={1.75} /> },
  { id: "audio", label: "Audio", icon: <Music size={14} strokeWidth={1.75} /> },
  { id: "document", label: "Documents", icon: <FileText size={14} strokeWidth={1.75} /> },
  { id: "image", label: "Images", icon: <Image size={14} strokeWidth={1.75} /> },
  { id: "archive", label: "Archives", icon: <Archive size={14} strokeWidth={1.75} /> },
  { id: "application", label: "Software", icon: <AppWindow size={14} strokeWidth={1.75} /> },
  { id: "other", label: "Other", icon: <File size={14} strokeWidth={1.75} /> },
];

const isMac = navigator.userAgent.includes("Mac");
const RUNNING = ["downloading", "processing", "verifying"];

function applyLook(s: Settings | null) {
  const root = document.documentElement;
  const theme = s?.theme ?? "system";
  const dark = theme === "dark" || (theme === "system" && window.matchMedia("(prefers-color-scheme: dark)").matches);
  root.dataset.theme = dark ? "dark" : "light";
  root.dataset.density = s?.density ?? "comfortable";
}

function Shell() {
  const toast = useToast();
  const [snap, setSnap] = useState<Snapshot | null>(null);
  const [view, setView] = useState<ViewId>("all");
  const [category, setCategory] = useState("video");
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<number | null>(null);
  const [adding, setAdding] = useState<AddPrefill | null | false>(false);
  const [showLicense, setShowLicense] = useState(false);
  const [deleting, setDeleting] = useState<Dl | null>(null);
  const [queueMenu, setQueueMenu] = useState<{ x: number; y: number } | null>(null);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [mode, setMode] = useState<string>("normal");
  const [notice, setNotice] = useState<string | null>(null);
  const [navOpen, setNavOpen] = useState(false);
  const [phone, setPhone] = useState(false);
  const started = useRef(false);
  const promptRef = useRef(false);
  const addingRef = useRef(false);
  useEffect(() => { promptRef.current = !!settings?.prompt_on_detect; }, [settings]);
  useEffect(() => { addingRef.current = adding !== false; }, [adding]);

  const refresh = useCallback(() => api.snapshot().then(setSnap).catch(() => {}), []);
  useEffect(() => {
    const mq = window.matchMedia("(max-width: 820px)");
    const sync = () => setPhone(mq.matches || window.innerWidth < 820);
    sync();
    mq.addEventListener("change", sync);
    api.platformInfo().then((p) => { if (p.mobile) setPhone(true); }).catch(() => {});
    return () => mq.removeEventListener("change", sync);
  }, []);

  useEffect(() => {
    refresh();
    const t = setInterval(refresh, 500);
    api.getSettings().then((s) => { setSettings(s); applyLook(s); });
    api.appInfo().then((i) => { setMode(i.mode); if (i.startup_notice) setNotice(i.startup_notice); });
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const onScheme = () => api.getSettings().then(applyLook);
    mq.addEventListener("change", onScheme);
    return () => { clearInterval(t); mq.removeEventListener("change", onScheme); };
  }, [refresh]);

  const licensingOn = !!snap && snap.license.state !== "open";

  useEffect(() => {
    const uns = [
      listen<AddPrefill & { title?: string }>("external-add", (e) => { setAdding({ ...e.payload, analyze: true }); }),
      listen("shared-links", async () => {
        const links = await api.takeSharedLinks().catch(() => [] as string[]);
        if (links[0]) setAdding({ url: links[0], analyze: true });
      }),
      listen<{ view?: string }>("show-window", (e) => { if (e.payload.view === "license" && licensingOn) setShowLicense(true); }),
      listen<{ id: number }>("select-download", (e) => { setView("all"); setSelected(e.payload.id); }),
      listen<{ id: number }>("download-added", () => toast("info", "A download arrived from your browser")),
      listen("torrent-added", () => { toast("info", "A magnet link arrived from your browser"); setView("torrents"); }),
      listen<{ url: string; kind: string; label: string; page_url: string; protected: boolean }>("media-detected", (e) => {
        const d = e.payload;
        if (d.protected) return;
        if (promptRef.current && !addingRef.current) setAdding({ url: d.url, referrer: d.page_url, analyze: true });
        else toast("info", `Detected ${d.kind === "audio" ? "audio" : d.kind === "video" ? "a video" : "a file"}${d.label ? `: ${d.label}` : ""} — see Detected Media`);
      }),
    ];
    return () => { uns.forEach((p) => p.then((f) => f())); };
  }, [toast, licensingOn]);

  // Automated runs drive the real interface.
  useEffect(() => {
    if (started.current || !snap) return;
    if (mode === "selftest") {
      started.current = true;
      runSelfTest({ setView: (v) => setView(v as ViewId), setSelected });
    } else if (mode === "screenshot") {
      started.current = true;
      runScreenshot({ setView: (v) => setView(v as ViewId), setSelected });
    }
  }, [mode, snap]);

  const all = snap?.downloads ?? [];
  const filtered = useFiltered(all, view === "categories" ? category : view, query);
  const ifaceKinds = useMemo(() => Object.fromEntries((snap?.net.interfaces ?? []).map((i) => [i.name, i.kind])), [snap?.net.interfaces]);
  const sel = all.find((d) => d.id === selected) ?? null;
  const counts = useMemo(() => {
    const c: Record<string, number> = { all: all.length };
    for (const d of all) {
      if (RUNNING.includes(d.status)) c.downloading = (c.downloading ?? 0) + 1;
      if (d.status === "completed") c.completed = (c.completed ?? 0) + 1;
      if (d.status === "failed") c.failed = (c.failed ?? 0) + 1;
      if (["queued", "paused"].includes(d.status)) c.queued = (c.queued ?? 0) + 1;
      if (d.category === "video") c.video = (c.video ?? 0) + 1;
      if (d.category === "audio") c.audio = (c.audio ?? 0) + 1;
      c[`cat-${d.category}`] = (c[`cat-${d.category}`] ?? 0) + 1;
    }
    c.scheduled = snap?.queues.filter((q) => q.schedule.enabled).length ?? 0;
    c.torrents = snap?.torrents.length ?? 0;
    c.detected = snap?.detections.filter((d) => !d.protected).length ?? 0;
    return c;
  }, [all, snap?.queues]);

  // Licence prompt only exists when a future release switches licensing on.
  const guard = () => {
    if (licensingOn && snap && !snap.license.licensed) { setShowLicense(true); return false; }
    return true;
  };
  const run = (f: () => Promise<unknown>, ok?: string) => f().then(() => ok && toast("ok", ok)).catch((e) => toast("bad", errText(e)));

  // Toolbar actions work on the selected download; with nothing selected they act on all.
  const onStart = () => {
    if (!guard()) return;
    if (sel) run(() => api.start(sel.id), sel.status === "completed" ? undefined : "Started");
    else run(() => api.startAll().then((n) => toast("ok", n ? `Starting ${n} download${n === 1 ? "" : "s"}` : "Nothing to start")));
  };
  const onPause = () => {
    if (sel) run(() => api.pause(sel.id), "Paused");
    else run(() => api.pauseAll().then((n) => toast("ok", n ? `Paused ${n}` : "Nothing is running")));
  };
  const onResume = () => {
    if (!guard()) return;
    if (sel) run(() => api.start(sel.id), "Resumed");
    else run(() => api.startAll().then((n) => toast("ok", n ? `Resuming ${n}` : "Nothing to resume")));
  };
  const queueItems: MenuItem[] = [
    ...(snap?.queues ?? []).map((q) => ({
      label: sel ? `Add “${sel.file_name}” to ${q.name}` : `Open ${q.name}`,
      icon: <ListOrdered {...ICON} />,
      disabled: !!sel && sel.status === "completed",
      onClick: () => (sel ? run(() => api.setQueue(sel.id, q.id), `Added to ${q.name}`) : setView("queues")),
    })),
    { sep: true, label: "" },
    { label: "Manage queues…", icon: <ListOrdered {...ICON} />, onClick: () => setView("queues"), testId: "menu-manage-queues" },
    { label: "Schedule…", icon: <CalendarDays {...ICON} />, onClick: () => setView("scheduled") },
  ];

  const lic = licenseChip(snap?.license);
  const netMode = snap?.net.mode ?? "automatic";
  const NetModeIcon = netMode === "wifi" ? Wifi : netMode === "mobile" ? Smartphone : netMode === "hybrid" ? Combine : Zap;
  const isList = ["all", "downloading", "completed", "video", "audio", "queued", "failed", "categories"].includes(view);
  const navLabel = ALL_NAV.find((n) => n.id === view) ?? { label: "Queues", icon: <ListOrdered /> };
  const running = !!sel && RUNNING.includes(sel.status);

  return (
    <div className={`app ${isMac ? "mac" : ""} ${phone ? "phone" : ""} ${navOpen ? "nav-open" : ""}`} onClick={(e) => { if (navOpen && (e.target as HTMLElement).classList.contains("app")) setNavOpen(false); }}>
      <aside className="sidebar" data-testid="sidebar" onClick={(e) => e.stopPropagation()}>
        <div className="sidebar-top" data-tauri-drag-region>
          <div className="brand" title="XDM Manager — Extreme Download Manager"><div className="brand-mark"><Download size={14} strokeWidth={2.25} /></div>XDM</div>
        </div>
        <nav className="nav">
          {NAV.map((g) => (
            <div className="nav-group" key={g.group}>
              <div className="nav-label">{g.group}</div>
              {g.items.map((n) => (
                <button key={n.id} className={`nav-item ${view === n.id ? "active" : ""}`} data-testid={`nav-${n.id}`} data-main={g.group === "Downloads" ? "1" : undefined} onClick={() => { setView(n.id); setNavOpen(false); }} title={n.label}>
                  {n.icon}<span>{n.label}</span>
                  {counts[n.id] ? <span className={`count ${n.id === "downloading" ? "live" : ""}`}>{counts[n.id]}</span> : null}
                </button>
              ))}
            </div>
          ))}
        </nav>
      </aside>
      {navOpen && <button className="nav-backdrop" aria-label="Close menu" onClick={() => setNavOpen(false)} />}

      <div className="main">
        <header className="toolbar" data-tauri-drag-region data-testid="toolbar">
          <button className="tool menu-btn" data-testid="tb-menu" title="Menu" aria-label="Menu" onClick={() => setNavOpen((v) => !v)}><PanelLeft {...ICON} /></button>
          <button className="tool primary" data-testid="tb-add" title="Add a download link (or paste one)" onClick={() => guard() && setAdding(null)}><Link2 {...ICON} /><span className="tool-label">Add URL</span></button>
          <div className="sep" />
          <button className="tool" data-testid="tb-start" title={sel ? "Start the selected download" : "Start all waiting downloads"} onClick={onStart} disabled={running}><Play {...ICON} /><span className="tool-label">Start</span></button>
          <button className="tool" data-testid="tb-pause" title={sel ? "Pause the selected download" : "Pause all downloads"} onClick={onPause} disabled={!!sel && !running && sel.status !== "queued"}><Pause {...ICON} /><span className="tool-label">Pause</span></button>
          <button className="tool" data-testid="tb-resume" title={sel ? "Resume the selected download" : "Resume all paused downloads"} onClick={onResume} disabled={!!sel && !["paused", "failed"].includes(sel.status)}><RotateCcw {...ICON} /><span className="tool-label">Resume</span></button>
          <button className="tool" data-testid="tb-delete" title="Delete the selected download" onClick={() => sel && setDeleting(sel)} disabled={!sel}><Trash2 {...ICON} /><span className="tool-label">Delete</span></button>
          <button className="tool" data-testid="tb-queue" title="Queues and scheduling" onClick={(e) => { const r = e.currentTarget.getBoundingClientRect(); setQueueMenu({ x: r.left, y: r.bottom + 4 }); }}><ListOrdered {...ICON} /><span className="tool-label">Queue</span></button>
          <button className="tool" data-testid="tb-settings" title="Settings" onClick={() => setView("settings")}><SettingsIcon {...ICON} /><span className="tool-label">Settings</span></button>
          <div className="spacer" data-tauri-drag-region />
          <label className="search" title="Search downloads">
            <Search {...ICON} />
            <input placeholder="Search" value={query} data-testid="search" onChange={(e) => { setQuery(e.target.value); if (!isList) setView("all"); }} />
          </label>
          <button className={`chip ${snap?.net.interfaces.length ? "ok" : "bad"}`} data-testid="tb-network" title="Network status — open Network Acceleration" onClick={() => setView("network")}>
            <NetModeIcon size={14} strokeWidth={1.75} />
            {fmtSpeed(snap?.net.aggregate_speed)}
          </button>
          {licensingOn && (
            <button className={`chip ${lic.cls}`} data-testid="tb-license" title="Licence status" onClick={() => setShowLicense(true)}>
              <span className="dot" /><KeyRound size={14} strokeWidth={1.75} />{lic.text}
            </button>
          )}
        </header>

        <section className="content">
          {notice && (
            <div className="notice warn" style={{ margin: "12px 16px 0" }} data-testid="startup-notice"><Info {...ICON} /><div className="grow">{notice}</div><button className="btn sm" onClick={() => setNotice(null)}>OK</button></div>
          )}
          {isList && (
            <>
              <div className="list-head">
                <div>
                  <div className="list-title" data-testid="view-title">{navLabel.icon}{navLabel.label}</div>
                  <div className="list-sub">{filtered.length} item{filtered.length === 1 ? "" : "s"}{query ? ` matching “${query}”` : ""}</div>
                </div>
                {view === "categories" && (
                  <div className="segmented" data-testid="category-picker">
                    {CATEGORIES.map((c) => (
                      <button key={c.id} className={category === c.id ? "on" : ""} data-testid={`cat-${c.id}`} onClick={() => setCategory(c.id)}>{c.icon}{c.label}{counts[`cat-${c.id}`] ? ` ${counts[`cat-${c.id}`]}` : ""}</button>
                    ))}
                  </div>
                )}
                {view === "queued" && <button className="btn" onClick={() => setView("queues")}><ListOrdered {...ICON} />Manage queues</button>}
              </div>
              <DownloadTable items={filtered} selected={selected} onSelect={setSelected} queues={snap?.queues ?? []} ifaceKinds={ifaceKinds} onAdd={() => guard() && setAdding(null)} />
              {sel && filtered.some((d) => d.id === sel.id) && <DetailsPanel d={sel} ifaceKinds={ifaceKinds} />}
            </>
          )}
          {view === "queues" && snap && <QueuesView snap={snap} />}
          {view === "scheduled" && snap && <QueuesView snap={snap} scheduler />}
          {view === "history" && snap && <HistoryView snap={snap} />}
          {view === "torrents" && snap && <TorrentsView snap={snap} />}
          {view === "detected" && snap && <DetectedView snap={snap} onDownload={(d) => setAdding({ url: d.url, referrer: d.page_url, analyze: true })} />}
          {view === "network" && snap && <NetworkView snap={snap} />}
          {view === "settings" && <SettingsView licensingOn={licensingOn} onSettings={(s) => { setSettings(s); applyLook(s); }} />}
        </section>

        <footer className="statusbar" data-testid="statusbar">
          <span>{snap?.stats.active ? <Loader2 className="spin" /> : <CheckCircle2 />}{snap?.stats.active ?? 0} active</span>
          <span><ArrowDownToLine />{fmtSpeed(snap?.stats.total_speed)}</span>
          <span>Today {fmtBytes(snap?.stats.downloaded_today ?? 0)}</span>
          <span><Clock />{counts.queued ?? 0} queued · {snap?.stats.completed ?? 0} completed · {snap?.stats.failed ?? 0} failed</span>
          <div className="grow" />
          <span><NetModeIcon />{snap?.net.interfaces.map((i) => i.display).join(" + ") || "Offline"}</span>
          <span>{settings?.connections ?? 8} connections per file</span>
        </footer>
      </div>

      {adding !== false && <AddUrlDialog prefill={adding} queues={snap?.queues ?? []} onClose={() => setAdding(false)} onAdded={(id) => { setSelected(id); if (!["all", "downloading"].includes(view)) setView("all"); }} onTorrent={() => setView("torrents")} onSchedule={() => setView("scheduled")} />}
      {licensingOn && showLicense && snap && <LicenseDialog license={snap.license} onClose={() => setShowLicense(false)} />}
      {deleting && <DeleteDialog d={deleting} onClose={() => setDeleting(null)} onDone={() => setSelected(null)} />}
      {queueMenu && <Menu x={queueMenu.x} y={queueMenu.y} items={queueItems} onClose={() => setQueueMenu(null)} />}
    </div>
  );
}

export default function App() {
  return <ToastHost><Shell /></ToastHost>;
}
