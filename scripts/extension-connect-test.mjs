#!/usr/bin/env node
/*
 * Real-browser check of the "nothing to connect" promise.
 *
 * It loads the built extension into a real Chromium, with the real XDM program as the
 * native messaging host, inside a throw-away home folder, and checks that the two find
 * each other with no step in between:
 *
 *   1. XDM never opened        -> the extension says it is waiting for XDM
 *   2. XDM is opened           -> the extension connects by itself
 *   3. XDM is closed           -> the extension notices
 *   4. XDM is opened again     -> connected again by itself
 *   5. a page is sent          -> the request reaches XDM and XDM answers
 *   6. browser starts first    -> the browser starts XDM in the background and connects
 *   7. that is turned off      -> the browser leaves XDM closed
 *
 * Nothing outside the throw-away folder is read or written: your own browsers, their
 * profiles and your XDM data are not involved.
 *
 * Needs (not part of the project's dependencies):
 *   - playwright-core:  npm i --prefix /tmp/xdm-ext-test playwright-core
 *   - a Chromium that still accepts --load-extension (Chromium or Chrome for Testing)
 *
 *   XDM_TEST_PLAYWRIGHT=/tmp/xdm-ext-test \
 *   XDM_TEST_CHROMIUM="/path/to/Google Chrome for Testing" \
 *   node scripts/extension-connect-test.mjs
 *
 * Optional: XDM_TEST_BIN (default target/debug/xdm), XDM_TEST_OUT (JSON report path).
 * macOS and Linux only (it relies on HOME to move the home folder).
 */
import { spawn, execFileSync } from 'node:child_process';
import { createRequire } from 'node:module';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const APP = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const PW_DIR = process.env.XDM_TEST_PLAYWRIGHT || APP;
const CHROMIUM = process.env.XDM_TEST_CHROMIUM;
const XDM = path.resolve(process.env.XDM_TEST_BIN || path.join(APP, 'target/debug/xdm'));
const OUT = process.env.XDM_TEST_OUT;
const EXT = path.join(APP, 'extension/dist/chromium');
const EXT_ID = 'eoegleljilhhmnfbbibbjeekkfomplfa';
const HOST_FILE = 'com.xdmmanager.host.json';

if (!CHROMIUM || !fs.existsSync(CHROMIUM)) {
  console.error('Set XDM_TEST_CHROMIUM to a Chromium or Chrome for Testing program.');
  process.exit(2);
}
for (const [what, p] of [['XDM program', XDM], ['built extension', path.join(EXT, 'manifest.json')]]) {
  if (!fs.existsSync(p)) {
    console.error(`Missing ${what}: ${p}`);
    process.exit(2);
  }
}
const { chromium } = createRequire(path.join(PW_DIR, 'package.json'))('playwright-core');

const home = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), 'xdm-connect-'));
const mac = process.platform === 'darwin';
// The profile folder of a Chrome edition XDM knows, so XDM's own registration reaches it.
const profile = mac
  ? path.join(home, 'Library/Application Support/Google/Chrome for Testing')
  : path.join(home, '.config/google-chrome-for-testing');
const dataDir = mac ? path.join(home, 'Library/Application Support/XDM') : path.join(home, '.local/share/XDM');
fs.mkdirSync(profile, { recursive: true });
const env = { ...process.env, HOME: home, XDG_CONFIG_HOME: path.join(home, '.config'), XDG_DATA_HOME: path.join(home, '.local/share') };

const steps = [];
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let context = null;
let popup = null;
const apps = new Set();

function record(step, passed, detail) {
  steps.push({ step, passed, detail });
  console.log(`${passed ? 'PASS' : 'FAIL'}  ${step}${detail ? `  (${detail})` : ''}`);
}

function xdmPids() {
  try {
    return execFileSync('pgrep', ['-f', `${XDM} --background`], { encoding: 'utf8' }).split('\n').filter(Boolean).map(Number);
  } catch {
    return [];
  }
}

function startApp() {
  const p = spawn(XDM, ['--background'], { env, stdio: 'ignore' });
  apps.add(p);
  p.on('exit', () => apps.delete(p));
  return p;
}

async function stopApp() {
  for (const pid of xdmPids()) {
    try { process.kill(pid, 'SIGTERM'); } catch { /* gone */ }
  }
  for (let i = 0; i < 40 && xdmPids().length; i++) await sleep(250);
  // A stopped app leaves its address file behind; the host must cope with a stale one.
}

async function startBrowser() {
  context = await chromium.launchPersistentContext(profile, {
    executablePath: CHROMIUM,
    headless: true,
    env,
    ignoreDefaultArgs: ['--disable-extensions'],
    args: [`--disable-extensions-except=${EXT}`, `--load-extension=${EXT}`]
  });
  popup = await context.newPage();
  await popup.goto(`chrome-extension://${EXT_ID}/popup.html`);
}

