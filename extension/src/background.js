/*
 * XDM Manager Integration - background script.
 *
 * The same file runs as:
 *   - the Manifest V3 service worker in Chromium browsers (Chrome, Edge, Brave, Opera, Vivaldi),
 *   - the MV3 event page script in Firefox (background.scripts),
 *   - the background script of the Safari build (best effort; Safari lacks some APIs).
 *
 * All listeners are registered synchronously at top level so that a suspended
 * worker/event page is woken up correctly. Every API is used in its promise form
 * (MV3 Chromium, Firefox and Safari all return promises), and optional APIs are
 * feature-checked before use.
 */
'use strict';

const api = globalThis.browser ?? globalThis.chrome;
const IS_FIREFOX = typeof api.runtime.getBrowserInfo === 'function';

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

const HOST_NAME = 'com.xdmmanager.host';
const EXT_VERSION = api.runtime.getManifest().version;
const ACK_TIMEOUT_MS = 15000;
const FORMATS_TIMEOUT_MS = 90000;
const PING_INTERVAL_MS = 25000;
// While XDM is closed, ask more often so opening it shows as connected within seconds.
const PING_WHILE_CLOSED_MS = 5000;
const BACKOFF_MIN_MS = 1000;
const BACKOFF_MAX_MS = 30000;
// While XDM isn't installed yet (or hasn't been opened once), asking again is cheap, so
// keep the wait short: the extension then connects within seconds of XDM appearing.
const BACKOFF_MAX_WAITING_FOR_APP_MS = 8000;
// Fixed loopback ports the desktop app binds so a mismatched extension id can still
// register itself (Chrome forbids wildcards in native-messaging allowed_origins).
const BOOTSTRAP_PORTS = [18765, 18766, 18767, 18768, 18769, 18770, 18771, 18772, 18773, 18774];
const KEEPALIVE_ALARM = 'xdm-keepalive';
const CONNECT_WAIT_MS = 4000;
const DEDUP_WINDOW_MS = 10000;
const MEDIA_CAP = 50;
const MIN_MEDIA_BYTES = 300 * 1024;
const DETAILS_WAIT_MS = 1500;
const MAX_URL_LENGTH = 65536;
const MAX_LINKS_PER_PAGE = 2000;
const SEND_CONCURRENCY = 8;
const MB = 1024 * 1024;

const ALLOWED_PROTOCOLS = new Set(['http:', 'https:', 'ftp:']);
const MAGNET_RE = /^magnet:\?.*xt=urn:bt(ih|mh):[a-z0-9]+/i;

const DEFAULT_EXTENSIONS = [
  'zip', 'rar', '7z', 'tar', 'gz', 'tgz', 'bz2', 'xz', 'zst',
  'exe', 'msi', 'msix', 'dmg', 'pkg', 'deb', 'rpm', 'appimage', 'apk', 'iso', 'img', 'bin',
  'mp4', 'mkv', 'avi', 'mov', 'm4v', 'webm', 'wmv', 'flv',
  'mp3', 'm4a', 'aac', 'flac', 'wav', 'ogg', 'opus', 'wma',
  'pdf', 'epub', 'torrent'
];

const DEFAULT_SETTINGS = Object.freeze({
  captureDownloads: true,
  contextMenu: true,
  mediaDetection: true,
  floatingBar: true,
  notifyApp: true,
  captureMagnets: true,
  interceptOverride: false,
  minSizeMB: 1,
  extensions: DEFAULT_EXTENSIONS
});

const MEDIA_EXT_KIND = {
  mp4: 'video', webm: 'video', mkv: 'video', mov: 'video', m4v: 'video', avi: 'video',
  mp3: 'audio', m4a: 'audio', aac: 'audio', wav: 'audio', flac: 'audio', ogg: 'audio', opus: 'audio',
  m3u8: 'video', mpd: 'video'
};
const MANIFEST_TYPES = new Set([
  'application/vnd.apple.mpegurl', 'application/x-mpegurl', 'audio/mpegurl', 'audio/x-mpegurl',
  'application/dash+xml'
]);
const GENERIC_TYPES = new Set(['', 'application/octet-stream', 'text/plain', 'binary/octet-stream']);
const SEGMENT_EXT = new Set(['ts', 'm4s', 'm4f', 'cmfv', 'cmfa', 'fmp4', 'vtt', 'key']);
const SEGMENT_TYPES = new Set(['video/mp2t', 'video/iso.segment', 'audio/mp2t']);
const VOLATILE_QUERY_PARAMS = ['range', 'rn', 'rbuf', 'bytestart', 'byteend'];

const MIME_EXT = {
  'application/zip': 'zip', 'application/x-zip-compressed': 'zip',
  'application/x-rar-compressed': 'rar', 'application/vnd.rar': 'rar',
  'application/x-7z-compressed': '7z', 'application/gzip': 'gz', 'application/x-gzip': 'gz',
  'application/x-tar': 'tar', 'application/x-bzip2': 'bz2', 'application/x-xz': 'xz',
  'application/x-msdownload': 'exe', 'application/x-msdos-program': 'exe',
  'application/x-msi': 'msi', 'application/x-ms-installer': 'msi',
  'application/x-apple-diskimage': 'dmg', 'application/vnd.debian.binary-package': 'deb',
  'application/x-rpm': 'rpm', 'application/vnd.android.package-archive': 'apk',
  'application/x-iso9660-image': 'iso', 'application/pdf': 'pdf', 'application/epub+zip': 'epub',
  'application/x-bittorrent': 'torrent',
  'video/mp4': 'mp4', 'video/webm': 'webm', 'video/x-matroska': 'mkv', 'video/quicktime': 'mov',
  'video/x-msvideo': 'avi', 'audio/mpeg': 'mp3', 'audio/mp4': 'm4a', 'audio/aac': 'aac',
  'audio/flac': 'flac', 'audio/wav': 'wav', 'audio/x-wav': 'wav', 'audio/ogg': 'ogg', 'audio/opus': 'opus'
};

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** Some older Chromium builds return undefined instead of a promise for a few APIs. */
function maybe(result) {
  return result && typeof result.then === 'function' ? result : Promise.resolve(result);
}
const now = () => Date.now();

function errText(e) {
  return (e && (e.message || String(e))) || '';
}

function parseUrl(value) {
  if (typeof value !== 'string' || !value || value.length > MAX_URL_LENGTH) return null;
  try { return new URL(value); } catch { return null; }
}

/** Only http, https, ftp and real magnet links are ever sent to the desktop app. */
function isSendableUrl(value) {
  if (typeof value === 'string' && MAGNET_RE.test(value)) return true;
  const u = parseUrl(value);
  return !!u && ALLOWED_PROTOCOLS.has(u.protocol) && !!u.hostname;
}

function stripHash(value) {
  const u = parseUrl(value);
  if (!u) return value || '';
  u.hash = '';
  return u.href;
}

function hostOf(value) {
  const u = parseUrl(value);
  return u ? u.hostname : '';
}

function cleanText(value, max = 300) {
  if (typeof value !== 'string') return '';
  // Drop control characters, collapse whitespace.
  // eslint-disable-next-line no-control-regex
  return value.replace(/[\u0000-\u001f\u007f]+/g, ' ').replace(/\s+/g, ' ').trim().slice(0, max);
}

function basename(path) {
  if (typeof path !== 'string' || !path) return '';
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || '';
}

