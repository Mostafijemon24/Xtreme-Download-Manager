/*
 * XDM Manager Integration - content script.
 *
 * Finds downloadable media on the page (<video>, <audio>, <source>, Open Graph
 * media tags, links to media files and streaming manifests) and reports it to
 * the background script. Also answers "collect_links" for "Download all links".
 *
 * It only reads the DOM. It never runs code provided by the page.
 */
(() => {
  'use strict';

  if (globalThis.__xdmContentLoaded) return;
  globalThis.__xdmContentLoaded = true;

  const api = globalThis.browser ?? globalThis.chrome;
  function alive() {
    try {
      return Boolean(api && api.runtime && api.runtime.id);
    } catch {
      return false;
    }
  }
  if (!alive()) return;

  const MEDIA_EXT_KIND = {
    mp4: 'video', webm: 'video', mkv: 'video', mov: 'video', m4v: 'video', avi: 'video',
    mp3: 'audio', m4a: 'audio', aac: 'audio', wav: 'audio', flac: 'audio', ogg: 'audio', opus: 'audio',
    m3u8: 'video', mpd: 'video'
  };
  const OG_SELECTORS = [
    'og:video', 'og:video:url', 'og:video:secure_url',
    'og:audio', 'og:audio:url', 'og:audio:secure_url'
  ].map((p) => `meta[property="${p}"], meta[name="${p}"]`).join(', ');
  const MAX_ANCHORS = 5000;
  const MAX_ITEMS = 50;
  const SCAN_DELAY_MS = 800;

  let enabled = true;
  let drmSeen = false;
  let drmReported = false;
  let pageKey = keyOf(location.href);
  /** url -> protected flag already reported */
  const reported = new Map();
  let scanTimer = null;

  function keyOf(href) {
    try {
      const u = new URL(href);
      u.hash = '';
      return u.href;
    } catch {
      return String(href || '');
    }
  }

  function absUrl(value) {
    if (typeof value !== 'string' || !value.trim()) return null;
    try {
      const u = new URL(value.trim(), document.baseURI);
      return u.protocol === 'http:' || u.protocol === 'https:' ? u.href : null;
    } catch {
      return null;
    }
  }

  function extOfUrl(href) {
    try {
      const last = new URL(href).pathname.split('/').pop() || '';
      const m = /\.([A-Za-z0-9]{1,5})$/.exec(last);
      return m ? m[1].toLowerCase() : '';
    } catch {
      return '';
    }
  }

  function text(value, max = 200) {
    return typeof value === 'string' ? value.replace(/\s+/g, ' ').trim().slice(0, max) : '';
  }

  function labelFor(el) {
    return text(el.getAttribute('title')) ||
      text(el.getAttribute('aria-label')) ||
      text(el.closest('figure')?.querySelector('figcaption')?.textContent) ||
      text(document.title);
  }

  function safeSend(message) {
    if (!alive()) {
      teardown();
      return;
    }
    try {
      const p = api.runtime.sendMessage(message);
      if (p && typeof p.catch === 'function') {
        p.catch((err) => {
          const text = String(err && (err.message || err) || '');
          if (/context invalidated|extension.?reloaded/i.test(text) || !alive()) teardown();
        });
      }
    } catch {
      // Extension was reloaded/updated; this content script is orphaned.
      teardown();
    }
  }

  function reportDrm() {
    drmSeen = true;
    if (!drmReported) {
      drmReported = true;
      safeSend({ type: 'drm_detected' });
    }
  }

  function collectMedia() {
    const items = [];
    const seen = new Set();
    const add = (url, kind, label, isProtected) => {
      if (!url || seen.has(url) || items.length >= MAX_ITEMS) return;
      seen.add(url);
      items.push({ url, kind, label, protected: !!isProtected });
    };

    // <video> / <audio> elements (and their <source> children).
    for (const el of document.querySelectorAll('video, audio')) {
      const kind = el.tagName === 'AUDIO' ? 'audio' : 'video';
      const isProtected = !!el.mediaKeys || drmSeen;
      if (el.mediaKeys) reportDrm();
      const label = labelFor(el);
      const candidates = [el.currentSrc, el.getAttribute('src')];
      for (const s of el.querySelectorAll('source')) candidates.push(s.getAttribute('src'));
      for (const c of candidates) {
        // blob:/data:/mediastream: sources are rejected by absUrl.
        add(absUrl(c), kind, label, isProtected);
      }
    }

    // Open Graph media tags (only when they point at media, not an HTML player page).
    for (const meta of document.querySelectorAll(OG_SELECTORS)) {
      const url = absUrl(meta.getAttribute('content'));
      if (!url) continue;
      const prop = (meta.getAttribute('property') || meta.getAttribute('name') || '').toLowerCase();
      const kind = prop.startsWith('og:audio') ? 'audio' : 'video';
      const typeMeta = document.querySelector(`meta[property="${kind === 'audio' ? 'og:audio:type' : 'og:video:type'}"]`);
      const declared = (typeMeta?.getAttribute('content') || '').toLowerCase();
      const ext = extOfUrl(url);
      const looksMedia = !!MEDIA_EXT_KIND[ext] || declared.startsWith('video/') ||
        declared.startsWith('audio/') || declared.includes('mpegurl') || declared.includes('dash+xml');
      if (!looksMedia || declared === 'text/html') continue;
      const title = document.querySelector('meta[property="og:title"]')?.getAttribute('content');
      add(url, kind, text(title) || text(document.title), drmSeen && (ext === 'm3u8' || ext === 'mpd'));
    }

    // Links to media files and manifests.
    const anchors = document.querySelectorAll('a[href]');
    const limit = Math.min(anchors.length, MAX_ANCHORS);
    for (let i = 0; i < limit && items.length < MAX_ITEMS; i++) {
      const a = anchors[i];
      const url = absUrl(a.getAttribute('href'));
      if (!url) continue;
      const kind = MEDIA_EXT_KIND[extOfUrl(url)];
      if (!kind) continue;
      add(url, kind, text(a.textContent) || text(a.getAttribute('title')), false);
    }
    return items;
  }

  function scan() {
    scanTimer = null;
    if (!enabled) return;
    const key = keyOf(location.href);
    if (key !== pageKey) {
      // Single-page-app navigation: start over.
      pageKey = key;
      reported.clear();
      drmSeen = false;
      drmReported = false;
    }
    const fresh = [];
    for (const item of collectMedia()) {
      const prev = reported.get(item.url);
      if (prev === undefined || (item.protected && !prev)) {
        reported.set(item.url, item.protected);
        fresh.push(item);
      }
    }
    if (fresh.length) {
      safeSend({ type: 'media_found', items: fresh, pageUrl: location.href, pageTitle: document.title });
    }
  }

  function scheduleScan(delay = SCAN_DELAY_MS) {
    if (!enabled || scanTimer) return;
    scanTimer = setTimeout(scan, delay);
  }

  function collectLinks() {
    const links = [];
    const seen = new Set();
    for (const a of document.querySelectorAll('a[href], area[href]')) {
      const raw = a.getAttribute('href') || '';
      if (/^\s*(javascript|mailto|tel|data|blob):/i.test(raw)) continue;
      let url;
      try {
        const u = new URL(raw, document.baseURI);
        if (!['http:', 'https:', 'ftp:'].includes(u.protocol)) continue;
        url = u.href;
      } catch {
        continue;
      }
      if (seen.has(url)) continue;
      seen.add(url);
      links.push({ url, text: text(a.textContent, 120) });
      if (links.length >= 5000) break;
    }
    return links;
  }

  // ----- listeners -----

  const observer = new MutationObserver(() => scheduleScan());

  function onMediaEvent() {
    scheduleScan(300);
  }

  function onEncrypted() {
    // Fired by <video>/<audio> when encrypted (EME/DRM) media is encountered.
    reportDrm();
    reported.clear();
    scheduleScan(100);
  }

  function onMessage(msg, sender, sendResponse) {
    if (!msg || typeof msg !== 'object') return false;
    if (msg.type === 'collect_links') {
      if (window !== window.top) return false;
      sendResponse({ links: collectLinks(), pageUrl: location.href, pageTitle: document.title });
      return false;
    }
    if (msg.type === 'rescan') {
      reported.clear();
      drmReported = false;
      if (drmSeen) reportDrm();
      scheduleScan(100);
    }
    return false;
  }

  function onStorageChanged(changes, area) {
    if (area !== 'local' || !changes.settings) return;
    const next = changes.settings.newValue?.mediaDetection !== false;
    if (next === enabled) return;
    enabled = next;
    if (enabled) {
      reported.clear();
      start();
    } else {
      stop();
    }
  }

  function start() {
    if (!document.documentElement) return;
    observer.observe(document.documentElement, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ['src', 'href', 'content']
    });
    scheduleScan(200);
  }

  function stop() {
    observer.disconnect();
    if (scanTimer) clearTimeout(scanTimer);
    scanTimer = null;
  }

  function teardown() {
    stop();
    document.removeEventListener('loadstart', onMediaEvent, true);
    document.removeEventListener('loadedmetadata', onMediaEvent, true);
    document.removeEventListener('encrypted', onEncrypted, true);
    document.removeEventListener('click', onClick, true);
    try { api.runtime.onMessage.removeListener(onMessage); } catch { /* ignore */ }
    try { api.storage.onChanged.removeListener(onStorageChanged); } catch { /* ignore */ }
    try { globalThis.__xdmContentLoaded = false; } catch { /* ignore */ }
  }

  const DOWNLOAD_EXT = new Set([
    'zip', 'rar', '7z', 'tar', 'gz', 'tgz', 'bz2', 'xz', 'zst',
    'exe', 'msi', 'msix', 'dmg', 'pkg', 'deb', 'rpm', 'appimage', 'apk', 'iso', 'img', 'bin',
    'mp4', 'mkv', 'avi', 'mov', 'm4v', 'webm', 'wmv', 'flv', 'ts', 'm3u8', 'mpd',
    'mp3', 'm4a', 'aac', 'flac', 'wav', 'ogg', 'opus', 'wma',
    'pdf', 'epub', 'torrent'
  ]);

  function hrefExt(href) {
    try {
      const path = new URL(href, document.baseURI).pathname;
      const m = /\.([A-Za-z0-9]{1,10})$/.exec(path.split('/').pop() || '');
      return m ? m[1].toLowerCase() : '';
    } catch {
      return '';
    }
  }

  function looksDownloadable(a) {
    if (!a || !a.href) return false;
    const href = a.href;
    if (/^\s*magnet:/i.test(href)) return 'magnet';
    if (a.hasAttribute('download')) return 'file';
    const ext = hrefExt(href);
    if (DOWNLOAD_EXT.has(ext)) return 'file';
    // Common download endpoints (third-party hosts).
    if (/[?&](download|dl|file|getfile|torrent)=/i.test(href)) return 'file';
    if (/\/(download|dl|get|files?)\b/i.test(href) && /^https?:/i.test(href)) return 'file';
    return false;
  }

  // Magnets + clear download links → XDM (magnetic capture). Leave ordinary navigation alone.
  function onClick(ev) {
    if (ev.defaultPrevented || ev.button !== 0 || ev.metaKey || ev.ctrlKey || ev.shiftKey || ev.altKey) return;
    const a = ev.target && ev.target.closest ? ev.target.closest('a[href]') : null;
    if (!a) return;
    const kind = looksDownloadable(a);
    if (!kind) return;
    const href = a.href;
    if (kind === 'magnet') {
      ev.preventDefault();
      ev.stopPropagation();
      try {
        const p = api.runtime.sendMessage({ type: 'magnet_clicked', url: href });
        Promise.resolve(p).then((r) => { if (!r || r.open) location.href = href; }).catch(() => { location.href = href; });
      } catch {
        location.href = href;
      }
      return;
    }
    // File-like link: ask background; if capture is off or XDM refuses, let the browser continue.
    ev.preventDefault();
    ev.stopPropagation();
    try {
      const p = api.runtime.sendMessage({
        type: 'link_download',
        url: href,
        filename: a.getAttribute('download') || '',
        pageUrl: location.href,
        pageTitle: document.title
      });
      Promise.resolve(p).then((r) => {
        if (r && r.ok) return;
        // Fall back to a normal navigation / download.
        const tmp = document.createElement('a');
        tmp.href = href;
        if (a.hasAttribute('download')) tmp.setAttribute('download', a.getAttribute('download') || '');
        tmp.rel = 'noopener';
        tmp.style.display = 'none';
        document.documentElement.appendChild(tmp);
        tmp.click();
        tmp.remove();
      }).catch(() => { location.href = href; });
    } catch {
      location.href = href;
    }
  }
  document.addEventListener('click', onClick, true);

  // Media events don't bubble; capture-phase listeners on the document still see them.
  document.addEventListener('loadstart', onMediaEvent, true);
  document.addEventListener('loadedmetadata', onMediaEvent, true);
  document.addEventListener('encrypted', onEncrypted, true);
  api.runtime.onMessage.addListener(onMessage);
  api.storage.onChanged.addListener(onStorageChanged);

  // Start once we know whether media detection is enabled.
  Promise.resolve(api.storage.local.get('settings'))
    .then((got) => {
      enabled = got?.settings?.mediaDetection !== false;
    })
    .catch(() => {})
    .finally(() => {
      if (enabled) start();
    });
})();
