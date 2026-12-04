import { useEffect, useState } from "react";
import { AlertCircle, CheckCircle2, Clipboard, Download, Film, FolderOpen, Globe, Link2, ListOrdered, ListVideo, Loader2, Magnet, Music, Search, Ban, CircleAlert, Clock } from "lucide-react";
import { readText } from "@tauri-apps/plugin-clipboard-manager";
import { open } from "@tauri-apps/plugin-dialog";
import { Analysis, api, Download as Dl, errText, fmtBytes, fmtDate, fmtDuration, Queue, Variant, YtdlpStatus } from "./api";
import { Dialog, FileIcon, ICON, useToast } from "./common";

export type AddPrefill = { url: string; referrer?: string | null; cookies?: string | null; user_agent?: string | null; analyze?: boolean };

const FORMAT_NAMES: Record<string, string> = { mp4: "MP4", mkv: "MKV", webm: "WebM", mov: "MOV", m4v: "M4V", avi: "AVI", mp3: "MP3", m4a: "M4A", aac: "AAC", wav: "WAV", flac: "FLAC", opus: "Opus", ogg: "OGG" };

// Choices for a playlist, whose items are only read one by one when each download starts.
const LIST_QUALITIES: [string, string][] = [["best", "Best available"], ["2160", "Up to 2160p (4K)"], ["1440", "Up to 1440p"], ["1080", "Up to 1080p"], ["720", "Up to 720p"], ["480", "Up to 480p"], ["360", "Up to 360p"], ["audio", "Audio only"]];
const LIST_VIDEO_FORMATS = ["mp4", "mkv", "webm", "original"];
const LIST_AUDIO_FORMATS = ["mp3", "m4a", "opus", "flac", "wav", "original"];

function fmtLabel(ext: string) {
  if (ext.startsWith("original")) {
    const real = ext.split(":")[1];
    return `Original${real ? ` (${FORMAT_NAMES[real] ?? real.toUpperCase()})` : ""}`;
  }
  return FORMAT_NAMES[ext] ?? ext.toUpperCase();
}

