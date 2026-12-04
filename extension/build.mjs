#!/usr/bin/env node
/*
 * XDM Manager Integration - build script (Node 18+, no dependencies).
 *
 *   node app/extension/build.mjs
 *
 * Produces:
 *   dist/chromium/        unpacked Chromium build (Chrome, Edge, Brave, Opera, Vivaldi) with "key"
 *   dist/firefox/         unpacked Firefox build (MV3, background.scripts)
 *   dist/safari-source/   Chromium build without "key", input for xcrun safari-web-extension-converter
 *   dist/packages/xdm-chromium-<v>.zip         Load unpacked (includes "key" → fixed ID)
 *   dist/packages/xdm-chromium-store-<v>.zip   Chrome Web Store / Edge Add-ons upload ("key" removed)
 *   dist/packages/xdm-firefox-<v>.zip          addons.mozilla.org upload (becomes a signed .xpi)
 *
 * Creates placeholder icons in icons/ only when they are missing.
 */
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import zlib from 'node:zlib';

const ROOT = path.dirname(fileURLToPath(import.meta.url));
const SRC = path.join(ROOT, 'src');
const ICONS = path.join(ROOT, 'icons');
const DIST = path.join(ROOT, 'dist');
const ICON_SIZES = [16, 32, 48, 128];
const EXPECTED_CHROMIUM_ID = 'eoegleljilhhmnfbbibbjeekkfomplfa';
const EXPECTED_GECKO_ID = 'xdm@xdmmanager.app';

const problems = [];
const fail = (msg) => problems.push(msg);
const log = (msg) => console.log(msg);

// ---------------------------------------------------------------------------
// PNG writer (placeholder icons)
// ---------------------------------------------------------------------------

const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length);
  const td = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(td));
  return Buffer.concat([len, td, crc]);
}

function encodePng(size, rgba) {
  const raw = Buffer.alloc((size * 4 + 1) * size);
  for (let y = 0; y < size; y++) {
    raw[y * (size * 4 + 1)] = 0; // filter: none
    rgba.copy(raw, y * (size * 4 + 1) + 1, y * size * 4, (y + 1) * size * 4);
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', zlib.deflateSync(raw, { level: 9 })),
    pngChunk('IEND', Buffer.alloc(0))
  ]);
}

/** Coverage of the icon shape at normalised point (x, y) in [0,1]: 0 none, 1 blue, 2 white. */
function iconSample(x, y) {
  // Rounded square.
  const r = 0.22;
  const cx = Math.min(Math.max(x, r), 1 - r);
  const cy = Math.min(Math.max(y, r), 1 - r);
  if ((x - cx) ** 2 + (y - cy) ** 2 > r * r) return 0;
  // White down arrow: shaft, head, base bar.
  if (x >= 0.43 && x <= 0.57 && y >= 0.18 && y <= 0.56) return 2;
  if (y >= 0.44 && y <= 0.72) {
    const half = 0.25 * (0.72 - y) / 0.28;
    if (Math.abs(x - 0.5) <= half) return 2;
  }
  if (x >= 0.24 && x <= 0.76 && y >= 0.78 && y <= 0.86) return 2;
  return 1;
}

function drawIcon(size) {
  const ss = 4; // supersampling
  const out = Buffer.alloc(size * size * 4);
  for (let py = 0; py < size; py++) {
    for (let px = 0; px < size; px++) {
      let blue = 0;
      let white = 0;
      for (let sy = 0; sy < ss; sy++) {
        for (let sx = 0; sx < ss; sx++) {
          const v = iconSample((px + (sx + 0.5) / ss) / size, (py + (sy + 0.5) / ss) / size);
          if (v === 1) blue++;
          else if (v === 2) white++;
        }
      }
      const n = ss * ss;
      const a = (blue + white) / n;
      const i = (py * size + px) * 4;
      if (a === 0) continue;
      const wf = white / (blue + white);
      // #2563eb blended with white by the white fraction.
      out[i] = Math.round(0x25 + (255 - 0x25) * wf);
      out[i + 1] = Math.round(0x63 + (255 - 0x63) * wf);
      out[i + 2] = Math.round(0xeb + (255 - 0xeb) * wf);
      out[i + 3] = Math.round(255 * a);
    }
  }
  return encodePng(size, out);
}

