/*
 * XDM Manager Integration - settings page.
 * Settings live in storage.local under the "settings" key; the background
 * script picks up changes immediately through storage.onChanged.
 */
(() => {
  'use strict';

  const api = globalThis.browser ?? globalThis.chrome;
  const $ = (id) => document.getElementById(id);

  const DEFAULT_EXTENSIONS = [
    'zip', 'rar', '7z', 'tar', 'gz', 'tgz', 'bz2', 'xz', 'zst',
    'exe', 'msi', 'msix', 'dmg', 'pkg', 'deb', 'rpm', 'appimage', 'apk', 'iso', 'img', 'bin',
    'mp4', 'mkv', 'avi', 'mov', 'm4v', 'webm', 'wmv', 'flv',
    'mp3', 'm4a', 'aac', 'flac', 'wav', 'ogg', 'opus', 'wma',
    'pdf', 'epub', 'torrent'
  ];
  const DEFAULTS = {
    captureDownloads: true,
    contextMenu: true,
    mediaDetection: true,
    floatingBar: true,
    notifyApp: true,
    captureMagnets: true,
    interceptOverride: false,
    minSizeMB: 1,
    extensions: DEFAULT_EXTENSIONS
  };

  let savedTimer = null;

  function normalizeExtensions(value) {
    const out = new Set();
    for (const raw of String(value || '').split(/[\s,;]+/)) {
      const e = raw.trim().replace(/^\.+/, '').toLowerCase();
      if (/^[a-z0-9]{1,10}$/.test(e)) out.add(e);
    }
    return [...out];
  }

  function fill(s) {
    $('captureDownloads').checked = s.captureDownloads !== false;
    $('contextMenu').checked = s.contextMenu !== false;
    $('mediaDetection').checked = s.mediaDetection !== false;
    $('floatingBar').checked = s.floatingBar !== false;
    $('notifyApp').checked = s.notifyApp !== false;
    $('captureMagnets').checked = s.captureMagnets !== false;
    $('interceptOverride').checked = s.interceptOverride === true;
    $('minSizeMB').value = String(Number.isFinite(Number(s.minSizeMB)) ? s.minSizeMB : DEFAULTS.minSizeMB);
    $('extensions').value = (Array.isArray(s.extensions) ? s.extensions : DEFAULT_EXTENSIONS).join(', ');
    syncDisabled();
  }

  function syncDisabled() {
    const own = $('interceptOverride').checked;
    $('minSizeMB').disabled = !own;
    $('extensions').disabled = !own;
  }

  function read() {
    let mb = Number($('minSizeMB').value);
    if (!Number.isFinite(mb) || mb < 0) mb = DEFAULTS.minSizeMB;
    return {
      captureDownloads: $('captureDownloads').checked,
      contextMenu: $('contextMenu').checked,
      mediaDetection: $('mediaDetection').checked,
      floatingBar: $('floatingBar').checked,
      notifyApp: $('notifyApp').checked,
      captureMagnets: $('captureMagnets').checked,
      interceptOverride: $('interceptOverride').checked,
      minSizeMB: Math.min(mb, 1e6),
      extensions: normalizeExtensions($('extensions').value)
    };
  }

  function showSaved(text) {
    $('savedText').textContent = text;
    clearTimeout(savedTimer);
    savedTimer = setTimeout(() => { $('savedText').textContent = ''; }, 3000);
  }

  async function save(next) {
    await api.storage.local.set({ settings: next });
    fill(next);
    showSaved('Saved');
  }

  function formatMB(bytes) {
    const mb = bytes / (1024 * 1024);
    return mb >= 10 || Number.isInteger(mb) ? String(Math.round(mb)) : mb.toFixed(1);
  }

  async function showAppDefaults() {
    try {
      const state = await api.runtime.sendMessage({ type: 'get_state' });
      if (!state || !state.known) return;
      const h = state.hostIntercept;
      const types = h.extensions.length ? `${h.extensions.length} file types` : 'no file types';
      $('appDefaults').textContent = h.enabled
        ? `XDM captures files of at least ${formatMB(h.minSizeBytes)} MB and ${types}.`
        : 'Download capture is turned off in XDM\'s own settings.';
    } catch { /* background not ready */ }
  }

  async function init() {
    globalThis.DPIcons.hydrate();
    $('extVersion').textContent = `v${api.runtime.getManifest().version}`;
    let stored = {};
    try {
      stored = (await api.storage.local.get('settings'))?.settings || {};
    } catch { /* use defaults */ }
    fill({ ...DEFAULTS, ...stored });

    $('interceptOverride').addEventListener('change', syncDisabled);
    $('saveButton').addEventListener('click', () => save(read()));
    $('resetButton').addEventListener('click', () => save({ ...DEFAULTS }));

    // Toggles save immediately; text fields save with the button.
    for (const id of ['captureDownloads', 'contextMenu', 'mediaDetection', 'notifyApp', 'captureMagnets', 'interceptOverride']) {
      $(id).addEventListener('change', () => save(read()));
    }

    api.storage.onChanged.addListener((changes, area) => {
      if (area === 'local' && changes.settings && changes.settings.newValue) {
        // Keep in sync with the popup's "Capture downloads" toggle.
        $('captureDownloads').checked = changes.settings.newValue.captureDownloads !== false;
      }
    });
    api.runtime.onMessage.addListener((msg) => {
      if (msg && msg.type === 'state_changed') showAppDefaults();
      return false;
    });
    showAppDefaults();
  }

  init();
})();
