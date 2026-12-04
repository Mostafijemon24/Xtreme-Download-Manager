import { useEffect, useState } from "react";
import { X, Plus, AppWindow, Bell, CheckCircle2, Clapperboard, Download, FolderOpen, Globe, Loader2, MonitorPlay, KeyRound, Magnet, Palette, PlugZap, RefreshCw, Save, Settings as SettingsIcon, AlertCircle, ExternalLink, Info, Puzzle } from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, BrowserStatus, errText, fmtDate, Settings, YtdlpStatus } from "./api";
import { ICON, Switch, useToast } from "./common";
import { PageHead } from "./Views";

type Tab = "general" | "connections" | "browsers" | "media" | "magnet" | "appearance" | "license" | "updates";
const TABS: { id: Tab; label: string; icon: React.ReactNode }[] = [
  { id: "general", label: "General", icon: <SettingsIcon /> },
  { id: "connections", label: "Connections", icon: <Download /> },
  { id: "browsers", label: "Browser Integration", icon: <Globe /> },
  { id: "media", label: "Video & audio", icon: <Clapperboard /> },
  { id: "magnet", label: "Magnet links", icon: <Magnet /> },
  { id: "appearance", label: "Appearance", icon: <Palette /> },
  { id: "license", label: "Licence server", icon: <KeyRound /> },
  { id: "updates", label: "About & updates", icon: <RefreshCw /> },
];

function Row({ title, hint, children }: { title: string; hint?: string; children: React.ReactNode }) {
  return (
    <div className="list-row" style={{ alignItems: "center" }}>
      <div className="grow"><div>{title}</div>{hint && <div className="tiny muted" style={{ marginTop: 2 }}>{hint}</div>}</div>
      <div className="row">{children}</div>
    </div>
  );
}