function isValidPng(file) {
  try {
    const b = fs.readFileSync(file);
    return b.length > 33 && b.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])) &&
      b.subarray(12, 16).toString('ascii') === 'IHDR';
  } catch {
    return false;
  }
}

function ensureIcons() {
  fs.mkdirSync(ICONS, { recursive: true });
  for (const size of ICON_SIZES) {
    const file = path.join(ICONS, `icon${size}.png`);
    if (fs.existsSync(file)) {
      if (!isValidPng(file)) fail(`icons/icon${size}.png exists but is not a valid PNG`);
      continue;
    }
    fs.writeFileSync(file, drawIcon(size));
    log(`  created placeholder icons/icon${size}.png`);
  }
}

// ---------------------------------------------------------------------------
// ZIP writer (store packages)
// ---------------------------------------------------------------------------

function listFiles(dir, base = dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...listFiles(full, base));
    else if (entry.isFile() && entry.name !== '.DS_Store') out.push(path.relative(base, full).split(path.sep).join('/'));
  }
  return out;
}

function writeZip(zipPath, dir) {
  const files = listFiles(dir);
  const locals = [];
  const centrals = [];
  let offset = 0;
  const DOS_TIME = 0; // 00:00:00
  const DOS_DATE = (0 << 9) | (1 << 5) | 1; // 1980-01-01, reproducible
  for (const rel of files) {
    const data = fs.readFileSync(path.join(dir, rel));
    const deflated = zlib.deflateRawSync(data, { level: 9 });
    const useDeflate = deflated.length < data.length;
    const body = useDeflate ? deflated : data;
    const name = Buffer.from(rel, 'utf8');
    const crc = crc32(data);

    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0x0800, 6); // UTF-8 names
    local.writeUInt16LE(useDeflate ? 8 : 0, 8);
    local.writeUInt16LE(DOS_TIME, 10);
    local.writeUInt16LE(DOS_DATE, 12);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(body.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(name.length, 26);
    local.writeUInt16LE(0, 28);
    locals.push(local, name, body);

    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0x0800, 8);
    central.writeUInt16LE(useDeflate ? 8 : 0, 10);
    central.writeUInt16LE(DOS_TIME, 12);
    central.writeUInt16LE(DOS_DATE, 14);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(body.length, 20);
    central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(name.length, 28);
    central.writeUInt16LE(0, 30);
    central.writeUInt16LE(0, 32);
    central.writeUInt16LE(0, 34);
    central.writeUInt16LE(0, 36);
    central.writeUInt32LE(0, 38);
    central.writeUInt32LE(offset, 42);
    centrals.push(central, name);

    offset += local.length + name.length + body.length;
  }
  const centralBuf = Buffer.concat(centrals);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(0, 4);
  end.writeUInt16LE(0, 6);
  end.writeUInt16LE(files.length, 8);
  end.writeUInt16LE(files.length, 10);
  end.writeUInt32LE(centralBuf.length, 12);
  end.writeUInt32LE(offset, 16);
  end.writeUInt16LE(0, 20);
  fs.writeFileSync(zipPath, Buffer.concat([...locals, centralBuf, end]));
  return files.length;
}

// ---------------------------------------------------------------------------
// Manifests and validation
// ---------------------------------------------------------------------------

function readJson(file) {
  try {
    return JSON.parse(fs.readFileSync(file, 'utf8'));
  } catch (e) {
    fail(`${path.relative(ROOT, file)} is not valid JSON: ${e.message}`);
    return null;
  }
}

function chromiumIdFromKey(key) {
  const der = Buffer.from(key, 'base64');
  const hex = createHash('sha256').update(der).digest('hex').slice(0, 32);
  return [...hex].map((c) => String.fromCharCode('a'.charCodeAt(0) + parseInt(c, 16))).join('');
}

function referencedFiles(m) {
  const files = new Set();
  const add = (f) => { if (typeof f === 'string' && f) files.add(f); };
  Object.values(m.icons || {}).forEach(add);
  Object.values(m.action?.default_icon || {}).forEach(add);
  add(m.action?.default_popup);
  add(m.options_ui?.page);
  add(m.background?.service_worker);
  (m.background?.scripts || []).forEach(add);
  for (const cs of m.content_scripts || []) {
    (cs.js || []).forEach(add);
    (cs.css || []).forEach(add);
  }
  return [...files];
}

