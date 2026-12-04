/*
 * XDM Manager Integration - toolbar popup.
 * Shows the real native-messaging connection state, the "Capture downloads"
 * toggle, media detected on the current tab, and "Send current page".
 */
(() => {
  'use strict';

  const api = globalThis.browser ?? globalThis.chrome;
  const { icon, hydrate } = globalThis.DPIcons;
  const $ = (id) => document.getElementById(id);

  const STATUS = {
    connecting: { cls: 'pill--idle', text: 'Connecting…', help: '' },
    connected: { cls: 'pill--ok', text: 'Connected to XDM', help: '' },
    not_running: {
      cls: 'pill--warn',
      text: 'XDM not running',
      help: 'Open the XDM app. This connects by itself as soon as XDM is running.'
    },
    not_installed: {
      cls: 'pill--err',
      text: 'Waiting for XDM',
      help: 'Install XDM and open it once. This connects by itself; there is nothing to set up.'
    },
    forbidden: {
      cls: 'pill--warn',
      text: 'Connecting to XDM…',
      help: 'Keep XDM open. This extension registers itself and connects automatically — tap Retry if it stalls.'
    }
  };

  let tabId = null;
  let state = null;
  let toastTimer = null;

  function send(message) {
    return Promise.resolve(api.runtime.sendMessage(message));
  }

  function formatBytes(n) {
    if (!(n > 0)) return '';
    const units = ['B', 'KB', 'MB', 'GB', 'TB'];
    let i = 0;
    let v = n;
    while (v >= 1024 && i < units.length - 1) {
      v /= 1024;
      i++;
    }
    return `${v >= 10 || i === 0 ? Math.round(v) : v.toFixed(1)} ${units[i]}`;
  }

  function showToast(message, ok) {
    const el = $('toast');
    el.textContent = message;
    el.className = `toast ${ok ? 'toast--ok' : 'toast--err'}`;
    el.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { el.hidden = true; }, 5000);
  }

  function renderStatus(s) {
    const info = STATUS[s.status] || STATUS.not_running;
    const pill = $('statusPill');
    pill.className = `pill ${info.cls}`;
    $('statusText').textContent = info.text;

    const help = $('statusHelp');
    help.hidden = !info.help;
    $('statusHelpText').textContent = info.help;

    const licence = $('licence');
    if (s.status === 'connected' || s.status === 'not_running') {
      if (s.licensed === true) {
        licence.textContent = 'Licence active';
        licence.hidden = false;
      } else if (s.licensed === false) {
        licence.textContent = 'Not licensed';
        licence.hidden = false;
      } else {
        licence.hidden = true;
      }
    } else {
      licence.hidden = true;
    }
    $('appVersion').textContent = s.appVersion ? `v${s.appVersion}` : '';
  }

  function renderCapture(s) {
    const toggle = $('captureToggle');
    toggle.checked = s.settings.captureDownloads;
    let hint = 'Send browser downloads to XDM';
    if (!s.settings.captureDownloads) hint = 'Off — the browser keeps its downloads';
    else if (s.status !== 'connected') hint = 'Works while XDM is running';
    else if (s.known && !s.hostIntercept.enabled) hint = 'Turned off in XDM\'s settings';
    $('captureHint').textContent = hint;
  }

  function mediaRow(item) {
    const li = document.createElement('li');
    li.className = `media-item${item.protected ? ' media-item--protected' : ''}`;

    const iconBox = document.createElement('span');
    iconBox.className = 'media-item__icon';
    iconBox.appendChild(icon(item.kind === 'audio' ? 'audio' : 'video'));
    li.appendChild(iconBox);

    const body = document.createElement('span');
    body.className = 'media-item__body';
    const label = document.createElement('span');
    label.className = 'media-item__label';
    label.textContent = item.label || item.filename || item.url;
    label.title = item.filename ? `${item.label}\n${item.filename}` : item.label;
    body.appendChild(label);

    if (item.protected) {
      const p = document.createElement('span');
      p.className = 'media-item__protected';
      p.appendChild(icon('lock'));
      const t = document.createElement('span');
      t.textContent = 'Protected — can\'t be downloaded';
      p.appendChild(t);
      body.appendChild(p);
    } else {
      const meta = document.createElement('span');
      meta.className = 'media-item__meta';
      const bits = [item.host];
      if (item.format) bits.push(item.format);
      const size = formatBytes(item.size);
      if (size) bits.push(size);
      if (item.filename && item.filename !== item.label) bits.push(item.filename);
      meta.textContent = bits.filter(Boolean).join(' · ');
      meta.title = item.url;
      body.appendChild(meta);
    }
    li.appendChild(body);

    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'button button--small';
    button.appendChild(icon('download'));
    const bt = document.createElement('span');
    bt.textContent = 'Download';
    button.appendChild(bt);
    button.disabled = item.protected;
    if (item.protected) button.title = 'Protected — can\'t be downloaded';
    button.addEventListener('click', async () => {
      button.disabled = true;
      try {
        const r = await send({ type: 'download_media', tabId, url: item.url });
        showToast(r?.message || 'Done.', !!r?.ok);
      } catch {
        showToast('Something went wrong. Please try again.', false);
      } finally {
        button.disabled = item.protected;
      }
    });
    li.appendChild(button);
    return li;
  }

  function renderMedia(s) {
    const list = $('mediaList');
    const empty = $('mediaEmpty');
    const items = s.media || [];
    $('mediaCount').textContent = items.length ? `(${items.length})` : '';
    if (!s.settings.mediaDetection) {
      empty.textContent = 'Media detection is turned off in Settings.';
      empty.hidden = false;
      list.replaceChildren();
      return;
    }
    empty.textContent = 'No media found on this page.';
    empty.hidden = items.length > 0;
    list.replaceChildren(...items.map(mediaRow));
  }

  function renderPage(s) {
    const button = $('sendPageButton');
    button.disabled = !(s.tab && s.tab.sendable);
    button.title = button.disabled ? 'This page can\'t be sent to XDM' : (s.tab?.url || '');
  }

  async function renderPermission(s) {
    const notice = $('permissionNotice');
    if (!api.permissions?.contains) {
      notice.hidden = true;
      return;
    }
    try {
      const has = await api.permissions.contains({ origins: ['<all_urls>'] });
      notice.hidden = has;
    } catch {
      notice.hidden = true;
    }
    void s;
  }

  async function refresh() {
    try {
      state = await send({ type: 'get_state', tabId });
    } catch {
      state = null;
    }
    if (!state || !state.settings) return;
    renderStatus(state);
    renderCapture(state);
    renderMedia(state);
    renderPage(state);
    renderPermission(state);
  }

  async function init() {
    hydrate();
    try {
      const [tab] = await api.tabs.query({ active: true, currentWindow: true });
      tabId = tab && typeof tab.id === 'number' ? tab.id : null;
    } catch {
      tabId = null;
    }

    $('captureToggle').addEventListener('change', async (e) => {
      const checked = e.target.checked;
      const got = await api.storage.local.get('settings');
      const next = { ...(got?.settings || {}), captureDownloads: checked };
      await api.storage.local.set({ settings: next });
    });

    $('sendPageButton').addEventListener('click', async () => {
      const button = $('sendPageButton');
      button.disabled = true;
      try {
        const r = await send({ type: 'send_page', tabId });
        showToast(r?.message || 'Done.', !!r?.ok);
      } catch {
        showToast('Something went wrong. Please try again.', false);
      } finally {
        renderPage(state || {});
      }
    });

    $('retryButton').addEventListener('click', async () => {
      $('statusText').textContent = 'Connecting…';
      $('statusPill').className = 'pill pill--idle';
      try { await send({ type: 'reconnect' }); } catch { /* ignore */ }
      refresh();
    });

    $('grantButton').addEventListener('click', async () => {
      try {
        await api.permissions.request({ origins: ['<all_urls>'] });
      } catch { /* ignore */ }
      refresh();
    });

    $('optionsLink').addEventListener('click', (e) => {
      e.preventDefault();
      api.runtime.openOptionsPage();
      window.close();
    });

    let refreshTimer = null;
    api.runtime.onMessage.addListener((msg) => {
      if (msg && msg.type === 'state_changed' && !refreshTimer) {
        refreshTimer = setTimeout(() => {
          refreshTimer = null;
          refresh();
        }, 150);
      }
      return false;
    });

    await refresh();
  }

  init();
})();