export function SettingsView({ licensingOn, onSettings }: { licensingOn: boolean; onSettings: (s: Settings) => void }) {
  const toast = useToast();
  const [tab, setTab] = useState<Tab>("general");
  const [s, setS] = useState<Settings | null>(null);
  const [dirty, setDirty] = useState(false);
  const [mobile, setMobile] = useState(false);
  useEffect(() => {
    api.getSettings().then(setS);
    api.platformInfo().then((p) => setMobile(!!p.mobile)).catch(() => setMobile(false));
  }, []);
  if (!s) return <div className="page" />;
  const up = (p: Partial<Settings>) => { setS({ ...s, ...p }); setDirty(true); };
  const saveAll = async (next = s) => {
    try { const r = await api.saveSettings(next); setS(r); setDirty(false); onSettings(r); toast("ok", "Settings saved"); } catch (e) { toast("bad", errText(e)); }
  };
  const tabs = TABS.filter((t) => {
    if (t.id === "license" && !licensingOn) return false;
    // A phone has no browser extensions, login items or self-updating installers.
    if (mobile && (t.id === "browsers" || t.id === "updates")) return false;
    return true;
  });
  return (
    <div className="page" data-testid="view-settings">
      <PageHead icon={<SettingsIcon />} title="Settings">
        <button className="btn primary" disabled={!dirty} onClick={() => saveAll()}><Save {...ICON} />Save changes</button>
      </PageHead>
      <div className="settings-layout">
        <nav className="settings-nav">
          {tabs.map((t) => <button key={t.id} className={`nav-item ${tab === t.id ? "active" : ""}`} onClick={() => setTab(t.id)} data-testid={`settings-tab-${t.id}`}>{t.icon}{t.label}</button>)}
        </nav>
        <div>
          {tab === "general" && (
            <div className="card">
              <h3><FolderOpen />Saving files</h3>
              <div className="list">
                <Row title="Download folder" hint={s.download_dir}>
                  <button className="btn" onClick={async () => { const d = await open({ directory: true }); if (typeof d === "string") up({ download_dir: d }); }}><FolderOpen {...ICON} />Change…</button>
                  <button className="btn ghost" onClick={() => api.revealPath(s.download_dir).catch(() => toast("bad", "That folder doesn't exist yet."))}>Show</button>
                </Row>
                <Row title="Sort into folders by type" hint="Videos, Audio, Documents, Images, Archives, Applications and Other."><Switch on={s.organize_by_category} onChange={(v) => up({ organize_by_category: v })} /></Row>
                <Row title="Resume unfinished downloads when XDM opens"><Switch on={s.auto_resume} onChange={(v) => up({ auto_resume: v })} /></Row>
                <Row title="Notifications" hint="When a download finishes or fails."><Bell size={16} strokeWidth={1.75} /><Switch on={s.notifications} onChange={(v) => up({ notifications: v })} /></Row>
                {!mobile && <Row title="Open XDM when I log in" hint="Starts in the background so browser downloads are caught."><Switch on={s.start_at_login} onChange={(v) => up({ start_at_login: v })} /></Row>}
                {mobile && <div className="notice" style={{ marginTop: 8 }}><Info {...ICON} /><div>On a phone, send links to XDM with Android's Share sheet (Share → XDM). There is no browser extension on Android.</div></div>}
              </div>
            </div>
          )}
          {tab === "connections" && (
            <div className="card">
              <h3><Download />Connections</h3>
              <div className="list">
                <Row title="Connections per download" hint="Large files are split into parts that download at the same time (1–32, default 8).">
                  <input className="input" type="number" min={1} max={32} style={{ width: 88 }} value={s.connections} onChange={(e) => up({ connections: Number(e.target.value) })} />
                </Row>
                <Row title="Downloads at the same time" hint="Others wait in line and start automatically.">
                  <input className="input" type="number" min={1} max={20} style={{ width: 88 }} value={s.max_active} onChange={(e) => up({ max_active: Number(e.target.value) })} />
                </Row>
                <Row title="Retries after a connection drops" hint="With growing pauses between tries.">
                  <input className="input" type="number" min={0} max={50} style={{ width: 88 }} value={s.max_retries} onChange={(e) => up({ max_retries: Number(e.target.value) })} />
                </Row>
                <Row title="Speed limit per download" hint="0 means no limit. In KB/s.">
                  <input className="input" type="number" min={0} style={{ width: 88 }} value={s.speed_limit_kbps} onChange={(e) => up({ speed_limit_kbps: Number(e.target.value) })} />
                </Row>
              </div>
              <div className="field" style={{ marginTop: 16 }}>
                <label>Max. connections for specific servers</label>
                <div className="hint">Some servers block clients that open many connections. Limit them here; a server also covers its subdomains.</div>
                <div className="list" data-testid="server-limits">
                  {s.server_limits.map((l, i) => (
                    <div className="list-row" key={i} style={{ minHeight: 40 }}>
                      <input className="input mono grow" placeholder="example.com" value={l.host} onChange={(e) => up({ server_limits: s.server_limits.map((x, j) => (j === i ? { ...x, host: e.target.value } : x)) })} />
                      <input className="input" type="number" min={1} max={32} style={{ width: 88 }} value={l.connections} onChange={(e) => up({ server_limits: s.server_limits.map((x, j) => (j === i ? { ...x, connections: Number(e.target.value) } : x)) })} />
                      <button className="btn ghost icon" title="Remove" aria-label="Remove" onClick={() => up({ server_limits: s.server_limits.filter((_, j) => j !== i) })}><X {...ICON} /></button>
                    </div>
                  ))}
                </div>
                <div><button className="btn sm" onClick={() => up({ server_limits: [...s.server_limits, { host: "", connections: 1 }] })}><Plus size={14} strokeWidth={1.75} />Add server</button></div>
              </div>
            </div>
          )}
          {tab === "browsers" && <BrowsersPanel s={s} up={up} save={saveAll} />}
          {tab === "media" && <MediaPanel s={s} up={up} dirty={dirty} />}
          {tab === "magnet" && (
            <div className="card">
              <h3><Magnet />Magnet links</h3>
              <div className="sub">XDM can create a magnet link and .torrent file for a finished file, so you can share files you own with a torrent app. It never publishes or seeds files itself.</div>
              <div className="list">
                <Row title="Create magnet links automatically for my finished videos" hint="Only turn this on if the videos you download are yours or you may share them."><Switch on={s.auto_magnet} onChange={(v) => up({ auto_magnet: v })} /></Row>
              </div>
              <div className="field" style={{ marginTop: 12 }}>
                <label>Trackers to include (optional, one per line)</label>
                <textarea className="input" rows={4} value={s.magnet_trackers.join("\n")} onChange={(e) => up({ magnet_trackers: e.target.value.split("\n").map((x) => x.trim()).filter(Boolean) })} placeholder="udp://tracker.example.org:1337/announce" />
                <div className="hint">Leave empty to rely on DHT. Only list trackers you're allowed to use.</div>
              </div>
            </div>
          )}
          {tab === "appearance" && (
            <div className="card">
              <h3><Palette />Appearance</h3>
              <div className="list">
                <Row title="Theme">
                  <div className="segmented">{["system", "light", "dark"].map((t) => <button key={t} className={s.theme === t ? "on" : ""} onClick={() => { const n = { ...s, theme: t }; setS(n); saveAll(n); }}>{t[0].toUpperCase() + t.slice(1)}</button>)}</div>
                </Row>
                <Row title="List density" hint="Compact fits more downloads on screen.">
                  <div className="segmented">{["comfortable", "compact"].map((t) => <button key={t} className={s.density === t ? "on" : ""} onClick={() => { const n = { ...s, density: t }; setS(n); saveAll(n); }}>{t[0].toUpperCase() + t.slice(1)}</button>)}</div>
                </Row>
              </div>
            </div>
          )}
          {tab === "license" && licensingOn && (
            <div className="card">
              <h3><KeyRound />Licence server</h3>
              <div className="sub">Where XDM checks your licence. Leave empty to use the server this copy was built for. Licences are always verified with the publisher's signing key, so a different server can't unlock the app.</div>
              <input className="input mono" placeholder="https://licensing.example.com" value={s.license_server_url} onChange={(e) => up({ license_server_url: e.target.value })} />
            </div>
          )}
          {tab === "updates" && <UpdatesPanel />}
        </div>
      </div>
    </div>
  );
}

function BrowsersPanel({ s, up, save }: { s: Settings; up: (p: Partial<Settings>) => void; save: (s?: Settings) => Promise<void> }) {
  const toast = useToast();
  const [list, setList] = useState<BrowserStatus[]>([]);
  const [busy, setBusy] = useState(false);
  const load = () => api.browsers().then(setList).catch(() => {});
  useEffect(() => { load(); const t = setInterval(load, 3000); return () => clearInterval(t); }, []);
  const connectAll = async () => {
    setBusy(true);
    try { const r = await api.browserRegister(); toast("ok", r.length ? `Ready for ${r.join(", ")}` : "No supported browsers were found."); } catch (e) { toast("bad", errText(e)); }
    setBusy(false);
    load();
  };
  return (
    <div className="stack" data-testid="browsers">
      <div className="card">
        <h3><PlugZap />Browser Integration</h3>
        <div className="sub">With the XDM extension, links you click in your browser open here, and media on web pages can be sent with one click. There is nothing to connect by hand: XDM registers itself with every browser on this computer, and the extension finds it through your browser's own secure channel as soon as it is added.</div>
        <div className="list">
          {list.map((b) => (
            <div className="list-row" key={b.id} data-testid={`browser-${b.id}`}>
              <div className="iconbox"><Globe {...ICON} /></div>
              <div className="grow">
                <div className="row"><b>{b.name}</b>
                  {b.connected ? <span className="badge ok"><CheckCircle2 />Connected</span> : !b.supported ? <span className="badge">Not available yet</span> : !b.installed ? <span className="badge">Not installed</span> : b.host_registered ? <span className="badge warn">Waiting for the extension</span> : <span className="badge warn">Not set up</span>}
                </div>
                <div className="tiny muted">{b.note ?? (b.connected ? `Extension ${b.extension_version ?? ""} · last seen ${fmtDate(b.last_seen)}` : b.last_seen ? `Last connected ${fmtDate(b.last_seen)}` : b.installed ? (b.host_registered ? "XDM is ready for this browser. Add the extension and it connects by itself." : "Press “Connect browsers” to register XDM.") : "")}</div>
              </div>
              {b.supported && b.installed && !b.connected && (
                <button className="btn sm" onClick={() => api.openExtensionsPage(b.id).then(() => toast("info", b.id === "firefox" ? "In Firefox choose “Load Temporary Add-on” and pick manifest.json from the folder that opened." : "Turn on Developer mode, choose “Load unpacked” and pick the folder that opened.")).then(() => api.extensionFolder(b.id === "firefox" ? "firefox" : "chromium", true)).catch((e) => toast("bad", errText(e)))}>
                  <Puzzle size={14} strokeWidth={1.75} />Add extension<ExternalLink size={12} strokeWidth={1.75} />
                </button>
              )}
            </div>
          ))}
        </div>
        <div className="row" style={{ marginTop: 12 }}>
          <button className="btn primary" disabled={busy} onClick={connectAll}><PlugZap {...ICON} />Connect browsers</button>
          <span className="hint">Status is live: “Connected” only shows after the extension has talked to XDM in the last minute.</span>
        </div>
        <div className="list" style={{ marginTop: 12 }}>
          <Row title="Start XDM when a browser needs it" hint="When a browser with the extension opens and XDM is closed, XDM starts in the background, so the two are always connected. Off: XDM starts only when you send it a download."><Switch on={s.browser_autostart} onChange={(v) => { const n = { ...s, browser_autostart: v }; up(n); save(n); }} testId="browser-autostart" /></Row>
        </div>
        <div className="notice" style={{ marginTop: 12 }}><Info {...ICON} /><div>Until the extension is published in each browser's store, it's added from the folder XDM opens for you (a one-time step your browser requires). Safari needs a separately built Safari extension.</div></div>
      </div>
      <div className="card">
        <h3><AppWindow />Catching browser downloads</h3>
        <div className="list">
          <Row title="Open the download window when media is detected" hint="Off: XDM shows a notice and lists it under Detected Media. Nothing ever downloads without your click."><Switch on={s.prompt_on_detect} onChange={(v) => { const n = { ...s, prompt_on_detect: v }; up(n); save(n); }} testId="prompt-on-detect" /></Row>
          <Row title="Take over downloads from the browser" hint="Files of the types below, or larger than the size below, download in XDM instead."><Switch on={s.intercept_enabled} onChange={(v) => { const n = { ...s, intercept_enabled: v }; up(n); save(n); }} /></Row>
          <Row title="Minimum size" hint="In KB.">
            <input className="input" type="number" min={0} style={{ width: 100 }} value={s.intercept_min_size_kb} onChange={(e) => up({ intercept_min_size_kb: Number(e.target.value) })} />
          </Row>
        </div>
        <div className="field" style={{ marginTop: 12 }}>
          <label>File types</label>
          <input className="input mono" value={s.intercept_extensions.join(" ")} onChange={(e) => up({ intercept_extensions: e.target.value.split(/[\s,]+/).map((x) => x.replace(/^\./, "").toLowerCase()).filter(Boolean) })} />
        </div>
      </div>
    </div>
  );
}

const BROWSER_NAMES: Record<string, string> = { chrome: "Google Chrome", firefox: "Firefox", safari: "Safari", edge: "Microsoft Edge", brave: "Brave", chromium: "Chromium", opera: "Opera", vivaldi: "Vivaldi" };

function MediaPanel({ s, up, dirty }: { s: Settings; up: (p: Partial<Settings>) => void; dirty: boolean }) {
  const toast = useToast();
  const [tools, setTools] = useState<Awaited<ReturnType<typeof api.tools>> | null>(null);
  const [yt, setYt] = useState<YtdlpStatus | null>(null);
  const [installing, setInstalling] = useState(false);
  // Read again after settings are saved, so a newly chosen location shows at once.
  useEffect(() => { if (!dirty) { api.tools().then(setTools).catch(() => {}); api.ytdlpStatus().then(setYt).catch(() => {}); } }, [dirty]);
  const install = async () => {
    setInstalling(true);
    const poll = setInterval(() => { api.ytdlpStatus().then(setYt).catch(() => {}); }, 500);
    try {
      const st = await api.ytdlpInstall();
      setYt(st);
      toast("ok", `yt-dlp ${st.version ?? ""} is installed`);
    } catch (e) {
      toast("bad", errText(e));
      api.ytdlpStatus().then(setYt).catch(() => {});
    }
    clearInterval(poll);
    setInstalling(false);
  };
  const pct = yt?.progress != null ? Math.round(yt.progress * 100) : null;
  return (
    <div className="stack">
      <div className="card" data-testid="ytdlp-card">
        <h3><MonitorPlay />Video and music sites (yt-dlp)</h3>
        <div className="sub">yt-dlp is a free, open-source program that reads video and music sites such as YouTube, Vimeo, TikTok, Instagram, Facebook, X, Twitch, SoundCloud and many more. XDM runs it for links to those sites, then finishes and checks the file with FFmpeg. DRM-protected services (Netflix, Spotify and similar) stay unsupported.</div>
        {yt?.path ? (
          <div className="notice ok"><CheckCircle2 {...ICON} /><div>{yt.managed ? "Installed by XDM" : "Found on this computer"}: <span className="mono">{yt.path}</span><div className="tiny">{yt.version ? `Version ${yt.version}` : "The version couldn't be read — this copy may not run."}</div></div></div>
        ) : (
          <div className="notice warn"><AlertCircle {...ICON} /><div>yt-dlp isn't installed, so links to video and music sites can't be read yet.{yt && !yt.can_install ? " XDM can't install it automatically on this kind of computer; install it yourself and choose its location below." : ""}</div></div>
        )}
        {yt?.path && !tools?.ffmpeg && <div className="notice warn" style={{ marginTop: 8 }}><AlertCircle {...ICON} /><div>FFmpeg wasn't found. yt-dlp downloads need it to join video and sound and to finish the file.</div></div>}
        {yt?.path && !yt.js_runtime && <div className="notice warn" style={{ marginTop: 8 }}><AlertCircle {...ICON} /><div>No JavaScript runtime (Deno, Node.js or Bun) was found. YouTube needs one for all its formats; without it some videos won't download or only lower qualities appear. Other sites aren't affected.</div></div>}
        {yt?.can_install && (
          <div className="row" style={{ marginTop: 12 }}>
            <button className="btn primary" disabled={installing || yt.installing} onClick={install} data-testid="ytdlp-install">{installing || yt.installing ? <Loader2 {...ICON} className="spin" /> : <Download {...ICON} />}{installing || yt.installing ? (pct !== null ? `Downloading… ${pct}%` : "Installing…") : yt.managed ? "Update to the latest version" : yt.path ? "Install XDM's own copy" : "Install yt-dlp"}</button>
            {(installing || yt.installing) && pct !== null && <div className="bar"><i style={{ width: `${pct}%` }} /></div>}
            {!(installing || yt.installing) && <span className="small muted">The official release from GitHub, checked against its published SHA-256 list.</span>}
          </div>
        )}
        <div className="field" style={{ marginTop: 12 }}>
          <label>Use my own copy of yt-dlp</label>
          <div className="row">
            <input className="input mono grow" placeholder="Automatic" value={s.ytdlp_path} onChange={(e) => up({ ytdlp_path: e.target.value })} aria-label="yt-dlp location" />
            <button className="btn" onClick={async () => { const f = await open({ multiple: false }); if (typeof f === "string") up({ ytdlp_path: f }); }}>Choose…</button>
          </div>
        </div>
        <div className="list" style={{ marginTop: 8 }}>
          <Row title="Sign-in for private or age-restricted media" hint="When a download doesn't come from the browser extension, yt-dlp can read the cookies of a browser you're signed in to on this computer. Your system may ask for permission. Off by default.">
            <select className="input" style={{ width: 190 }} value={s.ytdlp_cookies_browser} onChange={(e) => up({ ytdlp_cookies_browser: e.target.value })} aria-label="Browser for sign-in cookies" data-testid="ytdlp-cookies">
              <option value="">Don't use</option>
              {(yt?.cookie_browsers ?? Object.keys(BROWSER_NAMES)).map((b) => <option key={b} value={b}>{BROWSER_NAMES[b] ?? b}</option>)}
            </select>
          </Row>
          {yt?.js_runtime && <Row title="JavaScript runtime for YouTube" hint={yt.js_runtime}><CheckCircle2 size={16} strokeWidth={1.75} /></Row>}
        </div>
      </div>
      <div className="card">
        <h3><Clapperboard />FFmpeg</h3>
        <div className="sub">FFmpeg merges separate video and audio, changes containers and converts formats.</div>
        {tools?.ffmpeg ? (
          <div className="notice ok"><CheckCircle2 {...ICON} /><div>Found: <span className="mono">{tools.ffmpeg}</span><div className="tiny">{tools.ffmpeg_version}</div></div></div>
        ) : (
          <div className="notice warn"><AlertCircle {...ICON} /><div>FFmpeg wasn't found. Plain downloads work, but video/audio conversion and merging need it. Install FFmpeg or choose its location below.</div></div>
        )}
        <div className="row" style={{ marginTop: 12 }}>
          <input className="input mono grow" placeholder="Automatic" value={s.ffmpeg_path} onChange={(e) => up({ ffmpeg_path: e.target.value })} />
          <button className="btn" onClick={async () => { const f = await open({ multiple: false }); if (typeof f === "string") up({ ffmpeg_path: f }); }}>Choose…</button>
        </div>
        <div className="list" style={{ marginTop: 8 }}>
          <Row title="Check that finished media plays" hint="Reads every finished video or audio file with FFprobe."><Switch on={s.verify_media} onChange={(v) => up({ verify_media: v })} /></Row>
        </div>
      </div>
      <div className="card">
        <h3><Globe />Supported sources</h3>
        <div className="sub">Each source has its own adapter. Sites without one are read by the yt-dlp engine when it's installed. DRM-protected services (for example Netflix or Spotify) and DRM-protected streams are refused with an explanation.</div>
        <div className="list">
          {tools?.adapters.map((a) => <div className="list-row" key={a.id}><div className="iconbox"><CheckCircle2 {...ICON} /></div><div className="grow"><div>{a.name}</div><div className="tiny muted">{a.description}</div></div></div>)}
        </div>
      </div>
    </div>
  );
}

function UpdatesPanel() {
  const toast = useToast();
  const [state, setState] = useState<string>("");
  const [info, setInfo] = useState<{ version: string; os: string; arch: string } | null>(null);
  useEffect(() => { api.appInfo().then(setInfo); }, []);
  const run = async () => {
    setState("Checking…");
    try {
      // Loaded only when asked: these plugins aren't part of the Android build.
      const { check } = await import("@tauri-apps/plugin-updater");
      const { relaunch } = await import("@tauri-apps/plugin-process");
      const u = await check();
      if (!u) { setState("You have the latest version."); return; }
      setState(`Version ${u.version} is available. Downloading and checking its signature…`);
      await u.downloadAndInstall();
      setState("Update installed. Restarting…");
      await relaunch();
    } catch (e) {
      setState("");
      toast("bad", `Couldn't check for updates: ${errText(e)}`);
    }
  };
  return (
    <div className="card">
      <h3><RefreshCw />About XDM</h3>
      <div className="sub"><b>XDM Manager</b> — Extreme Download Manager, version {info?.version} for {info?.os} ({info?.arch}). This release is free to use with every feature available; no licence key is needed. Updates are installed only if their digital signature matches the publisher's key; no update server is set up for this release yet, so checking will say so.</div>
      <div className="row"><button className="btn primary" onClick={run}><RefreshCw {...ICON} />Check for updates</button><span className="small muted">{state}</span></div>
    </div>
  );
}
