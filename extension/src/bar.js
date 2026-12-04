/*
 * Magnetic IDM-style download bar.
 * Runs in every frame: wherever a video/audio player (or sniffed media) appears,
 * a compact XDM strip shows. Download opens qualities / direct streams and sends
 * them to the desktop app without focusing the main window.
 */
(() => {
  'use strict';
  if (globalThis.__xdmBarLoaded) return;
  globalThis.__xdmBarLoaded = true;
  const api = globalThis.browser ?? globalThis.chrome;

  /** False after the extension is reloaded/updated while this page stays open. */
  function alive() {
    try {
      return Boolean(api && api.runtime && api.runtime.id);
    } catch {
      return false;
    }
  }
  if (!alive()) return;

  const HOST = 'xdm-dl-bar';
  const IS_TOP = window === window.top;
  let on = true;
  let mediaOn = true;
  let dismissed = '';
  let open = false;
  let busy = false;
  let dead = false;
  let state = null;
  let host; let ui;
  let pollTimer = null;
  let observer = null;
  const cleanups = [];

  const pageKey = () => {
    try {
      const u = new URL(location.href);
      u.hash = '';
      return u.href;
    } catch {
      return location.href;
    }
  };

  function teardown() {
    if (dead) return;
    dead = true;
    try { if (pollTimer) clearInterval(pollTimer); } catch { /* ignore */ }
    pollTimer = null;
    try { observer?.disconnect(); } catch { /* ignore */ }
    observer = null;
    for (const fn of cleanups) {
      try { fn(); } catch { /* ignore */ }
    }
    cleanups.length = 0;
    try { host?.remove(); } catch { /* ignore */ }
    host = null;
    ui = null;
    try { globalThis.__xdmBarLoaded = false; } catch { /* ignore */ }
  }

  function ask(m) {
    if (dead || !alive()) {
      teardown();
      return Promise.resolve({ ok: false, message: 'Refresh the page (extension was updated).' });
    }
    try {
      const p = api.runtime.sendMessage(m);
      return Promise.resolve(p).catch((err) => {
        const text = String(err && (err.message || err) || '');
        if (/context invalidated|extension.?reloaded/i.test(text) || !alive()) teardown();
        return { ok: false, message: 'Refresh the page (extension was updated).' };
      });
    } catch (err) {
      const text = String(err && (err.message || err) || '');
      if (/context invalidated|extension.?reloaded/i.test(text) || !alive()) teardown();
      return Promise.resolve({ ok: false, message: 'Refresh the page (extension was updated).' });
    }
  }

  function visible(el) {
    if (!el?.getBoundingClientRect) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 80 || r.height < 45) return false;
    try {
      const s = getComputedStyle(el);
      if (s.display === 'none' || s.visibility === 'hidden' || Number(s.opacity) === 0) return false;
    } catch { /* ignore */ }
    return r.bottom > 20 && r.top < innerHeight - 10;
  }

  function player() {
    const sels = [
      'video', 'audio',
      '#movie_player', 'ytd-player', '.html5-video-player', 'video.html5-main-video',
      '.video-js', '.jwplayer', '.plyr', '.mejs__container', '.vjs-tech',
      '[class*="video-player"]', '[class*="player-container"]', '#player', '.player'
    ];
    let best = null;
    let area = 0;
    for (const sel of sels) {
      let nodes;
      try { nodes = document.querySelectorAll(sel); } catch { continue; }
      for (const el of nodes) {
        const target = el.tagName === 'VIDEO' || el.tagName === 'AUDIO' ? el : (el.querySelector?.('video, audio') || el);
        if (!visible(target) && !visible(el)) continue;
        const r = (visible(target) ? target : el).getBoundingClientRect();
        const a = r.width * r.height;
        if (a > area) {
          area = a;
          best = visible(target) ? target : el;
        }
      }
    }
    return best;
  }

  function mount() {
    if (host?.isConnected) return;
    host = document.getElementById(HOST) || document.createElement('div');
    host.id = HOST;
    Object.assign(host.style, {
      all: 'initial', position: 'fixed', zIndex: '2147483646',
      display: 'none', pointerEvents: 'none'
    });
    (document.documentElement || document.body).appendChild(host);
    const root = host.shadowRoot || host.attachShadow({ mode: 'open' });
    root.innerHTML = `<style>
:host{all:initial}
*{box-sizing:border-box;font:12px/1.3 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif}
.box{pointer-events:auto;position:fixed;width:210px;filter:drop-shadow(0 4px 14px rgba(0,0,0,.35))}
.bar{display:flex;align-items:center;gap:6px;height:28px;padding:0 5px 0 7px;border-radius:6px;
  background:#0f172a;color:#f8fafc;border:1px solid rgba(148,163,184,.4)}
.mark{width:16px;height:16px;border-radius:4px;background:#2563eb;display:grid;place-items:center;flex:none}
.mark svg{width:10px;height:10px}
.lab{flex:1;min-width:0;font-weight:600;font-size:11px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
button{appearance:none;border:0;cursor:pointer;font:inherit;color:inherit;background:transparent}
.dl{height:20px;padding:0 7px;border-radius:4px;background:#2563eb;color:#fff;font-weight:600;font-size:11px;display:inline-flex;align-items:center;gap:3px}
.dl:hover{background:#1d4ed8}.dl:disabled{opacity:.55;cursor:default}
.x{width:20px;height:20px;border-radius:4px;color:#94a3b8;display:grid;place-items:center;font-size:11px}
.x:hover{background:rgba(148,163,184,.2);color:#fff}
.menu{margin-top:3px;background:#0f172a;border:1px solid rgba(148,163,184,.4);border-radius:6px;overflow:hidden;max-height:260px;overflow-y:auto}
.item{display:block;width:100%;text-align:left;padding:7px 10px;color:#e2e8f0;border-top:1px solid rgba(51,65,85,.85)}
.item:first-child{border-top:0}.item:hover{background:rgba(37,99,235,.2)}
.item small{display:block;color:#94a3b8;font-size:10px;margin-top:1px}
.msg{padding:8px 10px;color:#94a3b8}.err{color:#fecaca}.ok{color:#bbf7d0}
</style>
<div class="box">
  <div class="bar">
    <div class="mark" aria-hidden="true"><svg viewBox="0 0 16 16" fill="none" stroke="#fff" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3.5v6.5"/><path d="M5 7.5 8 10.5 11 7.5"/><path d="M4.5 12.5h7"/></svg></div>
    <div class="lab">XDM</div>
    <button type="button" class="dl" data-a="dl"><span data-t>Download</span><span aria-hidden="true">▾</span></button>
    <button type="button" class="x" data-a="x" title="Hide">✕</button>
  </div>
  <div class="menu" hidden></div>
</div>`;
    ui = {
      box: root.querySelector('.box'),
      lab: root.querySelector('.lab'),
      dl: root.querySelector('[data-a="dl"]'),
      dlText: root.querySelector('[data-t]'),
      menu: root.querySelector('.menu')
    };
    root.querySelector('[data-a="x"]').onclick = () => { dismissed = pageKey(); hide(); };
    ui.dl.onclick = () => toggleMenu();
  }

  function place() {
    if (!ui) return;
    const p = player();
    const w = 210;
    let left;
    let top;
    if (p) {
      const r = p.getBoundingClientRect();
      left = Math.max(6, Math.min(r.right - w - 6, innerWidth - w - 6));
      top = Math.max(6, Math.min(r.top + 6, innerHeight - 36));
    } else {
      // Media sniffed but no local player box — pin top-right (top frame only).
      left = Math.max(6, innerWidth - w - 12);
      top = 12;
    }
    ui.box.style.left = `${Math.round(left)}px`;
    ui.box.style.top = `${Math.round(top)}px`;
  }

  function hide() {
    open = false;
    if (ui) ui.menu.hidden = true;
    if (host) host.style.display = 'none';
  }

  function mediaItems() {
    return (state?.items || []).filter((i) => i && i.url && !i.protected);
  }

  function shouldShow() {
    if (dead || !alive()) return false;
    if (!on || !mediaOn || dismissed === pageKey()) return false;
    const p = player();
    const items = mediaItems();
    // Nested frame: only when this frame actually has a player (avoid duplicate empty bars).
    if (!IS_TOP) return !!p;
    // Top frame: player OR sniffed streams.
    if (p) return true;
    if (items.length) return true;
    return false;
  }

  function show() {
    if (dead) return;
    if (!alive()) { teardown(); return; }
    if (!shouldShow()) return hide();
    try {
      mount();
      host.style.display = 'block';
      ui.lab.textContent = 'XDM';
      ui.dl.disabled = busy;
      place();
    } catch (err) {
      const text = String(err && (err.message || err) || '');
      if (/context invalidated/i.test(text)) teardown();
    }
  }

  function menuHtml(html) {
    ui.menu.hidden = false;
    ui.menu.innerHTML = html;
    place();
  }

  function escapeHtml(s) {
    return String(s || '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  }
  function escapeAttr(s) { return escapeHtml(s).replace(/`/g, ''); }

  function flash(text, ok) {
    if (!ui) return;
    open = true;
    menuHtml(`<div class="msg ${ok ? 'ok' : 'err'}">${escapeHtml(text)}</div>`);
    setTimeout(() => { if (ui) { open = false; ui.menu.hidden = true; } }, 1600);
  }

  async function toggleMenu() {
    if (busy) return;
    if (open) { open = false; ui.menu.hidden = true; return; }
    open = true;
    const direct = mediaItems();

    // Prefer sniffed streams/files first (fast, works on any host).
    if (direct.length) {
      const rows = direct.slice(0, 10).map((i, idx) =>
        `<button type="button" class="item" data-u="${escapeAttr(i.url)}" data-i="${idx}">${escapeHtml(i.label || i.filename || i.format || 'Media')}<small>${escapeHtml([i.format, i.host].filter(Boolean).join(' · '))}</small></button>`
      ).join('');
      const extra = state?.pageDownloadable
        ? `<button type="button" class="item" data-page="1">This page (best quality)…<small>Analyse with XDM</small></button>`
        : '';
      menuHtml(rows + extra);
      ui.menu.querySelectorAll('[data-u]').forEach((btn) => {
        btn.onclick = async () => {
          busy = true; show();
          const r = await ask({ type: 'bar_download', url: btn.getAttribute('data-u') });
          busy = false; open = false; ui.menu.hidden = true; show();
          flash(r?.ok ? 'Downloading…' : (r?.message || 'Failed'), !!r?.ok);
        };
      });
      const pageBtn = ui.menu.querySelector('[data-page]');
      if (pageBtn) pageBtn.onclick = () => loadQualities();
      return;
    }
    await loadQualities();
  }

  async function loadQualities() {
    menuHtml('<div class="msg">Finding stream…</div>');
    busy = true; ui.dl.disabled = true; ui.dlText.textContent = '…';
    // Refresh sniffed media from background first.
    const st = await ask({ type: 'bar_get_state' });
    if (st && st.ok !== false) apply(st);
    const r = await ask({ type: 'bar_list_formats' });
    busy = false; ui.dl.disabled = false; ui.dlText.textContent = 'Download';
    if (!open) return;
    if (!r?.ok || !r.formats?.length) {
      menuHtml(`<div class="msg err">${escapeHtml(r?.message || 'No stream found — press play, wait 3s, try again')}</div>`);
      return;
    }
    if (r.title) ui.lab.textContent = String(r.title).slice(0, 26);
    menuHtml(r.formats.map((f, i) => {
      const meta = [f.format, f.host, f.direct ? 'stream' : ''].filter(Boolean).join(' · ');
      return `<button type="button" class="item" data-i="${i}">${escapeHtml(f.label || 'Quality')}${meta ? `<small>${escapeHtml(meta)}</small>` : ''}</button>`;
    }).join(''));
    ui.menu.querySelectorAll('[data-i]').forEach((btn) => {
      btn.onclick = async () => {
        const fmt = r.formats[Number(btn.getAttribute('data-i'))];
        if (!fmt) return;
        busy = true; ui.dl.disabled = true; menuHtml('<div class="msg">Starting…</div>');
        const pick = await ask({ type: 'bar_pick_format', format: { ...fmt, analysisId: r.analysisId } });
        busy = false; ui.dl.disabled = false; open = false; ui.menu.hidden = true; show();
        flash(pick?.ok ? 'Downloading…' : (pick?.message || 'Failed'), !!pick?.ok);
      };
    });
  }

  function apply(payload) {
    if (dead) return;
    state = payload;
    on = payload?.floatingBar !== false;
    mediaOn = payload?.mediaDetection !== false;
    if (dismissed && dismissed !== pageKey()) dismissed = '';
    show();
  }

  function onRuntimeMessage(msg) {
    if (dead || !alive()) { teardown(); return; }
    if (msg?.type === 'media_bar') apply(msg);
  }
  function onStorageChanged(ch, area) {
    if (dead || !alive()) { teardown(); return; }
    if (area !== 'local' || !ch.settings) return;
    on = ch.settings.newValue?.floatingBar !== false;
    mediaOn = ch.settings.newValue?.mediaDetection !== false;
    show();
  }
  try {
    api.runtime.onMessage.addListener(onRuntimeMessage);
    cleanups.push(() => { try { api.runtime.onMessage.removeListener(onRuntimeMessage); } catch { /* ignore */ } });
  } catch { teardown(); return; }
  try {
    api.storage.onChanged.addListener(onStorageChanged);
    cleanups.push(() => { try { api.storage.onChanged.removeListener(onStorageChanged); } catch { /* ignore */ } });
  } catch { /* storage may be unavailable */ }

  const refresh = () => {
    if (dead) return;
    if (!alive()) { teardown(); return; }
    // Show as soon as a local player exists — don't wait on background.
    show();
    ask({ type: 'bar_get_state' }).then((r) => { if (!dead && r && r.ok !== false) apply(r); });
  };

  if (IS_TOP) {
    const _ps = history.pushState;
    const _rs = history.replaceState;
    history.pushState = function (...a) { const r = _ps.apply(this, a); setTimeout(refresh, 40); return r; };
    history.replaceState = function (...a) { const r = _rs.apply(this, a); setTimeout(refresh, 40); return r; };
    addEventListener('popstate', refresh);
    addEventListener('yt-navigate-finish', refresh, true);
    cleanups.push(() => {
      try { history.pushState = _ps; history.replaceState = _rs; } catch { /* ignore */ }
      try { removeEventListener('popstate', refresh); } catch { /* ignore */ }
      try { removeEventListener('yt-navigate-finish', refresh, true); } catch { /* ignore */ }
    });
  }
  const onScroll = () => { if (!dead && host?.style.display !== 'none') place(); };
  const onResize = () => { if (!dead) place(); };
  addEventListener('scroll', onScroll, { passive: true });
  addEventListener('resize', onResize);
  cleanups.push(() => {
    try { removeEventListener('scroll', onScroll); } catch { /* ignore */ }
    try { removeEventListener('resize', onResize); } catch { /* ignore */ }
  });
  // Players often mount late (ads, SPA, iframes).
  pollTimer = setInterval(() => { if (!dead) show(); }, 1200);
  try {
    observer = new MutationObserver(() => { if (!dead && on && mediaOn) show(); });
    observer.observe(document.documentElement || document.body, { childList: true, subtree: true });
  } catch { /* ignore */ }

  try {
    Promise.resolve(api.storage.local.get('settings')).then((g) => {
      if (dead) return;
      on = g?.settings?.floatingBar !== false;
      mediaOn = g?.settings?.mediaDetection !== false;
    }).catch(() => { if (!alive()) teardown(); }).finally(refresh);
  } catch {
    teardown();
  }
})();