export function AddUrlDialog({ prefill, queues, onClose, onAdded, onTorrent, onSchedule }: { prefill?: AddPrefill | null; queues: Queue[]; onClose: () => void; onAdded: (id: number) => void; onTorrent?: () => void; onSchedule?: (queueId: number) => void }) {
  const toast = useToast();
  const [url, setUrl] = useState(prefill?.url ?? "");
  const [busy, setBusy] = useState(false);
  const [a, setA] = useState<Analysis | null>(null);
  const [dup, setDup] = useState<Dl | null>(null);
  const [variantId, setVariantId] = useState<string>("");
  const [audioOnly, setAudioOnly] = useState(false);
  const [output, setOutput] = useState("");
  const [name, setName] = useState("");
  const [dir, setDir] = useState("");
  const [queueId, setQueueId] = useState<string>(queues[0] ? String(queues[0].id) : "");
  const [defaultDir, setDefaultDir] = useState("");
  useEffect(() => { api.appInfo().then((i) => setDefaultDir(i.download_dir)).catch(() => {}); }, []);
  const [error, setError] = useState<string | null>(null);
  // Playlist: which items, and the quality and format applied to all of them.
  const [picked, setPicked] = useState<Set<number>>(new Set());
  const [listQuality, setListQuality] = useState("1080");
  const [listVideoFormat, setListVideoFormat] = useState("mp4");
  const [listAudioFormat, setListAudioFormat] = useState("mp3");
  const [engine, setEngine] = useState<YtdlpStatus | null>(null);
  const [installing, setInstalling] = useState(false);

  const analyze = async (u = url) => {
    if (!u.trim()) return;
    setBusy(true);
    setError(null);
    setA(null);
    try {
      const [res, d] = await Promise.all([api.analyze({ url: u.trim(), referrer: prefill?.referrer, cookies: prefill?.cookies, user_agent: prefill?.user_agent }), api.checkDuplicate(u.trim())]);
      setA(res);
      setDup(d);
      setName(res.file && res.kind === "file" ? res.file.file_name : "");
      if (res.media) {
        const first = res.media.variants.find((v) => v.kind !== "audio") ?? res.media.variants[0];
        setVariantId(first?.id ?? "");
        setAudioOnly(!first || first.kind === "audio");
        setName(res.media.title ?? "");
      }
      setPicked(new Set(res.playlist ? res.playlist.entries.map((e) => e.index) : []));
      if (res.needs_ytdlp) api.ytdlpStatus().then(setEngine).catch(() => {});
    } catch (e) {
      setError(errText(e));
    }
    setBusy(false);
  };

  useEffect(() => {
    if (prefill?.url && prefill.analyze !== false) analyze(prefill.url);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const variant: Variant | undefined = a?.media?.variants.find((v) => v.id === variantId);
  const choices = variant ? (audioOnly ? variant.audio_outputs : variant.video_outputs) : [];
  useEffect(() => {
    if (!choices.length) return;
    if (!choices.some((c) => c.ext === output && c.available)) {
      const pref = audioOnly ? ["mp3", "m4a"] : ["mp4", "mkv"];
      const pick = choices.find((c) => c.available && c.mode === "copy" && pref.includes(c.ext)) ?? choices.find((c) => c.available && pref.includes(c.ext)) ?? choices.find((c) => c.available);
      setOutput(pick?.ext ?? "");
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [variantId, audioOnly, a]);
  const choice = choices.find((c) => c.ext === output);

  // Install XDM's own copy of the yt-dlp engine, then read the link again with it.
  const installEngine = async () => {
    setInstalling(true);
    setError(null);
    const poll = setInterval(() => { api.ytdlpStatus().then(setEngine).catch(() => {}); }, 500);
    try {
      const st = await api.ytdlpInstall();
      setEngine(st);
      toast("ok", `yt-dlp ${st.version ?? ""} installed`);
      clearInterval(poll);
      setInstalling(false);
      await analyze();
    } catch (e) {
      clearInterval(poll);
      setInstalling(false);
      setError(errText(e));
    }
  };

  // Video and audio each remember their own format, so the one shown always fits the quality.
  const listAudio = listQuality === "audio";
  const listFormats = listAudio ? LIST_AUDIO_FORMATS : LIST_VIDEO_FORMATS;
  const listFormat = listAudio ? listAudioFormat : listVideoFormat;
  const setListFormat = listAudio ? setListAudioFormat : setListVideoFormat;
  const togglePick = (i: number) => setPicked((old) => { const n = new Set(old); if (n.has(i)) n.delete(i); else n.add(i); return n; });

  const paste = async () => {
    try {
      const t = (await readText())?.trim() ?? "";
      if (t) {
        setUrl(t);
        analyze(t);
      } else toast("info", "The clipboard is empty.");
    } catch {
      toast("bad", "Couldn't read the clipboard.");
    }
  };

  const pickDir = async () => {
    const d = await open({ directory: true, multiple: false });
    if (typeof d === "string") setDir(d);
  };

  // how: "now" starts at once; "queue" adds to the chosen queue; "schedule" adds to the
  // queue and opens its schedule.
  const submit = async (how: "now" | "queue" | "schedule") => {
    if (!a) return;
    setBusy(true);
    try {
      if (a.kind === "torrent" && a.torrent) {
        await api.torrentAdd(a.torrent.source);
        toast("ok", "Torrent added");
        onTorrent?.();
        onClose();
        setBusy(false);
        return;
      }
      let id: number;
      const q = how === "now" ? null : queueId ? Number(queueId) : queues[0]?.id ?? null;
      const start = how === "now";
      if (a.kind === "playlist" && a.playlist) {
        const indexes = a.playlist.entries.map((e) => e.index).filter((i) => picked.has(i));
        const ids = await api.addPlaylist({ analysisId: a.id, indexes, quality: listQuality, output: listFormat, saveDir: dir || null, queueId: q, start: start || q !== null });
        const qn = queues.find((x) => x.id === q)?.name ?? "the queue";
        toast("ok", how === "now" ? `${ids.length} download${ids.length === 1 ? "" : "s"} added — they start in turn` : `${ids.length} item${ids.length === 1 ? "" : "s"} added to ${qn}`);
        if (ids[0] !== undefined) onAdded(ids[0]);
        if (how === "schedule" && q !== null) onSchedule?.(q);
        onClose();
        setBusy(false);
        return;
      }
      if (a.kind === "media" && variant) {
        id = await api.addMedia({ analysisId: a.id, variantId: variant.id, output, audioOnly, fileName: name || null, saveDir: dir || null, queueId: q, start: start || q !== null });
      } else {
        id = await api.addDownload({ url: a.input_url, file_name: name || null, save_dir: dir || null, queue_id: q, start: start || q !== null, size: a.file?.size ?? null, mime: a.file?.mime ?? null, referrer: prefill?.referrer ?? null, cookies: prefill?.cookies ?? null, user_agent: prefill?.user_agent ?? null, source: "add-url" });
      }
      const qName = queues.find((x) => x.id === q)?.name ?? "the queue";
      toast("ok", how === "now" ? "Download started" : how === "queue" ? `Added to ${qName}` : `Added to ${qName} — set when it runs`);
      onAdded(id);
      if (how === "schedule" && q !== null) onSchedule?.(q);
      onClose();
    } catch (e) {
      setError(errText(e));
    }
    setBusy(false);
  };

  const canDownload = a && ((a.kind === "file") || (a.kind === "torrent" && !!a.torrent) || (a.kind === "media" && variant && choice?.available) || (a.kind === "playlist" && picked.size > 0) || (a.kind === "page" && a.file && name.endsWith(".html")));
  const videos = a?.media?.variants.filter((v) => v.kind !== "audio") ?? [];
  const audios = a?.media?.variants.filter((v) => v.kind === "audio") ?? [];

  const isTorrent = a?.kind === "torrent";
  const footer = (
    <>
      {!isTorrent && (
        <select className="input" style={{ width: 170 }} value={queueId} onChange={(e) => setQueueId(e.target.value)} title="Queue used by Add to Queue and Schedule" aria-label="Queue">
          {queues.map((q) => <option key={q.id} value={q.id}>{q.name}</option>)}
        </select>
      )}
      <div className="grow" />
      <button className="btn" onClick={onClose} data-testid="add-cancel">Cancel</button>
      {!isTorrent && <button className="btn" disabled={!canDownload || busy || !queues.length} data-testid="add-schedule" onClick={() => submit("schedule")} title="Add to the queue and choose when it runs"><Clock {...ICON} />Schedule</button>}
      {!isTorrent && <button className="btn" disabled={!canDownload || busy || !queues.length} data-testid="add-queue" onClick={() => submit("queue")} title="Add to the queue without starting"><ListOrdered {...ICON} />Add to Queue</button>}
      <button className="btn primary" disabled={!canDownload || busy} data-testid="add-download" onClick={() => submit("now")}><Download {...ICON} />Download Now</button>
    </>
  );
  const sourceSite = (() => { try { return new URL(prefill?.referrer || a?.final_url || a?.input_url || "").host; } catch { return ""; } })();

  return (
    <Dialog title="Add URL" icon={<Link2 size={18} strokeWidth={1.75} />} onClose={onClose} wide footer={footer} testId="add-dialog">
      <div className="row">
        <input className="input grow" autoFocus placeholder="Paste a download link or a web page address" value={url} data-testid="url-input" onChange={(e) => setUrl(e.target.value)} onKeyDown={(e) => e.key === "Enter" && analyze()} />
        <button className="btn" onClick={paste} title="Paste from clipboard"><Clipboard {...ICON} />Paste</button>
        <button className="btn primary" onClick={() => analyze()} disabled={busy || !url.trim()} data-testid="analyze"><Search {...ICON} />{busy && !a ? "Checking…" : "Analyze"}</button>
      </div>

      {busy && !a && <div className="notice"><Loader2 {...ICON} className="spin" /><div>Checking what this link really is — following redirects and reading the server's answer…</div></div>}
      {error && <div className="notice bad"><AlertCircle {...ICON} /><div>{error}</div></div>}

      {a && (
        <div data-testid="analysis" data-kind={a.kind}>
          <div className="steps" style={{ marginBottom: 12 }}>
            {a.steps.map((s, i) => (
              <div className="step" key={i}>
                {s.ok ? <CheckCircle2 className="ok" /> : <CircleAlert className="no" />}
                <span>{s.name}</span>
                <span className="d" title={s.detail}>{s.detail}</span>
              </div>
            ))}
          </div>

          {dup && (
            <div className="notice warn" style={{ marginBottom: 12 }}><AlertCircle {...ICON} /><div>{dup.status === "completed" ? `You downloaded this link on ${fmtDate(dup.completed_at)} as “${dup.file_name}”. Downloading again saves a new copy.` : `This link is already in your list (“${dup.file_name}”, ${dup.status}).`}</div></div>
          )}

          {(a.kind === "unsupported" || a.kind === "error") && (
            <div className="stack">
              {a.provider && (a.provider.title || a.provider.thumbnail) && (
                <div className="media-head" data-testid="provider-card">
                  <div className="thumb" style={a.provider.thumbnail ? { backgroundImage: `url("${a.provider.thumbnail}")` } : undefined}>{!a.provider.thumbnail && <Film size={24} strokeWidth={1.5} />}</div>
                  <div className="grow">
                    <div><b>{a.provider.title}</b></div>
                    <div className="small muted">{a.provider.author ? `${a.provider.author} · ` : ""}{a.provider.name} — details from its official public API</div>
                  </div>
                </div>
              )}
              <div className={`notice ${a.needs_ytdlp ? "warn" : "bad"}`} data-testid="analysis-message">{a.needs_ytdlp ? <AlertCircle {...ICON} /> : <Ban {...ICON} />}<div>{a.message}</div></div>
              {a.needs_ytdlp && <EngineInstall engine={engine} installing={installing} onInstall={installEngine} />}
              {a.provider && a.provider.official_options.length > 0 && (
                <div className="row wrap">
                  {a.provider.official_options.map(([label, href]) => (
                    <button key={href + label} className="btn sm" onClick={() => api.openExternal(href).catch((e) => toast("bad", errText(e)))}><Globe size={14} strokeWidth={1.75} />{label}</button>
                  ))}
                </div>
              )}
            </div>
          )}

          {a.kind === "torrent" && a.torrent && (
            <div className="card" style={{ padding: 12 }} data-testid="torrent-card">
              <div className="row" style={{ gap: 12 }}>
                <div className="iconbox"><Magnet {...ICON} /></div>
                <div className="grow">
                  <div><b>{a.torrent.name || "Torrent"}</b></div>
                  <div className="tiny muted mono">{a.torrent.info_hash ? `Info hash ${a.torrent.info_hash}` : a.torrent.source}</div>
                </div>
              </div>
              <div className="hint" style={{ marginTop: 8 }}>This is downloaded with XDM's BitTorrent engine from other people sharing it. Files arrive in your Torrents folder. Only download content you're allowed to.</div>
            </div>
          )}

          {a.kind === "page" && (
            <div className="stack">
              <div className="notice warn" data-testid="analysis-message"><Globe {...ICON} /><div>{a.message}</div></div>
              {a.needs_ytdlp && <EngineInstall engine={engine} installing={installing} onInstall={installEngine} />}
              {a.file && (
                <label className="check"><input type="checkbox" checked={name.endsWith(".html")} onChange={(e) => setName(e.target.checked ? a.file!.file_name : "")} />Save the web page itself as an HTML file instead</label>
              )}
            </div>
          )}

          {a.kind === "file" && a.file && (
            <div className="card" style={{ padding: 12 }}>
              <div className="row" style={{ gap: 12 }}>
                <FileIcon category={a.file.category} />
                <div className="grow">
                  <input className="input" value={name} onChange={(e) => setName(e.target.value)} aria-label="File name" />
                </div>
                <div className="small muted" style={{ width: 120, textAlign: "right" }}>{fmtBytes(a.file.size)}</div>
              </div>
              <div className="row small muted" style={{ marginTop: 8, gap: 16 }}>
                <span>{a.file.mime ?? "Unknown type"}</span>
                <span>{a.file.resumable ? "Multi-part download and resume supported" : "Single connection (the server doesn't support resuming)"}</span>
              </div>
            </div>
          )}

          {a.kind === "media" && a.media && (
            <div className="stack">
              <div className="media-head">
                <div className="thumb" style={a.media.thumbnail ? { backgroundImage: `url("${a.media.thumbnail}")` } : undefined}>{!a.media.thumbnail && <Film size={24} strokeWidth={1.5} />}</div>
                <div className="grow">
                  <input className="input" value={name} onChange={(e) => setName(e.target.value)} aria-label="Title" placeholder="File name" />
                  <div className="row small muted" style={{ marginTop: 6, gap: 12 }}>
                    <span>{a.media.provider}</span>
                    <span>Duration {fmtDuration(a.media.duration)}</span>
                    <span>{a.media.variants.length} option{a.media.variants.length === 1 ? "" : "s"}</span>
                  </div>
                </div>
              </div>

              <div className="row">
                <div className="segmented">
                  <button className={!audioOnly ? "on" : ""} disabled={!videos.length} onClick={() => { setAudioOnly(false); if (variant?.kind === "audio" && videos[0]) setVariantId(videos[0].id); }}><Film size={14} strokeWidth={1.75} />Video</button>
                  <button className={audioOnly ? "on" : ""} data-testid="audio-tab" onClick={() => setAudioOnly(true)}><Music size={14} strokeWidth={1.75} />Audio only</button>
                </div>
                <div className="grow" />
                <span className="tiny muted">Only formats that exist in the source, or that FFmpeg can really produce, are listed.</span>
              </div>

              <div className="variants" data-testid="variants">
                {(audioOnly ? [...audios, ...videos.filter((v) => v.acodec)] : videos).map((v) => (
                  <label key={v.id} className={`variant ${v.id === variantId ? "on" : ""}`}>
                    <input type="radio" name="variant" checked={v.id === variantId} onChange={() => setVariantId(v.id)} />
                    <span><b>{audioOnly && v.kind !== "audio" ? `Audio from ${v.label}` : v.label}</b>{v.width && v.height ? <span className="muted"> · {v.width}×{v.height}</span> : null}{v.separate_audio && !audioOnly ? <span className="badge info" style={{ marginLeft: 8 }}>video + separate audio</span> : null}</span>
                    <span className="muted">{[v.vcodec?.toUpperCase(), v.acodec?.toUpperCase()].filter(Boolean).join(" + ") || "—"}</span>
                    <span className="muted" style={{ textAlign: "right" }}>{v.size ? fmtBytes(v.size) : v.bitrate ? `${Math.round(v.bitrate / 1000)} kbps` : "size not stated"}</span>
                  </label>
                ))}
              </div>

              <div className="field">
                <label>Save as</label>
                <div className="formats" data-testid="formats">
                  {choices.map((c) => (
                    <button key={c.ext} className={`fmt ${c.ext === output ? "on" : ""}`} disabled={!c.available} title={c.description} data-fmt={c.ext} onClick={() => setOutput(c.ext)}>{fmtLabel(c.ext)}</button>
                  ))}
                </div>
                {choice && <div className="hint">{choice.mode === "copy" ? "✓ " : "⚙ "}{choice.description}{choice.mode === "transcode" ? " — this re-encodes the media, which takes longer." : ""}</div>}
              </div>
            </div>
          )}

          {a.kind === "playlist" && a.playlist && (
            <div className="stack" data-testid="playlist">
              <div className="row" style={{ gap: 12 }}>
                <div className="iconbox"><ListVideo {...ICON} /></div>
                <div className="grow">
                  <div><b>{a.playlist.title || "Playlist"}</b></div>
                  <div className="small muted">{[a.playlist.uploader, a.playlist.provider, `${a.playlist.entries.length} item${a.playlist.entries.length === 1 ? "" : "s"}`].filter(Boolean).join(" · ")}</div>
                </div>
              </div>
              {a.playlist.truncated && <div className="notice warn"><AlertCircle {...ICON} /><div>This list is longer than {a.playlist.entries.length} items. Only the first {a.playlist.entries.length} are shown.</div></div>}
              <div className="row small">
                <span className="muted grow">{picked.size} of {a.playlist.entries.length} selected</span>
                <button className="btn sm" onClick={() => setPicked(new Set(a.playlist!.entries.map((e) => e.index)))}>Select all</button>
                <button className="btn sm" onClick={() => setPicked(new Set())}>Select none</button>
              </div>
              <div className="variants playlist-items" data-testid="playlist-items">
                {a.playlist.entries.map((e, n) => (
                  <label key={e.index} className={`variant pl ${picked.has(e.index) ? "on" : ""}`}>
                    <input type="checkbox" checked={picked.has(e.index)} onChange={() => togglePick(e.index)} />
                    <span className="muted">{n + 1}</span>
                    <span className="pl-title" title={e.title}>{e.title}</span>
                    <span className="muted" style={{ textAlign: "right" }}>{e.duration ? fmtDuration(e.duration) : ""}</span>
                  </label>
                ))}
              </div>
              <div className="row" style={{ gap: 12 }}>
                <div className="field grow">
                  <label htmlFor="list-quality">Quality</label>
                  <select id="list-quality" className="input" value={listQuality} data-testid="list-quality" onChange={(e) => setListQuality(e.target.value)}>
                    {LIST_QUALITIES.map(([v, l]) => <option key={v} value={v}>{l}</option>)}
                  </select>
                </div>
                <div className="field grow">
                  <label htmlFor="list-format">Save as</label>
                  <select id="list-format" className="input" value={listFormat} data-testid="list-format" onChange={(e) => setListFormat(e.target.value)}>
                    {listFormats.map((f) => <option key={f} value={f}>{f === "original" ? "Original (no conversion)" : FORMAT_NAMES[f] ?? f.toUpperCase()}</option>)}
                  </select>
                </div>
              </div>
              <div className="hint">Each item is read when its download starts, and gets the best real format within this limit. If an item can't be saved in the chosen format without converting, it is converted, which takes longer.</div>
            </div>
          )}

          {(a.kind === "file" || a.kind === "media" || a.kind === "page" || a.kind === "playlist") && (
            <div className="row small" style={{ marginTop: 12 }} data-testid="source-info">
              <span className="label" style={{ width: 70 }}>Source</span>
              <span className="muted grow">{sourceSite || "—"}</span>
            </div>
          )}
          {(a.kind === "file" || a.kind === "media" || a.kind === "page" || a.kind === "playlist") && (
            <div className="row" style={{ marginTop: 8 }}>
              <span className="label" style={{ width: 70 }}>Save to</span>
              <input className="input grow mono" placeholder={a.kind === "playlist" ? "Automatic (a folder named after the list)" : defaultDir ? `${defaultDir} (sorted into a folder by type)` : "Automatic (sorted by type)"} value={dir} onChange={(e) => setDir(e.target.value)} />
              <button className="btn" onClick={pickDir}><FolderOpen {...ICON} />Choose…</button>
            </div>
          )}
        </div>
      )}
    </Dialog>
  );
}

/// Offer to install the yt-dlp engine when a link needs it.
function EngineInstall({ engine, installing, onInstall }: { engine: YtdlpStatus | null; installing: boolean; onInstall: () => void }) {
  const pct = engine?.progress != null ? Math.round(engine.progress * 100) : null;
  if (engine && !engine.can_install) {
    return <div className="hint">XDM can't install yt-dlp automatically on this kind of computer. Install it yourself and set its location in Settings → Video &amp; audio.</div>;
  }
  return (
    <div className="stack" data-testid="engine-install">
      <div className="row">
        <button className="btn primary" disabled={installing} onClick={onInstall} data-testid="install-engine">{installing ? <Loader2 {...ICON} className="spin" /> : <Download {...ICON} />}{installing ? (pct !== null ? `Downloading yt-dlp… ${pct}%` : "Installing yt-dlp…") : "Install the yt-dlp engine"}</button>
        {installing && pct !== null && <div className="bar"><i style={{ width: `${pct}%` }} /></div>}
      </div>
      <div className="hint">yt-dlp is a free, open-source program that reads video and music sites. XDM downloads the official release from GitHub (about 50 MB on a Mac), checks it against the publisher's SHA-256 list and keeps it in its own data folder. DRM-protected services stay unsupported.</div>
    </div>
  );
}
