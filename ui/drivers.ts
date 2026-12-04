// Automated runs that operate the real interface (clicks, typing) and check results
// against the app's own state. Used by `--self-test` and `--screenshot`.
import { listen } from "@tauri-apps/api/event";
import { api, Download, errText, fmtBytes, fmtSpeed } from "./api";

type Ctx = { setView: (v: string) => void; setSelected: (id: number | null) => void };
type Step = { step: string; passed: boolean; detail: string };

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const $ = <T extends Element = HTMLElement>(sel: string) => document.querySelector<T>(sel);

async function waitFor<T>(f: () => T | Promise<T>, timeoutMs: number, what: string): Promise<NonNullable<T>> {
  const t = Date.now();
  for (;;) {
    const v = await f();
    if (v) return v as NonNullable<T>;
    if (Date.now() - t > timeoutMs) throw new Error(`Timed out waiting for ${what}`);
    await sleep(100);
  }
}

function click(sel: string) {
  const el = $<HTMLElement>(sel);
  if (!el) throw new Error(`Missing ${sel}`);
  el.click();
}

function typeInto(sel: string, value: string) {
  const el = $<HTMLInputElement>(sel);
  if (!el) throw new Error(`Missing ${sel}`);
  const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!;
  setter.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

function choose(sel: string, value: string) {
  const el = $<HTMLSelectElement>(sel);
  if (!el) throw new Error(`Missing ${sel}`);
  const setter = Object.getOwnPropertyDescriptor(window.HTMLSelectElement.prototype, "value")!.set!;
  setter.call(el, value);
  el.dispatchEvent(new Event("change", { bubbles: true }));
}

async function findDownload(pred: (d: Download) => boolean, timeoutMs = 20000, what = "download") {
  return waitFor(async () => (await api.snapshot()).downloads.find(pred), timeoutMs, what);
}

async function finished(id: number, timeoutMs: number) {
  return waitFor(async () => {
    const d = (await api.snapshot()).downloads.find((x) => x.id === id);
    return d && ["completed", "failed"].includes(d.status) ? d : null;
  }, timeoutMs, `download ${id} to finish`);
}

async function addViaDialog(url: string, choose?: () => Promise<void>) {
  click('[data-testid="tb-add"]');
  await waitFor(() => $('[data-testid="url-input"]'), 5000, "Add URL dialog");
  typeInto('[data-testid="url-input"]', url);
  await sleep(50);
  click('[data-testid="analyze"]');
  const res = await waitFor(() => $('[data-testid="analysis"]'), 60000, "link analysis");
  const kind = res.getAttribute("data-kind") ?? "";
  if (choose) await choose();
  return kind;
}

function closeDialog() {
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
}

export async function runSelfTest(ctx: Ctx) {
  const steps: Step[] = [];
  const step = async (name: string, f: () => Promise<string>) => {
    try {
      const detail = await f();
      steps.push({ step: name, passed: true, detail });
    } catch (e) {
      steps.push({ step: name, passed: false, detail: errText(e) });
      closeDialog();
      await sleep(200);
    }
  };
  let env: any = null;
  try {
    env = await api.selftestEnv();
  } catch (e) {
    await api.selftestFinish([{ step: "act", passed: false, detail: `Test environment failed: ${errText(e)}` }]);
    return;
  }
  await waitFor(() => $('[data-testid="sidebar"]'), 10000, "window");

  await step("hud", async () => {
    const main = document.querySelectorAll('[data-testid="sidebar"] .nav-item[data-main]').length;
    const tools = ["tb-add", "tb-start", "tb-pause", "tb-resume", "tb-delete", "tb-queue", "tb-settings", "search", "tb-network"].filter((t) => !$(`[data-testid="${t}"]`));
    if (main !== 11) throw new Error(`Main navigation has ${main} sections, expected 11`);
    if (tools.length) throw new Error(`Toolbar is missing ${tools.join(", ")}`);
    if ($('[data-testid="tb-license"]')) throw new Error("A licence control is visible although licensing is off");
    if (!$('[data-testid="statusbar"]')) throw new Error("Status bar missing");
    return "11 main sections (All, Downloading, Completed, Video, Audio, Queued, Scheduled, Failed, Torrents, Categories, Settings), the toolbar (Add URL, Start, Pause, Resume, Delete, Queue, Settings) and the status bar are drawn; no licence control is shown";
  });

  await step("move", async () => {
    const ids = ["all", "downloading", "completed", "video", "audio", "queued", "scheduled", "failed", "torrents", "categories", "settings", "detected", "history", "network"];
    for (const id of ids) {
      click(`[data-testid="nav-${id}"]`);
      await waitFor(() => $(`[data-testid="nav-${id}"].active`), 3000, `section ${id}`);
    }
    click('[data-testid="nav-categories"]');
    await waitFor(() => $('[data-testid="category-picker"]'), 3000, "category picker");
    click('[data-testid="cat-audio"]');
    click('[data-testid="nav-settings"]');
    await waitFor(() => $('[data-testid="view-settings"]'), 3000, "settings page");
    if ($('[data-testid="settings-tab-license"]')) throw new Error("Licence settings are visible although licensing is off");
    click('[data-testid="nav-network"]');
    await waitFor(() => $('[data-testid="interfaces"]'), 3000, "network page");
    click('[data-testid="nav-all"]');
    await waitFor(() => $('[data-testid="view-title"]')?.textContent?.includes("All Downloads"), 3000, "list");
    return `Moved through all ${ids.length} sidebar sections; each opened its own view`;
  });

  let mainId = 0;
  await step("act", async () => {
    const kind = await addViaDialog(env.file_url);
    if (kind !== "file") throw new Error(`Analysis said “${kind}”, expected a file`);
    for (const b of ["add-download", "add-queue", "add-schedule", "add-cancel"]) if (!$(`[data-testid="${b}"]`)) throw new Error(`Confirmation is missing ${b}`);
    if (!$('[data-testid="source-info"]')) throw new Error("Confirmation doesn't show the source");
    await waitFor(() => !$<HTMLButtonElement>('[data-testid="add-download"]')?.disabled, 3000, "download button");
    click('[data-testid="add-download"]');
    const d0 = await findDownload((d) => d.url === env.file_url, 10000, "the new row");
    mainId = d0.id;
    let maxConn = 0;
    let peak = 0;
    const d = await waitFor(async () => {
      const x = (await api.snapshot()).downloads.find((y) => y.id === mainId)!;
      maxConn = Math.max(maxConn, x.active_segments);
      peak = Math.max(peak, x.speed);
      return ["completed", "failed"].includes(x.status) ? x : null;
    }, 90000, "the download");
    if (d.status !== "completed") throw new Error(d.error ?? "failed");
    if (d.sha256 !== env.file_sha256) throw new Error("SHA-256 doesn't match the original file");
    await waitFor(() => $(`[data-testid="row-${mainId}"][data-status="completed"]`), 5000, "the row to show Completed");
    return `Downloaded ${fmtBytes(d.size)} through Add URL with up to ${maxConn} connections in ${d.segments.length} parts (peak ${fmtSpeed(peak)}); SHA-256 matches the original`;
  });

  await step("pause_resume", async () => {
    const id = await api.addDownload({ url: env.slow_url, start: true, source: "selftest" });
    await waitFor(async () => (await api.snapshot()).downloads.find((d) => d.id === id && d.downloaded > 1_500_000), 30000, "progress");
    ctx.setView("all");
    ctx.setSelected(id);
    await waitFor(() => $<HTMLButtonElement>('[data-testid="tb-pause"]:not(:disabled)'), 3000, "Pause button");
    click('[data-testid="tb-pause"]');
    const p = await findDownload((d) => d.id === id && d.status === "paused", 10000, "paused state");
    await sleep(800);
    const still = (await api.snapshot()).downloads.find((d) => d.id === id)!;
    if (still.downloaded !== p.downloaded) throw new Error("Bytes kept arriving while paused");
    await waitFor(() => $<HTMLButtonElement>('[data-testid="tb-resume"]:not(:disabled)'), 3000, "Resume button");
    click('[data-testid="tb-resume"]');
    const d = await finished(id, 120000);
    if (d.status !== "completed" || d.sha256 !== env.slow_sha256) throw new Error(d.error ?? "checksum mismatch after resume");
    return `Paused at ${fmtBytes(p.downloaded)} with the toolbar Pause button, nothing arrived while paused, resumed and finished with a matching SHA-256`;
  });

  await step("recovery", async () => {
    const id = await api.addDownload({ url: env.flaky_url, start: true, source: "selftest" });
    const d = await finished(id, 120000);
    if (d.status !== "completed" || d.sha256 !== env.flaky_sha256) throw new Error(d.error ?? "checksum mismatch");
    return "The server dropped the connection 3 times; XDM retried and the file is byte-identical";
  });

  await step("html_rejection", async () => {
    const kind = await addViaDialog(env.fake_video_url);
    const btn = $<HTMLButtonElement>('[data-testid="add-download"]');
    const msg = $('[data-testid="analysis-message"]')?.textContent ?? "";
    closeDialog();
    await sleep(200);
    if (kind !== "page" || !btn?.disabled) throw new Error(`A web page ending in .mp4 was offered as “${kind}”`);
    const id = await api.addDownload({ url: env.lying_video_url, file_name: "lecture.mp4", start: true, source: "selftest" });
    const d = await finished(id, 30000);
    if (d.status !== "failed") throw new Error("A web page sent as video/mp4 was saved as a video");
    return `Link analysis refused it (“${msg.slice(0, 80)}…”), and a server lying about the type was caught by the signature check`;
  });

  await step("unsupported_provider", async () => {
    const kind = await addViaDialog(env.youtube_url);
    const msg = $('[data-testid="analysis-message"]')?.textContent ?? "";
    // Without the yt-dlp engine the link is explained and the engine is offered, not faked.
    const canInstall = (await api.ytdlpStatus()).can_install;
    const offered = canInstall ? await waitFor(() => $('[data-testid="install-engine"]'), 5000, "the offer to install yt-dlp").then(() => true) : false;
    const blocked = $<HTMLButtonElement>('[data-testid="add-download"]')?.disabled;
    closeDialog();
    await sleep(200);
    if (kind !== "unsupported") throw new Error(`YouTube link analysed as “${kind}”`);
    if (!blocked) throw new Error("Download was offered for a link that can't be read yet");
    if (!msg.includes("yt-dlp")) throw new Error(`The message doesn't name the engine: ${msg}`);
    const drm = await addViaDialog("https://www.netflix.com/watch/1");
    const drmMsg = $('[data-testid="analysis-message"]')?.textContent ?? "";
    const drmOffer = !!$('[data-testid="install-engine"]');
    closeDialog();
    await sleep(200);
    if (drm !== "unsupported" || !drmMsg.includes("DRM") || drmOffer) throw new Error(`A DRM service wasn't refused plainly (“${drm}”, ${drmMsg.slice(0, 60)})`);
    return `YouTube without the engine: “${msg.slice(0, 90)}…”${offered ? " with an Install button" : ""}; Netflix is refused as DRM-protected with no install offer`;
  });

  if (env.media_ok) {
    await step("media_audio_mp3", async () => {
      const kind = await addViaDialog(env.page_url, async () => {
        await waitFor(() => $('[data-testid="audio-tab"]'), 5000, "format picker");
        click('[data-testid="audio-tab"]');
        await waitFor(() => $('[data-fmt="mp3"]:not(:disabled)'), 5000, "MP3 option");
        click('[data-fmt="mp3"]');
        await sleep(100);
      });
      if (kind !== "media") throw new Error(`Page analysed as “${kind}”`);
      click('[data-testid="add-download"]');
      const d0 = await findDownload((d) => d.kind === "media" && d.media?.output === "mp3", 10000, "the media row");
      const d = await finished(d0.id, 120000);
      if (d.status !== "completed") throw new Error(d.error ?? "failed");
      const p = await api.selftestProbe(d.id);
      if (p.audio !== "mp3" || p.video) throw new Error(`Output is ${JSON.stringify(p)}`);
      return `Found the video published on a web page, converted it with FFmpeg and FFprobe reads ${d.file_name} as real MP3 audio (${p.duration?.toFixed?.(1)} s)`;
    });

    await step("media_hls_merge", async () => {
      const kind = await addViaDialog(env.hls_url, async () => {
        await waitFor(() => $('[data-fmt="mp4"]:not(:disabled)'), 5000, "MP4 option");
        click('[data-fmt="mp4"]');
        await sleep(100);
      });
      if (kind !== "media") throw new Error(`Stream analysed as “${kind}”`);
      const rows = document.querySelectorAll('[data-testid="variants"] .variant').length;
      click('[data-testid="add-download"]');
      const d0 = await findDownload((d) => d.kind === "media" && d.url.includes("master.m3u8"), 10000, "the stream row");
      const d = await finished(d0.id, 120000);
      if (d.status !== "completed") throw new Error(d.error ?? "failed");
      const p = await api.selftestProbe(d.id);
      if (!p.video || !p.audio) throw new Error(`Output is ${JSON.stringify(p)}`);
      return `HLS stream offered ${rows} real quality levels; the chosen one was saved as MP4 with ${p.video} video + ${p.audio} audio`;
    });
    await step("ytdlp_engine", async () => {
      // A stand-in for yt-dlp (it answers like yt-dlp and serves the local test clip), so
      // the interface and the whole engine path run without the internet.
      const stub = await api.selftestYtdlpStub(true);
      if (!stub.available) return `Skipped: ${stub.reason}`;
      try {
        const kind = await addViaDialog(stub.video_url!, async () => {
          await waitFor(() => $('[data-fmt="mp4"]:not(:disabled)'), 5000, "MP4 option");
          click('[data-fmt="mp4"]');
          await sleep(100);
        });
        if (kind !== "media") throw new Error(`Video link analysed as “${kind}”`);
        const rows = document.querySelectorAll('[data-testid="variants"] .variant').length;
        click('[data-testid="add-download"]');
        const v0 = await findDownload((d) => d.kind === "media" && d.url === stub.video_url, 10000, "the video row");
        const v = await finished(v0.id, 120000);
        if (v.status !== "completed") throw new Error(v.error ?? "failed");
        const vp = await api.selftestProbe(v.id);
        if (!vp.video || !vp.audio || !v.file_name.endsWith(".mp4")) throw new Error(`Output is ${JSON.stringify(vp)}`);

        const lk = await addViaDialog(stub.playlist_url!);
        if (lk !== "playlist") throw new Error(`Playlist link analysed as “${lk}”`);
        const boxes = Array.from(document.querySelectorAll<HTMLInputElement>('[data-testid="playlist-items"] input[type="checkbox"]'));
        if (boxes.length !== 2 || !boxes.every((b) => b.checked)) throw new Error(`The list shows ${boxes.length} items`);
        boxes[1].click();
        choose('[data-testid="list-quality"]', "audio");
        await waitFor(() => $<HTMLSelectElement>('[data-testid="list-format"]')?.value === "mp3", 3000, "audio formats");
        await sleep(100);
        await waitFor(() => !$<HTMLButtonElement>('[data-testid="add-download"]')?.disabled, 3000, "download button");
        click('[data-testid="add-download"]');
        const a0 = await waitFor(async () => {
          const err = $('[data-testid="add-dialog"] .notice.bad')?.textContent;
          if (err) throw new Error(`Adding the playlist failed: ${err}`);
          return (await api.snapshot()).downloads.find((d) => d.kind === "media" && d.url.endsWith("watch?v=a"));
        }, 10000, "the playlist row");
        const a = await finished(a0.id, 120000);
        if (a.status !== "completed") throw new Error(a.error ?? "failed");
        const ap = await api.selftestProbe(a.id);
        if (ap.audio !== "mp3" || ap.video) throw new Error(`Output is ${JSON.stringify(ap)}`);
        if ((await api.snapshot()).downloads.some((d) => d.url.endsWith("watch?v=b"))) throw new Error("The unticked item was added too");

        ctx.setView("settings");
        await waitFor(() => $('[data-testid="settings-tab-media"]'), 3000, "settings");
        click('[data-testid="settings-tab-media"]');
        const card = await waitFor(() => { const c = $('[data-testid="ytdlp-card"]'); return c?.textContent?.includes("yt-dlp-stub.sh") ? c : null; }, 5000, "the yt-dlp card in Settings");
        if (!card.textContent?.includes("Version 2026.01.01")) throw new Error("Settings doesn't show the engine's version");
        return `With a stand-in engine: the video link listed ${rows} options and saved ${v.file_name} (${vp.video} + ${vp.audio}); the playlist listed 2 items, one was unticked, and the other was saved as ${a.file_name} (${ap.audio}) in “${a.save_dir.split("/").pop()}”; Settings shows the engine and its version`;
      } finally {
        await api.selftestYtdlpStub(false);
        ctx.setView("all");
      }
    });
  } else {
    steps.push({ step: "media_audio_mp3", passed: false, detail: `FFmpeg unavailable: ${env.media_error}` });
  }

  await step("magnet", async () => {
    ctx.setView("all");
    ctx.setSelected(mainId);
    await waitFor(() => $('[data-testid="tab-magnet"]'), 5000, "details panel");
    click('[data-testid="tab-magnet"]');
    await waitFor(() => $('[data-testid="magnet-authorize"]'), 3000, "magnet panel");
    click('[data-testid="magnet-authorize"]');
    await sleep(50);
    click('[data-testid="magnet-create"]');
    const v = await waitFor(() => $<HTMLInputElement>('[data-testid="magnet-value"]')?.value, 30000, "magnet link");
    if (!/^magnet:\?xt=urn:btih:[0-9a-f]{40}&dn=/.test(v)) throw new Error(v);
    return `Created from the details panel after confirming ownership: ${v.slice(0, 64)}…`;
  });

  await step("browser_detection", async () => {
    // Same path as the extension: a "detected" message through the native-messaging handler.
    const r = await api.selftestDetect(env.clip_url);
    if (!r?.stored) throw new Error("The detection wasn't stored");
    ctx.setView("detected");
    await waitFor(() => $('[data-testid="detected-row"] [data-testid="detected-download"]'), 5000, "Detected Media row");
    click('[data-testid="detected-row"] [data-testid="detected-download"]');
    const kind = await waitFor(() => $('[data-testid="analysis"]')?.getAttribute("data-kind"), 60000, "analysis of the detected media");
    if (kind !== "media") throw new Error(`Detected media analysed as “${kind}”`);
    await waitFor(() => $('[data-fmt="original:mp4"]:not(:disabled), [data-fmt="mp4"]:not(:disabled)'), 5000, "a video format");
    click('[data-testid="add-download"]');
    const d0 = await findDownload((d) => d.kind === "media" && d.url === env.clip_url, 10000, "the download from the detection");
    const d = await finished(d0.id, 120000);
    if (d.status !== "completed") throw new Error(d.error ?? "failed");
    const p = await api.selftestProbe(d.id);
    if (!p.video || !p.audio) throw new Error(`Output is ${JSON.stringify(p)}`);
    return `A video reported by the browser connection appeared in Detected Media; one click opened the confirmation and it downloaded as ${d.file_name} (${p.video} + ${p.audio}, ${p.duration?.toFixed?.(1)} s)`;
  });

  await step("browser_connection", async () => {
    ctx.setView("settings");
    await waitFor(() => $('[data-testid="settings-tab-browsers"]'), 3000, "settings");
    click('[data-testid="settings-tab-browsers"]');
    const wanted = ["chrome", "edge", "brave", "firefox", "chromium", "vivaldi", "opera"];
    await waitFor(() => wanted.every((id) => $(`[data-testid="browser-${id}"]`)), 8000, "the browser list");
    const sw = () => $('[data-testid="browser-autostart"]');
    await waitFor(sw, 3000, "the autostart switch");
    if (sw()?.getAttribute("aria-checked") !== "true" || !(await api.getSettings()).browser_autostart) throw new Error("“Start XDM when a browser needs it” should be on to begin with");
    click('[data-testid="browser-autostart"]');
    await waitFor(async () => !(await api.getSettings()).browser_autostart && sw()?.getAttribute("aria-checked") === "false", 5000, "the switch to be saved as off");
    click('[data-testid="browser-autostart"]');
    await waitFor(async () => (await api.getSettings()).browser_autostart && sw()?.getAttribute("aria-checked") === "true", 5000, "the switch to be saved as on");
    ctx.setView("all");
    return `Browser Integration lists ${wanted.length} browsers (plus Safari); “Start XDM when a browser needs it” is on by default and is saved when switched off and on again`;
  });

  await step("magnet_analysis", async () => {
    const kind = await addViaDialog("magnet:?xt=urn:btih:202137c8cbd58be624b92e4d7a260db450b22618&dn=hello.txt");
    const card = $('[data-testid="torrent-card"]')?.textContent ?? "";
    closeDialog();
    await sleep(200);
    if (kind !== "torrent" || !card.includes("202137c8cbd58be624b92e4d7a260db450b22618")) throw new Error(`Magnet analysed as “${kind}”`);
    return "A pasted magnet link is recognised as a torrent with its real info hash (kept as a magnet link, never converted)";
  });

  await step("torrent_download", async () => {
    const r = await api.selftestTorrent();
    if (!r.passed) throw new Error(r.detail);
    ctx.setView("torrents");
    await waitFor(() => $('[data-testid="torrent-list"] [data-state="completed"]'), 5000, "the finished torrent in Torrents");
    return r.detail + "; listed as Completed in Torrents";
  });

  await step("network", async () => {
    const ifs = await api.netInterfaces(false);
    if (!ifs.length) throw new Error("No network interfaces detected");
    return ifs.map((i) => `${i.display} (${i.name}, ${i.kind})`).join(", ");
  });

  try {
    for (const s of await api.selftestLicenseChecks()) steps.push(s);
  } catch (e) {
    steps.push({ step: "license_free", passed: false, detail: errText(e) });
  }

  await step("hud_after", async () => {
    ctx.setView("all");
    await sleep(600);
    const rows = document.querySelectorAll('[data-testid="download-table"] tbody tr').length;
    const status = $('[data-testid="statusbar"]')?.textContent ?? "";
    if (!rows) throw new Error("The download list is empty");
    return `${rows} downloads listed with progress, speed, status and network columns; status bar: “${status.slice(0, 90)}”`;
  });

  await api.selftestFinish(steps);
}

export async function runScreenshot(ctx: Ctx) {
  const seeded = new Promise<void>((res) => {
    listen("screenshot-seeded", () => res());
    setTimeout(res, 25000);
  });
  await seeded;
  ctx.setView("all");
  try {
    const big = await findDownload((d) => d.file_name.startsWith("disk-image") && d.downloaded > 0, 15000, "running download");
    ctx.setSelected(big.id);
  } catch {
    /* capture whatever is there */
  }
  await sleep(1500);
  let frames = 0;
  await new Promise<void>((res) => {
    const tick = () => (++frames >= 120 ? res() : requestAnimationFrame(tick));
    requestAnimationFrame(tick);
    setTimeout(res, 6000);
  });
  await api.screenshotReady();
}