/** Scripts and stylesheets referenced by the HTML pages that ship. */
function htmlReferences(dir) {
  const refs = new Set();
  for (const f of fs.readdirSync(dir).filter((n) => n.endsWith('.html'))) {
    const html = fs.readFileSync(path.join(dir, f), 'utf8');
    for (const m of html.matchAll(/<(?:script|link)\b[^>]*?(?:src|href)="([^"]+)"/g)) {
      if (!/^[a-z]+:/i.test(m[1])) refs.add(m[1]);
    }
    if (/<script\b(?![^>]*\bsrc=)[^>]*>/i.test(html)) fail(`${f} contains an inline <script> (blocked by MV3 CSP)`);
  }
  return [...refs];
}

function validateManifest(m, label, { flavour }) {
  if (!m) return;
  const req = (cond, msg) => { if (!cond) fail(`${label}: ${msg}`); };
  req(m.manifest_version === 3, 'manifest_version must be 3');
  req(m.name === 'XDM Manager Integration', 'name must be "XDM Manager Integration"');
  req(/^\d+(\.\d+){0,3}$/.test(m.version || ''), 'version must be 1-4 dot-separated integers');
  req(typeof m.description === 'string' && m.description.length <= 132, 'description required (<= 132 chars)');
  const perms = new Set(m.permissions || []);
  for (const p of ['nativeMessaging', 'contextMenus', 'downloads', 'storage', 'cookies', 'notifications', 'webRequest', 'scripting']) {
    req(perms.has(p), `missing permission "${p}"`);
  }
  req((m.host_permissions || []).includes('<all_urls>'), 'host_permissions must include <all_urls>');
  req(m.action?.default_popup === 'popup.html', 'action.default_popup must be popup.html');
  req(m.options_ui?.page === 'options.html', 'options_ui.page must be options.html');
  if (flavour === 'chromium') {
    req(m.background?.service_worker === 'background.js', 'background.service_worker must be background.js');
    req(typeof m.key === 'string', '"key" is required for the fixed extension ID');
    if (typeof m.key === 'string') {
      const id = chromiumIdFromKey(m.key);
      req(id === EXPECTED_CHROMIUM_ID, `key gives extension ID ${id}, expected ${EXPECTED_CHROMIUM_ID}`);
    }
  } else if (flavour === 'firefox') {
    req(Array.isArray(m.background?.scripts) && m.background.scripts.includes('background.js'),
      'background.scripts must include background.js');
    req(!m.background?.service_worker, 'Firefox build must not use background.service_worker');
    req(m.browser_specific_settings?.gecko?.id === EXPECTED_GECKO_ID, `gecko.id must be ${EXPECTED_GECKO_ID}`);
    req(m.browser_specific_settings?.gecko?.strict_min_version === '115.0', 'gecko.strict_min_version must be 115.0');
    req(!('key' in m), 'Firefox manifest must not contain "key"');
  } else if (flavour === 'safari') {
    req(!('key' in m), 'Safari source must not contain "key"');
  }
}

function validateOutput(dir, label) {
  const m = readJson(path.join(dir, 'manifest.json'));
  if (!m) return null;
  for (const f of [...referencedFiles(m), ...htmlReferences(dir)]) {
    if (!fs.existsSync(path.join(dir, f))) fail(`${label}: referenced file missing: ${f}`);
  }
  for (const f of referencedFiles(m).filter((x) => x.endsWith('.png'))) {
    if (fs.existsSync(path.join(dir, f)) && !isValidPng(path.join(dir, f))) fail(`${label}: ${f} is not a valid PNG`);
  }
  return m;
}

function checkSyntax(file) {
  try {
    execFileSync(process.execPath, ['--check', file], { stdio: 'pipe' });
  } catch (e) {
    fail(`syntax error in ${path.relative(ROOT, file)}:\n${String(e.stderr || e.message)}`);
  }
}

// ---------------------------------------------------------------------------
// Build
// ---------------------------------------------------------------------------

function copyDir(from, to) {
  fs.mkdirSync(to, { recursive: true });
  for (const entry of fs.readdirSync(from, { withFileTypes: true })) {
    if (entry.name.startsWith('.')) continue;
    const s = path.join(from, entry.name);
    const d = path.join(to, entry.name);
    if (entry.isDirectory()) copyDir(s, d);
    else if (entry.isFile()) fs.copyFileSync(s, d);
  }
}