async function stopBrowser() {
  if (context) await context.close().catch(() => {});
  context = null;
  popup = null;
}

/** What the popup shows, read from the popup page itself (it refreshes on its own). */
async function shown() {
  return popup.evaluate(async () => {
    const s = await chrome.runtime.sendMessage({ type: 'get_state' });
    return { status: s.status, appVersion: s.appVersion, lastError: s.lastError, text: document.getElementById('statusText')?.textContent || '' };
  });
}

async function waitFor(status, seconds) {
  const until = Date.now() + seconds * 1000;
  let last = null;
  const t0 = Date.now();
  while (Date.now() < until) {
    last = await shown().catch((e) => ({ status: 'error', lastError: String(e) }));
    if (last.status === status) return { ok: true, last, secs: ((Date.now() - t0) / 1000).toFixed(1) };
    await sleep(500);
  }
  return { ok: false, last, secs: seconds };
}

const describe = (r) => `${r.last?.status || '?'} after ${r.secs}s${r.last?.lastError ? `; ${r.last.lastError}` : ''}`;

async function main() {
  // 1. XDM has never been opened: no registration exists anywhere in this home folder.
  await startBrowser();
  let r = await waitFor('not_installed', 20);
  record('before XDM is ever opened the extension waits for it', r.ok, describe(r));

  // 2. Open XDM. It registers itself; the extension must connect with no action here.
  const manifest = path.join(profile, 'NativeMessagingHosts', HOST_FILE);
  const started = Date.now();
  startApp();
  let registeredAfter = null;
  while (Date.now() - started < 30000 && registeredAfter === null) {
    if (fs.existsSync(manifest)) registeredAfter = ((Date.now() - started) / 1000).toFixed(1);
    else await sleep(100);
  }
  record('XDM registers itself with the browser when it starts', registeredAfter !== null, `${manifest.replace(home, '~')} after ${registeredAfter ?? '30+'}s; XDM processes: ${xdmPids().length}`);
  r = await waitFor('connected', 40);
  record('the extension connects by itself once XDM is open', r.ok && r.last.appVersion.length > 0, describe(r));

  // 3. Close XDM: the extension notices at its next ping (25 s) or the one-minute alarm.
  await stopApp();
  r = await waitFor('not_running', 75);
  record('the extension notices that XDM was closed', r.ok, describe(r));

  // 4. Open XDM again: connected again, still without touching the extension.
  startApp();
  r = await waitFor('connected', 75);
  record('opening XDM again reconnects by itself', r.ok, describe(r));

  // 5. Send a page. The request must reach XDM and come back with XDM's own answer.
  const page = await context.newPage();
  await page.goto('https://example.com/', { waitUntil: 'domcontentloaded' }).catch(() => {});
  const tabId = await popup.evaluate(async () => (await chrome.tabs.query({ url: 'https://example.com/*' }))[0]?.id ?? null);
  const sent = tabId === null ? { ok: false, message: 'the test page did not open' } : await popup.evaluate((id) => chrome.runtime.sendMessage({ type: 'send_page', tabId: id }), tabId);
  const answered = !!sent && (sent.ok === true || /licen[cs]e/i.test(sent.message || ''));
  record('a page sent from the browser reaches XDM and is answered', answered, sent?.message || JSON.stringify(sent));
  await page.close();

  // 6. Browser first, XDM closed: the browser starts XDM in the background by itself.
  await stopBrowser();
  await stopApp();
  await startBrowser();
  r = await waitFor('connected', 45);
  record('a browser starting first opens XDM in the background and connects', r.ok && xdmPids().length > 0, `${describe(r)}; XDM processes: ${xdmPids().length}`);

  // 7. With that switched off (as Settings does), the browser leaves XDM closed.
  await stopBrowser();
  await stopApp();
  fs.writeFileSync(path.join(dataDir, 'host.json'), JSON.stringify({ autostart: false }));
  await startBrowser();
  r = await waitFor('not_running', 30);
  await sleep(3000);
  record('with autostart off the browser leaves XDM closed', r.ok && xdmPids().length === 0, `${describe(r)}; XDM processes: ${xdmPids().length}`);
}

let failed = false;
try {
  await main();
} catch (e) {
  failed = true;
  record('test run', false, String(e?.stack || e));
} finally {
  await stopBrowser();
  await stopApp();
  fs.rmSync(home, { recursive: true, force: true });
}
const passed = steps.filter((s) => s.passed).length;
console.log(`\n${passed}/${steps.length} passed`);
if (OUT) fs.writeFileSync(OUT, JSON.stringify({ chromium: CHROMIUM, platform: process.platform, steps }, null, 2));
process.exit(failed || passed !== steps.length ? 1 : 0);