function filenameFromUrl(value) {
  const u = parseUrl(value);
  if (!u) return '';
  let last = u.pathname.split('/').filter(Boolean).pop() || '';
  try { last = decodeURIComponent(last); } catch { /* keep raw */ }
  // eslint-disable-next-line no-control-regex
  return last.replace(/[\u0000-\u001f<>:"|?*\\/]+/g, '_').slice(0, 200);
}

function extOf(name) {
  const m = /\.([A-Za-z0-9]{1,10})$/.exec(name || '');
  return m ? m[1].toLowerCase() : '';
}

function extFromUrl(value) {
  return extOf(filenameFromUrl(value));
}

function normalizeExtensions(list) {
  const out = new Set();
  const items = Array.isArray(list) ? list : String(list || '').split(/[\s,;]+/);
  for (const raw of items) {
    const e = String(raw || '').trim().replace(/^\.+/, '').toLowerCase();
    if (/^[a-z0-9]{1,10}$/.test(e)) out.add(e);
  }
  return [...out];
}

function formatFor(ext, mime) {
  mime = (mime || '').toLowerCase();
  if (ext === 'm3u8' || mime.includes('mpegurl')) return 'HLS';
  if (ext === 'mpd' || mime === 'application/dash+xml') return 'DASH';
  if (ext) return ext.toUpperCase();
  const sub = mime.split('/')[1] || '';
  return sub ? sub.replace(/^x-/, '').toUpperCase().slice(0, 6) : '';
}

function mediaDedupKey(value) {
  const u = parseUrl(value);
  if (!u) return value;
  u.hash = '';
  for (const p of VOLATILE_QUERY_PARAMS) u.searchParams.delete(p);
  return u.href;
}

function newId() {
  if (globalThis.crypto?.randomUUID) return crypto.randomUUID();
  const b = crypto.getRandomValues(new Uint8Array(16));
  b[6] = (b[6] & 0x0f) | 0x40;
  b[8] = (b[8] & 0x3f) | 0x80;
  const h = [...b].map((x) => x.toString(16).padStart(2, '0')).join('');
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}

function isExtensionPageSender(sender) {
  const base = api.runtime.getURL('');
  return sender?.id === api.runtime.id && typeof sender.url === 'string' && sender.url.startsWith(base);
}

function isContentScriptSender(sender) {
  return sender?.id === api.runtime.id && !!sender.tab && typeof sender.tab.id === 'number' &&
    !isExtensionPageSender(sender);
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

let settings = { ...DEFAULT_SETTINGS };

function sanitizeSettings(raw) {
  const s = { ...DEFAULT_SETTINGS, ...(raw && typeof raw === 'object' ? raw : {}) };
  s.captureDownloads = s.captureDownloads !== false;
  s.contextMenu = s.contextMenu !== false;
  s.mediaDetection = s.mediaDetection !== false;
  s.floatingBar = s.floatingBar !== false;
  s.notifyApp = s.notifyApp !== false;
  s.captureMagnets = s.captureMagnets !== false;
  s.interceptOverride = s.interceptOverride === true;
  const mb = Number(s.minSizeMB);
  s.minSizeMB = Number.isFinite(mb) && mb >= 0 ? Math.min(mb, 1e6) : DEFAULT_SETTINGS.minSizeMB;
  s.extensions = normalizeExtensions(s.extensions);
  return s;
}

async function loadSettings() {
  try {
    const got = await api.storage.local.get('settings');
    settings = sanitizeSettings(got?.settings);
  } catch (e) {
    console.warn('XDM: could not read settings', e);
    settings = { ...DEFAULT_SETTINGS };
  }
}

// ---------------------------------------------------------------------------
// Native messaging connection
// ---------------------------------------------------------------------------

const conn = {
  port: null,
  // 'connecting' | 'connected' | 'not_running' | 'not_installed' | 'forbidden'
  state: 'connecting',
  helloAcked: false,
  appRunning: false,
  appVersion: '',
  licensed: null,
  intercept: { enabled: false, min_size_bytes: 0, extensions: [] },
  lastError: '',
  backoff: BACKOFF_MIN_MS,
  reconnectTimer: null,
  pingTimer: null,
  pingEvery: 0,
  lastAttempt: 0,
  browser: '',
  waiters: new Set(),
  /** Last successful self-registration with the desktop bootstrap port. */
  registeredId: '',
  registering: null
};

/** download id -> { resolve, timer } */
const pendingAcks = new Map();

const browserNamePromise = detectBrowser();

async function detectBrowser() {
  try {
    if (typeof api.runtime.getBrowserInfo === 'function') {
      await api.runtime.getBrowserInfo();
      return 'firefox';
    }
  } catch { /* fall through */ }
  try {
    if (globalThis.navigator?.brave && typeof navigator.brave.isBrave === 'function' &&
        await navigator.brave.isBrave()) {
      return 'brave';
    }
  } catch { /* fall through */ }
  const ua = globalThis.navigator?.userAgent || '';
  const brands = (globalThis.navigator?.userAgentData?.brands || []).map((b) => String(b.brand || ''));
  const hasBrand = (re) => brands.some((b) => re.test(b));
  if (hasBrand(/edge/i) || ua.includes('Edg/')) return 'edge';
  if (hasBrand(/opera/i) || ua.includes('OPR/')) return 'opera';
  if (hasBrand(/vivaldi/i) || ua.includes('Vivaldi')) return 'vivaldi';
  if (hasBrand(/^Google Chrome$/)) return 'chrome';
  if (/Safari\//.test(ua) && !/Chrom(e|ium)\//.test(ua)) return 'safari';
  if (brands.length && hasBrand(/^Chromium$/)) return 'chromium';
  return 'chrome';
}

/** Tell a running XDM to allow this extension's chrome-extension:// id. */
async function registerWithApp() {
  if (IS_FIREFOX) return false;
  const id = api.runtime.id;
  if (!id || typeof id !== 'string') return false;
  if (conn.registeredId === id) return true;
  if (conn.registering) return conn.registering;

  conn.registering = (async () => {
    for (const port of BOOTSTRAP_PORTS) {
      try {
        const res = await fetch(`http://127.0.0.1:${port}/extension/register`, {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({ id, extension_version: EXT_VERSION })
        });
        if (!res.ok) continue;
        const data = await res.json().catch(() => null);
        if (data && data.ok === true) {
          conn.registeredId = id;
          return true;
        }
      } catch {
        /* try next port */
      }
    }
    return false;
  })();

  try {
    return await conn.registering;
  } finally {
    conn.registering = null;
  }
}

async function connect() {
  if (conn.port) return;
  if (conn.reconnectTimer) {
    clearTimeout(conn.reconnectTimer);
    conn.reconnectTimer = null;
  }
  if (!api.runtime.connectNative) {
    handlePortGone('Native messaging is not available in this browser.');
    return;
  }
  // "Connecting" is only the very first state. After a failed attempt the last known
  // reason stays on screen while the next attempt runs, instead of flickering.
  conn.lastAttempt = now();

  // If XDM is already open, register this extension id first so connectNative isn't
  // rejected as forbidden (Load unpacked / Web Store builds get a different id).
  if (conn.state === 'forbidden' || !conn.registeredId) {
    await registerWithApp();
  }

  let port;
  try {
    port = api.runtime.connectNative(HOST_NAME);
  } catch (e) {
    handlePortGone(errText(e));
    return;
  }
  conn.port = port;

  port.onMessage.addListener((msg) => {
    if (conn.port === port) onHostMessage(msg);
  });
  port.onDisconnect.addListener((p) => {
    // Chromium reports the reason in runtime.lastError, Firefox in port.error.
    const err = errText(api.runtime.lastError) || errText(p?.error) || 'Disconnected';
    if (conn.port !== port) return;
    conn.port = null;
    handlePortGone(err);
  });

  browserNamePromise.then((browser) => {
    if (conn.port === port) {
      conn.browser = browser;
      postToHost({ type: 'hello', browser, extension_version: EXT_VERSION });
    }
  });
}

function postToHost(msg) {
  if (!conn.port) return false;
  try {
    conn.port.postMessage(msg);
    return true;
  } catch (e) {
    console.warn('XDM: postMessage failed', e);
    return false;
  }
}

function classifyError(err) {
  const lower = (err || '').toLowerCase();
  if (lower.includes('not found') || lower.includes('no such native application') ||
      lower.includes('not available in this browser')) {
    return 'not_installed';
  }
  if (lower.includes('forbidden')) return 'forbidden';
  return 'not_running';
}

function handlePortGone(err) {
  conn.helloAcked = false;
  conn.appRunning = false;
  conn.lastError = err || '';
  stopPing();
  for (const [id, p] of pendingAcks) {
    clearTimeout(p.timer);
    p.resolve({ id, accepted: false, duplicate: false, reason: 'disconnected', notConnected: true });
  }
  pendingAcks.clear();
  const next = classifyError(err);
  setState(next);
  resolveWaiters(false);
  if (next === 'forbidden') {
    // Clear the cache so the next attempt re-registers with a running app.
    conn.registeredId = '';
    registerWithApp().then((ok) => {
      if (ok) {
        conn.backoff = BACKOFF_MIN_MS;
        scheduleReconnect(400);
      } else {
        scheduleReconnect();
      }
    });
    return;
  }
  scheduleReconnect();
}

function scheduleReconnect(forcedMs) {
  if (conn.reconnectTimer) return;
  const cap = (conn.state === 'not_installed' || conn.state === 'forbidden')
    ? BACKOFF_MAX_WAITING_FOR_APP_MS
    : BACKOFF_MAX_MS;
  const delay = typeof forcedMs === 'number' ? forcedMs : Math.min(conn.backoff, cap);
  if (typeof forcedMs !== 'number') {
    conn.backoff = Math.min(conn.backoff * 2, cap);
  }
  conn.reconnectTimer = setTimeout(() => {
    conn.reconnectTimer = null;
    connect();
  }, delay);
}

function startPing() {
  stopPing();
  const every = conn.appRunning ? PING_INTERVAL_MS : PING_WHILE_CLOSED_MS;
  conn.pingEvery = every;
  conn.pingTimer = setInterval(() => {
    if (!postToHost({ type: 'ping' })) stopPing();
  }, every);
}

function stopPing() {
  if (conn.pingTimer) clearInterval(conn.pingTimer);
  conn.pingTimer = null;
}

function resolveWaiters(value) {
  for (const w of conn.waiters) w(value);
  conn.waiters.clear();
}

function setState(state) {
  if (conn.state === state) return;
  conn.state = state;
  broadcastState();
}

function normalizeIntercept(raw) {
  const r = raw && typeof raw === 'object' ? raw : {};
  const min = Number(r.min_size_bytes);
  return {
    enabled: r.enabled === true,
    min_size_bytes: Number.isFinite(min) && min >= 0 ? min : 0,
    extensions: normalizeExtensions(r.extensions)
  };
}

function onHostMessage(msg) {
  if (!msg || typeof msg !== 'object' || typeof msg.type !== 'string') return;
  switch (msg.type) {
    case 'hello_ack': {
      conn.helloAcked = true;
      conn.appRunning = msg.app_running === true;
      conn.appVersion = cleanText(msg.app_version, 40);
      conn.licensed = typeof msg.licensed === 'boolean' ? msg.licensed : null;
      conn.intercept = normalizeIntercept(msg.intercept);
      conn.lastError = '';
      conn.backoff = BACKOFF_MIN_MS;
      conn.state = 'connected';
      startPing();
      resolveWaiters(true);
      broadcastState();
      maybe(api.tabs.query({})).then((tabs) => {
        for (const t of tabs || []) {
          if (typeof t.id === 'number') pushMediaBar(t.id);
        }
      }).catch(() => {});
      break;
    }
    case 'pong': {
      let changed = false;
      if (typeof msg.app_running === 'boolean' && msg.app_running !== conn.appRunning) {
        conn.appRunning = msg.app_running;
        changed = true;
        // XDM was opened after the browser: greet it again so it knows this browser and
        // sends its current rules. Nothing has to be reconnected by hand.
        if (conn.appRunning && conn.browser) {
          postToHost({ type: 'hello', browser: conn.browser, extension_version: EXT_VERSION });
        }
        startPing(); // switches between the slow and the quick rhythm
      }
      if (msg.intercept && typeof msg.intercept === 'object') {
        const next = normalizeIntercept(msg.intercept);
        if (JSON.stringify(next) !== JSON.stringify(conn.intercept)) {
          conn.intercept = next;
          changed = true;
        }
      }
      if (typeof msg.licensed === 'boolean' && msg.licensed !== conn.licensed) {
        conn.licensed = msg.licensed;
        changed = true;
      }
      if (changed) broadcastState();
      break;
    }
    case 'download_ack': {
      const p = pendingAcks.get(msg.id);
      if (!p) return;
      pendingAcks.delete(msg.id);
      clearTimeout(p.timer);
      p.resolve({
        id: msg.id,
        accepted: msg.accepted === true,
        duplicate: msg.duplicate === true,
        reason: cleanText(msg.reason, 200)
      });
      break;
    }
    case 'list_formats_ack': {
      const p = pendingAcks.get(msg.id);
      if (!p) return;
      pendingAcks.delete(msg.id);
      clearTimeout(p.timer);
      p.resolve({
        id: msg.id,
        ok: msg.ok === true,
        analysisId: cleanText(msg.analysis_id, 80),
        title: cleanText(msg.title, 300),
        formats: Array.isArray(msg.formats) ? msg.formats : [],
        reason: cleanText(msg.reason, 300)
      });
      break;
    }
    case 'pick_format_ack': {
      const p = pendingAcks.get(msg.id);
      if (!p) return;
      pendingAcks.delete(msg.id);
      clearTimeout(p.timer);
      p.resolve({
        id: msg.id,
        ok: msg.ok === true,
        reason: cleanText(msg.reason, 300)
      });
      break;
    }
    case 'error': {
      console.warn('XDM host error:', cleanText(msg.message, 500));
      break;
    }
    default:
      // Unknown messages are ignored for forward compatibility.
      break;
  }
}

/** Resolves true once the host has answered hello, false on failure/timeout. */
function ensureConnected(timeoutMs = CONNECT_WAIT_MS) {
  if (conn.port && conn.helloAcked) return Promise.resolve(true);
  return new Promise((resolve) => {
    let done = false;
    const finish = (v) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      conn.waiters.delete(finish);
      resolve(v);
    };
    const timer = setTimeout(() => finish(false), timeoutMs);
    conn.waiters.add(finish);
    if (!conn.port) {
      // A user action should not wait for the backoff timer.
      conn.backoff = BACKOFF_MIN_MS;
      connect();
    }
  });
}

/** Sends one host message and waits for a matching *_ack by id. */
async function requestHost(type, payload, timeoutMs = ACK_TIMEOUT_MS) {
  const ok = await ensureConnected();
  if (!ok) {
    return { ok: false, accepted: false, duplicate: false, reason: 'not_connected', notConnected: true };
  }
  const id = newId();
  return new Promise((resolve) => {
    const timer = setTimeout(() => {
      pendingAcks.delete(id);
      resolve({ id, ok: false, accepted: false, duplicate: false, reason: 'timeout', timeout: true });
    }, timeoutMs);
    pendingAcks.set(id, { resolve, timer });
    if (!postToHost({ type, id, ...payload })) {
      clearTimeout(timer);
      pendingAcks.delete(id);
      resolve({ id, ok: false, accepted: false, duplicate: false, reason: 'not_connected', notConnected: true });
    }
  });
}

/** Sends one {"type":"download"} message and waits for its download_ack. */
async function requestDownload(payload) {
  // Quiet stream grabs run yt-dlp / HLS analyse — allow the same window as list_formats.
  const streamish = !!(payload?.media) || /\.m3u8($|\?)|\.mpd($|\?)/i.test(payload?.url || '');
  const timeout = payload?.quiet && streamish ? FORMATS_TIMEOUT_MS : ACK_TIMEOUT_MS;
  const r = await requestHost('download', payload, timeout);
  return {
    id: r.id,
    accepted: r.accepted === true,
    duplicate: r.duplicate === true,
    reason: r.reason,
    notConnected: r.notConnected,
    timeout: r.timeout
  };
}

/** In-memory quality lists so the bar dropdown opens instantly after the first fetch. */
const formatCache = new Map(); // pageUrl -> { ts, analysisId, title, formats }

async function listFormatsForTab(tab, { force = false } = {}) {
  const url = tab?.url || '';
  if (!isSendableUrl(url)) {
    return { ok: false, message: 'This page can\'t be downloaded.' };
  }
  const cached = formatCache.get(url);
  if (!force && cached && now() - cached.ts < 5 * 60 * 1000 && cached.formats?.length) {
    return { ok: true, analysisId: cached.analysisId, title: cached.title, formats: cached.formats, cached: true };
  }
  const cookies = await cookieHeaderFor(url, await cookieStoreIdForTab(tab));
  const r = await requestHost('list_formats', {
    url,
    page_url: url,
    page_title: tab?.title || '',
    referrer: url,
    cookies: cookies || undefined,
    user_agent: globalThis.navigator?.userAgent || undefined
  }, FORMATS_TIMEOUT_MS);
  if (!r.ok) {
    return { ok: false, message: r.reason || messageForFailure(r), notConnected: r.notConnected };
  }
  const formats = (r.formats || []).filter((f) => f && typeof f.id === 'string' && typeof f.output === 'string');
  formatCache.set(url, { ts: now(), analysisId: r.analysisId, title: r.title, formats });
  return { ok: true, analysisId: r.analysisId, title: r.title, formats };
}

function sniffedAsFormats(tabId) {
  const s = mediaTabs.get(tabId);
  if (!s) return [];
  return s.items.filter((i) => i && i.url && !i.protected).slice().reverse().slice(0, 12).map((i) => ({
    id: `direct:${i.key || i.url}`,
    label: i.label || i.filename || i.format || (i.stream ? 'Stream' : 'Media'),
    height: null,
    kind: i.kind,
    size: i.size || 0,
    output: 'direct',
    audio_only: i.kind === 'audio',
    direct: true,
    url: i.url,
    format: i.format,
    host: i.host
  }));
}

async function quietDownloadUrl(tab, url, extra = {}) {
  if (!isSendableUrl(url)) return { ok: false, message: 'That link can\'t be downloaded.' };
  const cookies = await cookieHeaderFor(url, await cookieStoreIdForTab(tab));
  const ack = await sendDownload({
    url,
    referrer: tab?.url || '',
    filename: extra.filename || filenameFromUrl(url),
    mime: extra.mime || '',
    fileSize: extra.size || 0,
    source: 'bar',
    quiet: true,
    pageUrl: tab?.url || '',
    pageTitle: tab?.title || '',
    media: extra.kind === 'video' || extra.kind === 'audio' ? { kind: extra.kind, label: extra.label || '' } : null,
    storeId: await cookieStoreIdForTab(tab),
    cookies: cookies || undefined
  });
  if (ack.accepted || ack.duplicate) {
    return { ok: true, message: ack.duplicate ? 'Already in XDM.' : 'Downloading…' };
  }
  return { ok: false, message: ack.reason || messageForFailure(ack), notConnected: ack.notConnected };
}

async function pickFormatForTab(tab, fmt) {
  if (!fmt) return { ok: false, message: 'Pick a quality first.' };
  // Sniffed stream/file from the page — download quietly (no app window).
  if (fmt.direct || fmt.output === 'direct' || String(fmt.id || '').startsWith('direct:')) {
    const url = fmt.url || String(fmt.id || '').replace(/^direct:/, '');
    return quietDownloadUrl(tab, url, {
      kind: fmt.kind,
      label: fmt.label,
      size: fmt.size,
      mime: fmt.mime
    });
  }
  if (!fmt.id || !fmt.output) return { ok: false, message: 'Pick a quality first.' };
  const pageUrl = tab?.url || '';
  const cached = formatCache.get(pageUrl);
  const analysisId = fmt.analysisId || cached?.analysisId;
  if (!analysisId) return { ok: false, message: 'Qualities expired. Open the menu again.' };
  const r = await requestHost('pick_format', {
    analysis_id: analysisId,
    variant_id: fmt.id,
    output: fmt.output,
    audio_only: fmt.audio_only === true
  }, ACK_TIMEOUT_MS);
  if (!r.ok) {
    return { ok: false, message: r.reason || messageForFailure(r), notConnected: r.notConnected };
  }
  return { ok: true, message: 'Downloading…' };
}

function prefetchFormats(tabId) {
  maybe(api.tabs.get(tabId)).then(async (tab) => {
    if (!tab || tab.incognito || !isSendableUrl(tab.url || '')) return;
    if (!/youtube\.com|youtu\.be|vimeo\.com|tiktok\.com|facebook\.com|instagram\.com|twitter\.com|x\.com|twitch\.tv/i.test(tab.url || '')) {
      return;
    }
    const cached = formatCache.get(tab.url);
    if (cached && now() - cached.ts < 5 * 60 * 1000) return;
    await listFormatsForTab(tab).catch(() => {});
  }).catch(() => {});
}

// ---------------------------------------------------------------------------
// Cookies
// ---------------------------------------------------------------------------

async function cookieStoreIdForTab(tab) {
  if (!tab) return undefined;
  if (typeof tab.cookieStoreId === 'string') return tab.cookieStoreId; // Firefox (containers)
  if (tab.incognito && api.cookies?.getAllCookieStores) {
    try {
      const stores = await api.cookies.getAllCookieStores();
      const store = stores.find((s) => Array.isArray(s.tabIds) && s.tabIds.includes(tab.id));
      if (store) return store.id;
    } catch { /* ignore */ }
  }
  return undefined;
}

async function getAllCookies(details) {
  // 1) Partitioned + unpartitioned (Chrome 119+ / Firefox): partitionKey {} means "all partitions".
  // 2) Plain call (older browsers).
  // 3) Firefox with first-party isolation requires firstPartyDomain.
  const attempts = [
    { ...details, partitionKey: {} },
    { ...details },
    { ...details, firstPartyDomain: null }
  ];
  for (const attempt of attempts) {
    try {
      return await api.cookies.getAll(attempt);
    } catch { /* try next form */ }
  }
  return [];
}

/** Returns a Cookie header value ("a=b; c=d") for url, or '' when none/unavailable. */
async function cookieHeaderFor(url, storeId) {
  if (!api.cookies?.getAll) return '';
  const u = parseUrl(url);
  if (!u || !(u.protocol === 'http:' || u.protocol === 'https:')) return '';
  const details = { url: u.href };
  if (storeId) details.storeId = storeId;
  const list = await getAllCookies(details);
  // Unpartitioned cookies first, then by most specific path (what a browser would send first).
  list.sort((a, b) => {
    const pa = a.partitionKey ? 1 : 0;
    const pb = b.partitionKey ? 1 : 0;
    if (pa !== pb) return pa - pb;
    return (b.path || '').length - (a.path || '').length;
  });
  const seen = new Set();
  const parts = [];
  for (const c of list) {
    if (!c || typeof c.name !== 'string' || seen.has(c.name)) continue;
    seen.add(c.name);
    parts.push(c.name ? `${c.name}=${c.value ?? ''}` : String(c.value ?? ''));
  }
  return parts.join('; ');
}

// ---------------------------------------------------------------------------
// Sending downloads (with duplicate prevention)
// ---------------------------------------------------------------------------

/** url -> { ts, status: 'pending' | 'accepted' | 'rejected' } */
const recentUrls = new Map();

function pruneRecent() {
  const cutoff = now() - DEDUP_WINDOW_MS;
  for (const [url, entry] of recentUrls) {
    if (entry.ts < cutoff) recentUrls.delete(url);
  }
}

/**
 * Builds and sends a download request.
 * opts: { url, referrer, filename, mime, fileSize, source, pageUrl, pageTitle, media, storeId }
 * Returns { accepted, duplicate, reason, local?, notConnected?, timeout? }.
 */
async function sendDownload(opts) {
  const url = typeof opts.url === 'string' ? opts.url.trim() : '';
  if (!isSendableUrl(url)) {
    return { accepted: false, duplicate: false, reason: 'invalid_url', invalid: true };
  }

  pruneRecent();
  const prev = recentUrls.get(url);
  if (prev && prev.status !== 'rejected' && now() - prev.ts < DEDUP_WINDOW_MS) {
    return { accepted: false, duplicate: true, reason: 'recently_sent', local: true };
  }
  const entry = { ts: now(), status: 'pending' };
  recentUrls.set(url, entry);

  let cookies = '';
  try {
    cookies = await cookieHeaderFor(url, opts.storeId);
  } catch (e) {
    console.warn('XDM: cookies unavailable', e);
  }

  const referrer = isSendableUrl(opts.referrer) ? opts.referrer : '';
  const pageUrl = isSendableUrl(opts.pageUrl) ? opts.pageUrl : '';
  const size = Number(opts.fileSize);

  const payload = {
    url,
    referrer,
    filename: cleanText(basename(opts.filename || ''), 255),
    mime: cleanText(opts.mime || '', 255),
    file_size: Number.isFinite(size) && size > 0 ? Math.floor(size) : 0,
    user_agent: globalThis.navigator?.userAgent || '',
    source: opts.source,
    page_url: pageUrl,
    page_title: cleanText(opts.pageTitle || '', 500)
  };
  if (opts.quiet) payload.quiet = true;
  if (cookies) payload.cookies = cookies;
  if (opts.media && (opts.media.kind === 'video' || opts.media.kind === 'audio')) {
    payload.media = { kind: opts.media.kind, label: cleanText(opts.media.label || '', 300) };
  }

  const ack = await requestDownload(payload);
  entry.status = ack.accepted || ack.duplicate ? 'accepted' : 'rejected';
  entry.ts = now();
  return ack;
}

/** Shows the right notification for an ack from a user-initiated action. */
function reportAck(ack, { silentOnSuccess = true } = {}) {
  if (ack.accepted) {
    if (!silentOnSuccess) notify('Sent to XDM.');
    return;
  }
  if (ack.duplicate) {
    notify('Already in XDM.');
    return;
  }
  notify(messageForFailure(ack));
}

function messageForFailure(ack) {
  if (ack.invalid) return 'This link can\'t be downloaded. Only web (http, https) and FTP links are supported.';
  if (ack.notConnected) {
    if (conn.state === 'not_installed' || conn.state === 'forbidden') {
      return 'XDM isn\'t installed yet, or hasn\'t been opened once. Install XDM and open it; this connects by itself.';
    }
    return 'XDM isn\'t running. Open the app and try again.';
  }
  if (ack.timeout) return 'XDM didn\'t respond. Make sure the app is open and try again.';
  if (ack.reason) return `XDM couldn't add this download: ${ack.reason}`;
  return 'XDM couldn\'t add this download.';
}

// ---------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------

function notify(message) {
  if (!api.notifications?.create) {
    console.info('XDM:', message);
    return;
  }
  try {
    maybe(api.notifications.create(`xdm-${newId()}`, {
      type: 'basic',
      iconUrl: api.runtime.getURL('icons/icon128.png'),
      title: 'XDM',
      message: cleanText(message, 400)
    })).catch((e) => console.warn('XDM: notification failed', e));
  } catch (e) {
    console.warn('XDM: notification failed', e);
  }
}

// ---------------------------------------------------------------------------
// Context menus
// ---------------------------------------------------------------------------

const menusApi = api.contextMenus ?? api.menus;
const MENU_DOWNLOAD = 'xdm-download';
const MENU_DOWNLOAD_ALL = 'xdm-download-all';
const MENU_MAGNET = 'xdm-magnet';
let menuChain = Promise.resolve();

function rebuildMenus() {
  if (!menusApi) return menuChain;
  menuChain = menuChain.then(async () => {
    try {
      await maybe(menusApi.removeAll());
    } catch { /* ignore */ }
    if (!settings.contextMenu) return;
    const ignoreError = () => void api.runtime.lastError;
    menusApi.create({
      id: MENU_DOWNLOAD,
      title: 'Download with XDM',
      contexts: ['link', 'image', 'video', 'audio']
    }, ignoreError);
    menusApi.create({
      id: MENU_MAGNET,
      title: 'Open magnet link in XDM',
      contexts: ['link'],
      targetUrlPatterns: ['magnet:*']
    }, ignoreError);
    menusApi.create({
      id: MENU_DOWNLOAD_ALL,
      title: 'Download all links on this page with XDM',
      contexts: ['page']
    }, ignoreError);
  }).catch((e) => console.warn('XDM: menu setup failed', e));
  return menuChain;
}

if (menusApi?.onClicked) {
  menusApi.onClicked.addListener((info, tab) => {
    onMenuClicked(info, tab).catch((e) => {
      console.error('XDM: menu action failed', e);
      notify('Something went wrong. Please try again.');
    });
  });
}

async function onMenuClicked(info, tab) {
  await ready;
  if (info.menuItemId === MENU_MAGNET) {
    await sendMagnet(info.linkUrl || '', tab);
    return;
  }
  if (info.menuItemId === MENU_DOWNLOAD) {
    const isMedia = info.mediaType === 'video' || info.mediaType === 'audio';
    let url = '';
    if (isMedia && info.srcUrl) url = info.srcUrl;
    else url = info.linkUrl || info.srcUrl || '';

    if (/^(blob|data|mediastream|filesystem):/i.test(url)) {
      notify(isMedia
        ? 'This media is streamed in a way that can\'t be downloaded directly. Click the XDM button to see media found on this page.'
        : 'This item can\'t be downloaded directly.');
      return;
    }
    const storeId = await cookieStoreIdForTab(tab);
    const pageUrl = info.pageUrl || tab?.url || '';
    const ack = await sendDownload({
      url,
      referrer: info.frameUrl || pageUrl,
      filename: filenameFromUrl(url),
      mime: '',
      fileSize: 0,
      source: 'context_menu',
      pageUrl,
      pageTitle: tab?.title || '',
      media: isMedia ? { kind: info.mediaType, label: tab?.title || filenameFromUrl(url) } : null,
      storeId
    });
    reportAck(ack);
  } else if (info.menuItemId === MENU_DOWNLOAD_ALL) {
    if (!tab || typeof tab.id !== 'number') return;
    await downloadAllLinks(tab);
  }
}

/** Hand a magnet link to XDM's torrent engine as it is (never converted). */
async function sendMagnet(url, tab) {
  if (!MAGNET_RE.test(url || '')) {
    notify('That magnet link has no BitTorrent info hash, so it can\'t be used.');
    return { ok: false };
  }
  const ack = await sendDownload({ url, referrer: tab?.url || '', filename: '', mime: 'application/x-bittorrent', fileSize: 0, source: 'magnet', pageUrl: tab?.url || '', pageTitle: tab?.title || '', media: null, storeId: undefined });
  reportAck(ack, { silentOnSuccess: false });
  return { ok: !!ack?.accepted, message: ack?.reason || '' };
}

async function collectLinks(tabId) {
  const ask = () => api.tabs.sendMessage(tabId, { type: 'collect_links' }, { frameId: 0 });
  try {
    const r = await ask();
    if (r && Array.isArray(r.links)) return r;
  } catch { /* content script not present yet */ }
  if (!api.scripting?.executeScript) return null;
  try {
    await api.scripting.executeScript({ target: { tabId }, files: ['content.js'] });
    const r = await ask();
    if (r && Array.isArray(r.links)) return r;
  } catch (e) {
    console.warn('XDM: could not read links', e);
  }
  return null;
}

async function downloadAllLinks(tab) {
  const collected = await collectLinks(tab.id);
  if (!collected) {
    notify('XDM can\'t read links on this page.');
    return;
  }
  const pageKey = stripHash(tab.url || '');
  const seen = new Set();
  const urls = [];
  for (const link of collected.links) {
    const url = typeof link?.url === 'string' ? link.url.trim() : '';
    if (!isSendableUrl(url)) continue;
    if (stripHash(url) === pageKey) continue; // same-page anchors
    const key = stripHash(url);
    if (seen.has(key)) continue;
    seen.add(key);
    urls.push(url);
    if (urls.length >= MAX_LINKS_PER_PAGE) break;
  }
  if (!urls.length) {
    notify('No downloadable links were found on this page.');
    return;
  }
  if (!(await ensureConnected())) {
    notify(messageForFailure({ notConnected: true }));
    return;
  }

  const storeId = await cookieStoreIdForTab(tab);
  let accepted = 0;
  let duplicates = 0;
  let failed = 0;
  let firstFailure = null;
  let index = 0;
  const worker = async () => {
    while (index < urls.length) {
      const url = urls[index++];
      const ack = await sendDownload({
        url,
        referrer: tab.url,
        filename: filenameFromUrl(url),
        source: 'context_menu',
        pageUrl: tab.url,
        pageTitle: tab.title || '',
        storeId
      });
      if (ack.accepted) accepted++;
      else if (ack.duplicate) duplicates++;
      else {
        failed++;
        if (!firstFailure) firstFailure = ack;
      }
    }
  };
  await Promise.all(Array.from({ length: Math.min(SEND_CONCURRENCY, urls.length) }, worker));

  const parts = [];
  if (accepted) parts.push(`Sent ${accepted} link${accepted === 1 ? '' : 's'} to XDM.`);
  if (duplicates) parts.push(`${duplicates} already in XDM.`);
  if (failed) parts.push(accepted || duplicates ? `${failed} couldn't be added.` : messageForFailure(firstFailure));
  notify(parts.join(' '));
}

// ---------------------------------------------------------------------------
// Download interception
// ---------------------------------------------------------------------------

/** URLs we re-started ourselves in the browser (Firefox fallback) and must not intercept again. */
const selfStarted = new Map();

function markSelfStarted(url) {
  selfStarted.set(url, now());
}

function consumeSelfStarted(url) {
  const ts = selfStarted.get(url);
  for (const [u, t] of selfStarted) if (now() - t > 60000) selfStarted.delete(u);
  if (ts && now() - ts < 60000) {
    selfStarted.delete(url);
    return true;
  }
  return false;
}

function interceptConfig() {
  const host = conn.intercept;
  if (settings.interceptOverride) {
    return {
      minBytes: Math.round(settings.minSizeMB * MB),
      extensions: new Set(settings.extensions)
    };
  }
  return { minBytes: host.min_size_bytes, extensions: new Set(host.extensions) };
}

function interceptActive() {
  // Extension "Capture downloads" is the switch. Host intercept rules still shape
  // size/type filters; we no longer require the app toggle, so third-party site
  // downloads go to XDM whenever capture is on and the app is connected.
  return settings.captureDownloads && conn.port !== null && conn.helloAcked &&
    conn.appRunning && !!api.downloads;
}

function itemSize(item) {
  if (item.totalBytes > 0) return item.totalBytes;
  if (item.fileSize > 0) return item.fileSize;
  return -1;
}

function itemExt(item) {
  return extOf(basename(item.filename)) ||
    extFromUrl(item.finalUrl || item.url) ||
    MIME_EXT[(item.mime || '').toLowerCase()] || '';
}

/** 'yes' | 'no' | 'maybe' (maybe: not enough information yet). */
function eligibility(item, cfg) {
  const size = itemSize(item);
  if (size >= 0 && size < cfg.minBytes) return 'no';
  const ext = itemExt(item);
  if (ext && cfg.extensions.has(ext)) return 'yes';
  if (size >= 0 && size >= cfg.minBytes) return 'yes';
  return item.filename ? 'no' : 'maybe';
}

async function refreshItem(item) {
  try {
    const [fresh] = await api.downloads.search({ id: item.id });
    return fresh || null;
  } catch {
    return null;
  }
}

/** Waits (briefly) until Chromium has determined the file name, so the extension check works. */
async function waitForDetails(item) {
  let cur = item;
  const deadline = now() + DETAILS_WAIT_MS;
  while (!cur.filename && now() < deadline) {
    await sleep(200);
    const fresh = await refreshItem(cur);
    if (!fresh) return null;
    cur = fresh;
  }
  return cur;
}

async function safe(promiseFactory) {
  try {
    await promiseFactory();
    return true;
  } catch {
    return false;
  }
}

function downloadOptsFromItem(item, source) {
  const url = item.finalUrl || item.url;
  return {
    url,
    referrer: item.referrer || '',
    filename: basename(item.filename) || filenameFromUrl(url),
    mime: item.mime || '',
    fileSize: itemSize(item),
    source,
    pageUrl: item.referrer || '',
    pageTitle: ''
  };
}

if (api.downloads?.onCreated) {
  api.downloads.onCreated.addListener((item) => {
    handleDownloadCreated(item).catch((e) => console.error('XDM: interception failed', e));
  });
}

async function handleDownloadCreated(item) {
  await ready;
  if (!interceptActive()) return;
  if (item.state && item.state !== 'in_progress') return;
  if (item.incognito) return; // private windows are left to the browser
  if (item.byExtensionId && item.byExtensionId === api.runtime.id) return;
  const url = item.finalUrl || item.url;
  if (consumeSelfStarted(item.url) || consumeSelfStarted(url)) return;
  if (!isSendableUrl(url)) return; // skips blob:, data:, file: ...

  const cfg = interceptConfig();
  if (eligibility(item, cfg) === 'no' && item.filename) return;
  const knownSize = itemSize(item);
  if (knownSize >= 0 && knownSize < cfg.minBytes) return;

  // Pause first so nothing is written while we ask XDM.
  const paused = await safe(() => api.downloads.pause(item.id));
  if (!paused) {
    if (IS_FIREFOX) await firefoxCancelThenSend(item, cfg);
    return; // Chromium: download already finished or can't be paused - leave it alone.
  }

  const detailed = await waitForDetails(item);
  if (!detailed) return; // removed by the user meanwhile
  if (detailed.state && detailed.state !== 'in_progress') return;
  if (eligibility(detailed, cfg) !== 'yes' || !interceptActive()) {
    await safe(() => api.downloads.resume(item.id));
    return;
  }

  const ack = await sendDownload(downloadOptsFromItem(detailed, 'intercept'));
  if (ack.accepted || ack.duplicate) {
    await safe(() => api.downloads.cancel(item.id));
    await safe(() => api.downloads.erase({ id: item.id }));
    if (ack.duplicate) notify('Already in XDM.');
  } else {
    // Never lose the user's download: hand it back to the browser.
    await safe(() => api.downloads.resume(item.id));
  }
}

/**
 * Firefox cannot always pause a download before it starts writing. Only when the
 * host is confirmed connected and XDM is running, cancel the browser
 * download, send it to XDM, and if XDM does not take it, start it
 * again in the browser.
 */
async function firefoxCancelThenSend(item, cfg) {
  if (!interceptActive()) return;
  if (eligibility(item, cfg) !== 'yes') return;
  const cancelled = await safe(() => api.downloads.cancel(item.id));
  if (!cancelled) return;
  await safe(() => api.downloads.erase({ id: item.id }));

  const opts = downloadOptsFromItem(item, 'intercept');
  const ack = await sendDownload(opts);
  if (ack.accepted || ack.duplicate) {
    if (ack.duplicate) notify('Already in XDM.');
    return;
  }
  markSelfStarted(item.url);
  markSelfStarted(opts.url);
  const restarted = await safe(() => api.downloads.download({
    url: item.url,
    filename: basename(item.filename) || undefined,
    conflictAction: 'uniquify'
  }));
  if (!restarted) {
    notify('XDM couldn\'t take this download and the browser couldn\'t restart it. Please try the link again.');
  }
}

// ---------------------------------------------------------------------------
// Media detection (per tab)
// ---------------------------------------------------------------------------

/** tabId -> { pageKey, drm, items: [] } */
const mediaTabs = new Map();
let saveTimer = null;

function tabState(tabId) {
  let s = mediaTabs.get(tabId);
  if (!s) {
    s = { pageKey: '', drm: false, items: [] };
    mediaTabs.set(tabId, s);
  }
  return s;
}

function scheduleSave() {
  if (!api.storage.session || saveTimer) return;
  saveTimer = setTimeout(() => {
    saveTimer = null;
    const obj = {};
    for (const [id, s] of mediaTabs) obj[id] = s;
    api.storage.session.set({ mediaTabs: obj }).catch(() => {});
  }, 500);
}

async function loadMediaState() {
  if (!api.storage.session) return;
  try {
    const got = await api.storage.session.get('mediaTabs');
    const obj = got?.mediaTabs;
    if (obj && typeof obj === 'object') {
      for (const [id, s] of Object.entries(obj)) {
        const tabId = Number(id);
        if (Number.isInteger(tabId) && s && Array.isArray(s.items) && !mediaTabs.has(tabId)) {
          mediaTabs.set(tabId, { pageKey: String(s.pageKey || ''), drm: !!s.drm, items: s.items.slice(-MEDIA_CAP) });
        }
      }
    }
  } catch { /* ignore */ }
}

function updateBadge(tabId) {
  if (!api.action?.setBadgeText) return;
  const s = mediaTabs.get(tabId);
  const count = s ? s.items.length : 0;
  const text = count ? String(count > 99 ? '99+' : count) : '';
  try {
    maybe(api.action.setBadgeText({ tabId, text })).catch(() => {});
    if (count && api.action.setBadgeBackgroundColor) {
      maybe(api.action.setBadgeBackgroundColor({ tabId, color: '#2563eb' })).catch(() => {});
    }
  } catch { /* tab may be gone */ }
}

function mediaBarPayload(tabId, tab) {
  const s = mediaTabs.get(tabId);
  const items = (s?.items || []).slice().reverse().filter((i) => !i.protected).slice(0, 8).map((i) => ({
    url: i.url,
    kind: i.kind,
    label: i.label,
    filename: i.filename,
    host: i.host,
    format: i.format,
    size: i.size,
    stream: i.stream,
    protected: i.protected
  }));
  const url = tab?.url || '';
  return {
    type: 'media_bar',
    floatingBar: settings.floatingBar,
    mediaDetection: settings.mediaDetection,
    connected: publicStatus() === 'connected',
    pageDownloadable: isSendableUrl(url),
    pageUrl: url,
    pageTitle: tab?.title || '',
    items,
    drm: !!(s && s.drm)
  };
}

function pushMediaBar(tabId) {
  if (typeof tabId !== 'number' || tabId < 0) return;
  maybe(api.tabs.get(tabId)).then((tab) => {
    const payload = mediaBarPayload(tabId, tab);
    if (payload.pageDownloadable && settings.floatingBar && settings.mediaDetection) {
      prefetchFormats(tabId);
    }
    return maybe(api.tabs.sendMessage(tabId, payload, { frameId: 0 }));
  }).catch(() => {});
}

function clearTab(tabId, newPageKey, { rescan = false } = {}) {
  const had = mediaTabs.get(tabId);
  mediaTabs.set(tabId, { pageKey: newPageKey || '', drm: false, items: [] });
  if (had && had.items.length) {
    updateBadge(tabId);
    broadcastState();
  }
  scheduleSave();
  pushMediaBar(tabId);
  if (rescan) {
    setTimeout(() => {
      maybe(api.tabs.sendMessage(tabId, { type: 'rescan' })).catch(() => {});
      pushMediaBar(tabId);
    }, 700);
  }
}

function sanitizeMediaItem(raw, detectedBy) {
  if (!raw || typeof raw !== 'object') return null;
  const url = typeof raw.url === 'string' ? raw.url : '';
  const u = parseUrl(url);
  if (!u || !(u.protocol === 'http:' || u.protocol === 'https:')) return null;
  const ext = extFromUrl(url);
  const mime = cleanText(raw.mime || '', 100).toLowerCase();
  const kind = raw.kind === 'audio' || raw.kind === 'video' ? raw.kind : (MEDIA_EXT_KIND[ext] || 'video');
  const size = Number(raw.size);
  const filename = filenameFromUrl(url);
  const format = formatFor(ext, mime);
  const stream = format === 'HLS' || format === 'DASH';
  return {
    key: mediaDedupKey(url),
    url,
    kind,
    label: cleanText(raw.label || '', 200) || filename || (stream ? `${format} stream` : 'Media'),
    filename,
    host: u.hostname,
    format,
    mime,
    size: Number.isFinite(size) && size > 0 ? Math.floor(size) : 0,
    stream,
    protected: raw.protected === true,
    detectedBy,
    ts: now()
  };
}

/** Tell XDM about newly detected media so it can offer a download (never automatic). */
function reportDetection(tabId, item) {
  if (!settings.notifyApp || conn.state !== 'connected' || !conn.port) return;
  maybe(api.tabs.get(tabId)).then((tab) => {
    if (tab?.incognito) return;
    postToHost({
      type: 'detected',
      url: item.url,
      kind: item.kind,
      mime: item.mime,
      label: item.label,
      file_size: item.size || 0,
      protected: item.protected === true,
      page_url: tab?.url || '',
      page_title: tab?.title || '',
      browser: conn.browser || ''
    });
  }).catch(() => {});
}

function addMediaItems(tabId, rawItems, detectedBy) {
  if (!settings.mediaDetection || typeof tabId !== 'number' || tabId < 0) return;
  const s = tabState(tabId);
  let changed = false;
  for (const raw of rawItems) {
    const item = sanitizeMediaItem(raw, detectedBy);
    if (!item) continue;
    if (s.drm && (item.stream || detectedBy === 'network')) item.protected = true;
    const existing = s.items.find((x) => x.key === item.key);
    if (existing) {
      if (item.protected && !existing.protected) { existing.protected = true; changed = true; }
      if (!existing.size && item.size) { existing.size = item.size; changed = true; }
      if (!existing.mime && item.mime) { existing.mime = item.mime; changed = true; }
      if (detectedBy === 'page' && raw.label && existing.detectedBy === 'network') {
        existing.label = item.label;
        existing.detectedBy = 'page';
        changed = true;
      }
      continue;
    }
    s.items.push(item);
    changed = true;
    reportDetection(tabId, item);
  }
  if (s.items.length > MEDIA_CAP) s.items.splice(0, s.items.length - MEDIA_CAP);
  if (changed) {
    updateBadge(tabId);
    scheduleSave();
    broadcastState();
    pushMediaBar(tabId);
  }
}

function markTabDrm(tabId) {
  const s = tabState(tabId);
  if (s.drm) return;
  s.drm = true;
  for (const item of s.items) {
    if (item.stream || item.detectedBy === 'network') item.protected = true;
  }
  scheduleSave();
  broadcastState();
  pushMediaBar(tabId);
}

function headerValue(headers, name) {
  const h = (headers || []).find((x) => (x.name || '').toLowerCase() === name);
  return h ? String(h.value || '') : '';
}

/** Guess media from the URL alone (third-party hosts often omit useful Content-Type). */
function kindFromUrl(url) {
  const path = (parseUrl(url)?.pathname || '').toLowerCase();
  const q = (parseUrl(url)?.search || '').toLowerCase();
  if (SEGMENT_EXT.has(extFromUrl(url))) return null;
  if (/\.m3u8$/i.test(path) || /[?&](.*?)(m3u8|playlist|manifest)=/i.test(q) || /\/(?:hls|playlist)\/[^?\s]+\.m3u8/i.test(url)) {
    return 'video';
  }
  if (/\.mpd$/i.test(path) || /[?&].*mpd=/i.test(q)) return 'video';
  if (/\.(mp4|m4v|mkv|webm|mov|avi)(?:$|\?)/i.test(path)) return 'video';
  if (/\.(mp3|m4a|aac|flac|wav|ogg|opus)(?:$|\?)/i.test(path)) return 'audio';
  // Common CDN stream query shapes.
  if (/[?&](quality|resolution|stream|vid|video_url)=/i.test(q) && /\.(mp4|m3u8|mpd)(\?|$)/i.test(url)) return 'video';
  return null;
}

function onHeadersReceived(details) {
  if (details.type === 'main_frame') {
    // A main-frame response that is a file download does not replace the page.
    const disposition = headerValue(details.responseHeaders, 'content-disposition').toLowerCase();
    if (details.tabId >= 0 && details.statusCode >= 200 && details.statusCode < 300 &&
        !disposition.startsWith('attachment')) {
      clearTab(details.tabId, stripHash(details.url));
    }
    return;
  }
  if (!settings.mediaDetection || details.tabId < 0) return;
  if (!/^https?:/i.test(details.url)) return;
  if (details.statusCode && (details.statusCode < 200 || details.statusCode >= 300)) return;

  const ct = headerValue(details.responseHeaders, 'content-type').split(';')[0].trim().toLowerCase();
  const ext = extFromUrl(details.url);
  if (SEGMENT_EXT.has(ext) || SEGMENT_TYPES.has(ct)) return;

  const urlKind = kindFromUrl(details.url);
  const isManifest = MANIFEST_TYPES.has(ct) ||
    ((ext === 'm3u8' || ext === 'mpd') && (GENERIC_TYPES.has(ct) || !ct)) ||
    (urlKind === 'video' && (ext === 'm3u8' || ext === 'mpd' || /\.m3u8|\.mpd/i.test(details.url)));
  const extKind = MEDIA_EXT_KIND[ext] || urlKind;
  let kind;
  if (isManifest) kind = ct.startsWith('audio/') ? 'audio' : 'video';
  else if (ct.startsWith('video/') || extKind === 'video') kind = 'video';
  else if (ct.startsWith('audio/') || extKind === 'audio') kind = 'audio';
  else if ((GENERIC_TYPES.has(ct) || !ct) && extKind) kind = extKind;
  else if (urlKind) kind = urlKind;
  else return;

  let size = -1;
  const range = headerValue(details.responseHeaders, 'content-range');
  const total = /\/\s*(\d+)\s*$/.exec(range);
  if (total) size = Number(total[1]);
  else {
    const len = Number(headerValue(details.responseHeaders, 'content-length'));
    if (Number.isFinite(len) && len > 0) size = len;
  }
  // Manifests, typed media, and URL-detected streams are kept even without Content-Length.
  if (!isManifest && !ct.startsWith('video/') && !ct.startsWith('audio/') && !urlKind) {
    if (size >= 0 && size < MIN_MEDIA_BYTES) return;
    if (size < 0 && details.type !== 'media' && !extKind) return;
  } else if (!isManifest && size >= 0 && size < 32 * 1024 && !urlKind) {
    // Tiny non-manifest blobs are almost never the real movie file.
    return;
  }
  addMediaItems(details.tabId, [{ url: details.url, kind, mime: ct || '', size }], 'network');
}

if (api.webRequest?.onHeadersReceived) {
  try {
    api.webRequest.onHeadersReceived.addListener(
      onHeadersReceived,
      { urls: ['<all_urls>'], types: ['main_frame', 'media', 'xmlhttprequest', 'object', 'other'] },
      ['responseHeaders']
    );
  } catch (e) {
    console.warn('XDM: webRequest unavailable', e);
  }
}

api.tabs.onUpdated.addListener((tabId, changeInfo) => {
  if (!changeInfo.url) return;
  const key = stripHash(changeInfo.url);
  for (const u of [...formatCache.keys()]) {
    if (u === changeInfo.url || stripHash(u) === key) formatCache.delete(u);
  }
  const s = mediaTabs.get(tabId);
  if (s && s.pageKey && s.pageKey !== key) {
    clearTab(tabId, key, { rescan: true });
  } else if (s) {
    s.pageKey = key;
  } else {
    tabState(tabId).pageKey = key;
  }
});

api.tabs.onRemoved.addListener((tabId) => {
  if (mediaTabs.delete(tabId)) scheduleSave();
});

if (api.tabs.onReplaced) {
  api.tabs.onReplaced.addListener((addedTabId, removedTabId) => {
    mediaTabs.delete(removedTabId);
    mediaTabs.delete(addedTabId);
    scheduleSave();
  });
}

// ---------------------------------------------------------------------------
// State for the popup / options page
// ---------------------------------------------------------------------------

function broadcastState() {
  try {
    const p = api.runtime.sendMessage({ type: 'state_changed' });
    if (p && typeof p.catch === 'function') p.catch(() => {});
  } catch { /* no listeners */ }
}

function publicStatus() {
  if (conn.port && conn.helloAcked) return conn.appRunning ? 'connected' : 'not_running';
  if (conn.state === 'connecting') return 'connecting';
  return conn.state; // not_running | not_installed | forbidden
}

async function getState(tabId) {
  const status = publicStatus();
  const result = {
    status,
    appRunning: conn.appRunning,
    appVersion: conn.appVersion,
    licensed: conn.licensed,
    lastError: conn.lastError,
    hostIntercept: {
      enabled: conn.intercept.enabled,
      minSizeBytes: conn.intercept.min_size_bytes,
      extensions: conn.intercept.extensions
    },
    known: conn.helloAcked,
    interceptActive: interceptActive(),
    settings,
    isFirefox: IS_FIREFOX,
    tab: null,
    media: [],
    drm: false
  };
  if (typeof tabId === 'number') {
    try {
      const tab = await api.tabs.get(tabId);
      result.tab = {
        id: tab.id,
        url: tab.url || '',
        title: tab.title || '',
        sendable: isSendableUrl(tab.url || '')
      };
    } catch { /* tab gone */ }
    const s = mediaTabs.get(tabId);
    if (s) {
      result.drm = s.drm;
      result.media = s.items.slice().reverse().map((i) => ({
        url: i.url, kind: i.kind, label: i.label, filename: i.filename, host: i.host,
        format: i.format, size: i.size, stream: i.stream, protected: i.protected
      }));
    }
  }
  return result;
}

const handlers = {
  async magnet_clicked(msg, sender) {
    if (!settings.captureMagnets) return { ok: false, open: true };
    const r = await sendMagnet(msg.url, sender.tab);
    // If XDM didn't take it, let the browser open it as usual.
    return { ok: r.ok, open: !r.ok };
  },

  async get_state(msg) {
    // Opening the popup is a good moment to look for XDM again instead of waiting.
    if (!conn.port && now() - (conn.lastAttempt || 0) > 2000) {
      conn.backoff = BACKOFF_MIN_MS;
      connect();
    }
    return getState(typeof msg.tabId === 'number' ? msg.tabId : undefined);
  },

  async reconnect() {
    if (conn.port) {
      try { conn.port.disconnect(); } catch { /* ignore */ }
      conn.port = null;
      conn.helloAcked = false;
      stopPing();
    }
    conn.backoff = BACKOFF_MIN_MS;
    conn.registeredId = '';
    await registerWithApp();
    const ok = await ensureConnected();
    return { ok, status: publicStatus() };
  },

  async download_media(msg) {
    const tabId = msg.tabId;
    const s = mediaTabs.get(tabId);
    const item = s && s.items.find((i) => i.url === msg.url);
    if (!item) return { ok: false, message: 'This media is no longer on the page.' };
    if (item.protected) return { ok: false, message: 'Protected — can\'t be downloaded.' };
    let tab = null;
    try { tab = await api.tabs.get(tabId); } catch { /* ignore */ }
    const ack = await sendDownload({
      url: item.url,
      referrer: tab?.url || '',
      filename: item.filename,
      mime: item.mime,
      fileSize: item.size,
      source: 'media',
      pageUrl: tab?.url || '',
      pageTitle: tab?.title || '',
      media: { kind: item.kind, label: item.label },
      storeId: await cookieStoreIdForTab(tab)
    });
    return resultForPopup(ack);
  },

  async send_page(msg) {
    let tab = null;
    try { tab = await api.tabs.get(msg.tabId); } catch { /* ignore */ }
    if (!tab || !isSendableUrl(tab.url || '')) {
      return { ok: false, message: 'This page can\'t be sent to XDM.' };
    }
    const ack = await sendDownload({
      url: tab.url,
      referrer: '',
      filename: '',
      mime: '',
      fileSize: 0,
      source: 'popup',
      pageUrl: tab.url,
      pageTitle: tab.title || '',
      storeId: await cookieStoreIdForTab(tab)
    });
    return resultForPopup(ack);
  },

  // ----- from content scripts -----
  async media_found(msg, sender) {
    if (!Array.isArray(msg.items)) return null;
    addMediaItems(sender.tab.id, msg.items.slice(0, MEDIA_CAP), 'page');
    return null;
  },

  async drm_detected(msg, sender) {
    markTabDrm(sender.tab.id);
    return null;
  },

  async bar_get_state(msg, sender) {
    const tabId = sender.tab.id;
    let tab = sender.tab;
    try { tab = await api.tabs.get(tabId); } catch { /* keep sender.tab */ }
    return { ok: true, ...mediaBarPayload(tabId, tab) };
  },

  async bar_download(msg, sender) {
    let tab = sender.tab;
    try { tab = await api.tabs.get(sender.tab.id); } catch { /* keep */ }
    const s = mediaTabs.get(sender.tab.id);
    const item = s && s.items.find((i) => i.url === msg.url);
    return quietDownloadUrl(tab, msg.url, {
      kind: item?.kind,
      label: item?.label,
      size: item?.size,
      mime: item?.mime,
      filename: item?.filename
    });
  },

  async bar_send_page(msg, sender) {
    return handlers.send_page({ type: 'send_page', tabId: sender.tab.id });
  },

  async bar_list_formats(msg, sender) {
    let tab = sender.tab;
    try { tab = await api.tabs.get(sender.tab.id); } catch { /* keep */ }
    const sniffed = sniffedAsFormats(sender.tab.id);
    // Prefer live sniffed streams on third-party hosts (yt-dlp often can't read them).
    if (sniffed.length) {
      // Still try page analysis in the background for next time, but answer from sniffed now.
      listFormatsForTab(tab, { force: false }).catch(() => {});
      return {
        ok: true,
        analysisId: '',
        title: tab?.title || '',
        formats: sniffed,
        sniffed: true
      };
    }
    const page = await listFormatsForTab(tab, { force: msg.force === true });
    if (page.ok && page.formats?.length) return page;
    // Wait briefly — stream URLs often appear only after the player starts.
    await sleep(1500);
    const again = sniffedAsFormats(sender.tab.id);
    if (again.length) {
      return { ok: true, analysisId: '', title: tab?.title || '', formats: again, sniffed: true };
    }
    return {
      ok: false,
      message: page.message ||
        'No stream found yet. Press play on the video for a few seconds, then click Download again.'
    };
  },

  async bar_pick_format(msg, sender) {
    let tab = sender.tab;
    try { tab = await api.tabs.get(sender.tab.id); } catch { /* keep */ }
    return pickFormatForTab(tab, msg.format || msg);
  },

  async link_download(msg, sender) {
    await ready;
    if (!settings.captureDownloads) return { ok: false, open: true };
    if (!isSendableUrl(msg.url || '')) return { ok: false, open: true };
    let tab = sender.tab;
    try { if (tab?.id != null) tab = await api.tabs.get(tab.id); } catch { /* keep */ }
    const ack = await sendDownload({
      url: msg.url,
      referrer: msg.pageUrl || tab?.url || '',
      filename: cleanText(msg.filename || '', 200) || filenameFromUrl(msg.url),
      mime: '',
      fileSize: 0,
      source: 'link',
      pageUrl: msg.pageUrl || tab?.url || '',
      pageTitle: msg.pageTitle || tab?.title || '',
      storeId: await cookieStoreIdForTab(tab)
    });
    if (ack.accepted || ack.duplicate) {
      if (ack.duplicate) notify('Already in XDM.');
      else notify('Sent to XDM.');
      return { ok: true };
    }
    return { ok: false, open: true, message: messageForFailure(ack) };
  }
};

const CONTENT_MESSAGES = new Set([
  'media_found', 'drm_detected', 'magnet_clicked', 'link_download',
  'bar_get_state', 'bar_download', 'bar_send_page',
  'bar_list_formats', 'bar_pick_format'
]);

function resultForPopup(ack) {
  if (ack.accepted) return { ok: true, message: 'Sent to XDM.' };
  if (ack.duplicate) return { ok: true, duplicate: true, message: 'Already in XDM.' };
  return { ok: false, message: messageForFailure(ack) };
}

api.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  if (!msg || typeof msg !== 'object' || typeof msg.type !== 'string') return false;
  const handler = Object.prototype.hasOwnProperty.call(handlers, msg.type) ? handlers[msg.type] : null;
  if (!handler) return false;
  const fromContent = CONTENT_MESSAGES.has(msg.type);
  if (fromContent ? !isContentScriptSender(sender) : !isExtensionPageSender(sender)) return false;
  ready
    .then(() => handler(msg, sender))
    .then((r) => sendResponse(r), (e) => sendResponse({ ok: false, message: errText(e) }));
  return true; // keep the channel open for the async response
});

api.storage.onChanged.addListener((changes, area) => {
  if (area !== 'local' || !changes.settings) return;
  const before = settings;
  settings = sanitizeSettings(changes.settings.newValue);
  if (before.contextMenu !== settings.contextMenu) rebuildMenus();
  if (before.mediaDetection && !settings.mediaDetection) {
    for (const tabId of mediaTabs.keys()) clearTab(tabId, mediaTabs.get(tabId).pageKey);
  }
  broadcastState();
  if (before.floatingBar !== settings.floatingBar || before.mediaDetection !== settings.mediaDetection) {
    maybe(api.tabs.query({})).then((tabs) => {
      for (const t of tabs || []) {
        if (typeof t.id === 'number') pushMediaBar(t.id);
      }
    }).catch(() => {});
  }
});

// ---------------------------------------------------------------------------
// Startup
// ---------------------------------------------------------------------------

api.runtime.onInstalled.addListener(() => {
  ready.then(rebuildMenus);
});

if (api.runtime.onStartup) {
  api.runtime.onStartup.addListener(() => {
    ready.then(() => connect());
  });
}

const ready = (async () => {
  await Promise.all([loadSettings(), loadMediaState()]);
})();

// The browser may put this script to sleep while it has no connection, which would also
// stop the retry timer. A one-minute alarm wakes it to look for XDM again, so the
// extension connects by itself whenever XDM is installed or opened later.
if (api.alarms?.onAlarm) {
  api.alarms.onAlarm.addListener((alarm) => {
    if (alarm.name !== KEEPALIVE_ALARM) return;
    ready.then(() => {
      if (!conn.port) connect();
      else if (conn.helloAcked) postToHost({ type: 'ping' });
    });
  });
  try {
    maybe(api.alarms.create(KEEPALIVE_ALARM, { periodInMinutes: 1 })).catch(() => {});
  } catch (e) {
    console.warn('XDM: alarms unavailable', e);
  }
}

ready.then(() => {
  rebuildMenus();
  connect();
});