function assemble(target, manifest) {
  const out = path.join(DIST, target);
  fs.rmSync(out, { recursive: true, force: true });
  copyDir(SRC, out);
  fs.mkdirSync(path.join(out, 'icons'), { recursive: true });
  for (const size of ICON_SIZES) {
    const f = path.join(ICONS, `icon${size}.png`);
    if (fs.existsSync(f)) fs.copyFileSync(f, path.join(out, 'icons', `icon${size}.png`));
  }
  fs.writeFileSync(path.join(out, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`);
  return out;
}

function withoutKey(manifest) {
  const copy = structuredClone(manifest);
  delete copy.key;
  return copy;
}

function main() {
  log('XDM Manager Integration - build');

  log('Checking sources...');
  if (!fs.existsSync(SRC)) {
    console.error('src/ folder not found');
    process.exit(1);
  }
  for (const f of fs.readdirSync(SRC).filter((n) => n.endsWith('.js'))) checkSyntax(path.join(SRC, f));
  checkSyntax(fileURLToPath(import.meta.url));

  log('Checking icons...');
  ensureIcons();

  log('Reading manifests...');
  const chromium = readJson(path.join(ROOT, 'manifest.chromium.json'));
  const firefox = readJson(path.join(ROOT, 'manifest.firefox.json'));
  validateManifest(chromium, 'manifest.chromium.json', { flavour: 'chromium' });
  validateManifest(firefox, 'manifest.firefox.json', { flavour: 'firefox' });
  if (chromium && firefox && chromium.version !== firefox.version) {
    fail(`version mismatch: chromium ${chromium.version}, firefox ${firefox.version}`);
  }
  if (problems.length) return finish();

  log('Assembling...');
  fs.mkdirSync(DIST, { recursive: true });
  const chromiumDir = assemble('chromium', chromium);
  const firefoxDir = assemble('firefox', firefox);
  const safariDir = assemble('safari-source', withoutKey(chromium));

  validateManifest(validateOutput(chromiumDir, 'dist/chromium'), 'dist/chromium/manifest.json', { flavour: 'chromium' });
  validateManifest(validateOutput(firefoxDir, 'dist/firefox'), 'dist/firefox/manifest.json', { flavour: 'firefox' });
  validateManifest(validateOutput(safariDir, 'dist/safari-source'), 'dist/safari-source/manifest.json', { flavour: 'safari' });
  if (problems.length) return finish();

  log('Packaging...');
  const pkgDir = path.join(DIST, 'packages');
  fs.rmSync(pkgDir, { recursive: true, force: true });
  fs.mkdirSync(pkgDir, { recursive: true });
  // Load-unpacked zip keeps "key" so every install gets the same Chromium ID.
  // Store uploads must not carry "key": the stores assign their own IDs.
  const storeDir = assemble('.chromium-store', withoutKey(chromium));
  const v = chromium.version;
  const loadZip = path.join(pkgDir, `xdm-chromium-${v}.zip`);
  const chromeZip = path.join(pkgDir, `xdm-chromium-store-${v}.zip`);
  const firefoxZip = path.join(pkgDir, `xdm-firefox-${v}.zip`);
  const n0 = writeZip(loadZip, chromiumDir);
  const n1 = writeZip(chromeZip, storeDir);
  const n2 = writeZip(firefoxZip, firefoxDir);
  fs.rmSync(storeDir, { recursive: true, force: true });

  log(`  dist/chromium/          (extension ID ${chromiumIdFromKey(chromium.key)})`);
  log('  dist/firefox/          (gecko id ' + firefox.browser_specific_settings.gecko.id + ')');
  log('  dist/safari-source/    (no "key"; input for xcrun safari-web-extension-converter)');
  log(`  dist/packages/${path.basename(loadZip)}  (${n0} files, Load unpacked)`);
  log(`  dist/packages/${path.basename(chromeZip)}  (${n1} files, store upload only)`);
  log(`  dist/packages/${path.basename(firefoxZip)}  (${n2} files)`);
  return finish();
}

function finish() {
  if (problems.length) {
    console.error(`\nBuild failed with ${problems.length} problem(s):`);
    for (const p of problems) console.error(`  - ${p}`);
    process.exit(1);
  }
  log('\nBuild OK.');
}

main();
