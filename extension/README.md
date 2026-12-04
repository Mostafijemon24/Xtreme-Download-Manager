# XDM Manager Integration (browser extension)

The XDM browser extension sends downloads, links and media from the browser to the
XDM desktop app. It uses Manifest V3 and talks to the app over native messaging
(host `com.xdmmanager.host`). It is plain JavaScript with no frameworks and no npm dependencies.

| Browser | Build | Background |
|---|---|---|
| Chrome, Edge, Brave, Opera, Vivaldi (Chromium 116+) | `dist/chromium/` | service worker |
| Firefox 115+ | `dist/firefox/` | event page (`background.scripts`) |
| Safari (macOS) | `dist/safari-source/` → Xcode project | converted by Apple's tool |

## Layout

```
extension/
  src/                    shared sources (used by every browser)
    background.js         native messaging, context menus, download capture, media list
    content.js            finds media and links on the page
    popup.html/.css/.js   toolbar popup
    options.html/.css/.js settings page
    icons.js              16px line icons, built with DOM APIs
  icons/                  icon16/32/48/128.png (placeholders are generated if missing)
  manifest.chromium.json  Chromium manifest (includes "key" -> fixed extension ID)
  manifest.firefox.json   Firefox manifest
  build.mjs               build script
  signing/                Chromium signing key (do not ship, do not commit to public places)
```

## Build

```sh
node app/extension/build.mjs
```

Needs Node 18 or newer, nothing else. The script:

1. checks every `.js` file with `node --check`;
2. creates placeholder icons in `icons/` if any are missing (real PNGs, replace them any time);
3. validates both manifests (valid JSON, required fields and permissions, Firefox id and minimum
   version, and that the Chromium `key` really gives the ID `eoegleljilhhmnfbbibbjeekkfomplfa`);
4. writes `dist/chromium/`, `dist/firefox/` and `dist/safari-source/` (the Chromium build without
   `key`), then checks every file each manifest and HTML page refers to exists;
5. writes store packages to `dist/packages/`:
   - `xdm-chromium-store-<version>.zip` - Chromium build **without** `key`, for the Chrome
     Web Store and Microsoft Edge Add-ons;
   - `xdm-firefox-<version>.zip` - for addons.mozilla.org (AMO signs it and returns an `.xpi`).

The build fails with a list of problems if anything is wrong.

## Install

### Chrome, Edge, Brave, Opera, Vivaldi

For development or a direct install:

1. Open `chrome://extensions` (Edge: `edge://extensions`, Brave: `brave://extensions`,
   Opera: `opera://extensions`, Vivaldi: `vivaldi://extensions`).
2. Turn on **Developer mode**.
3. Click **Load unpacked** and choose `app/extension/dist/chromium`.

The ID is always `eoegleljilhhmnfbbibbjeekkfomplfa` because the manifest carries the `key`.
Chromium browsers can't install the `.zip` directly: it is for uploading to the Chrome Web Store
or Edge Add-ons. Users then install from the store page.

### Firefox

- **Testing:** open `about:debugging#/runtime/this-firefox` → **Load Temporary Add-on…** → pick
  `app/extension/dist/firefox/manifest.json`. It stays until Firefox restarts.
- **Real install:** upload `dist/packages/xdm-firefox-<version>.zip` to AMO, either listed
  (public on addons.mozilla.org) or unlisted (self-distributed). AMO signs it and gives back a
  signed `.xpi` which users open in Firefox. Release Firefox only installs signed add-ons.

On Firefox 115-126, access to websites declared in `host_permissions` is optional and may be off
after install. The popup then shows **"XDM needs access to websites…" → Allow access**,
which asks Firefox for the permission. Without it, capture, cookies and media detection can't work.

### Safari (macOS)

Safari extensions must ship inside a macOS app, so this needs **full Xcode** (not only the
Command Line Tools) and an **Apple Developer account** for signing and distribution.

```sh
node app/extension/build.mjs
xcrun safari-web-extension-converter app/extension/dist/safari-source \
  --project-location <output folder> --app-name "XDM Manager Integration" \
  --bundle-identifier <your.bundle.id> --macos-only
```

Open the generated Xcode project, set the signing team, build, then enable the extension in
Safari → Settings → Extensions (for unsigned local builds, first turn on Develop → Allow
Unsigned Extensions).

Safari limits to know about:
- Safari has no `downloads` API, so **download capture does not work in Safari**; the right-click
  menu, media list and "Send current page" do. The code checks for each API and skips what's missing.
- Safari has no `notifications` API; messages are logged instead.
- `runtime.connectNative` in Safari talks to the **containing app's extension handler**
  (`SafariWebExtensionHandler`), not to `com.xdmmanager.host`. The handler has to forward the
  same JSON messages to XDM (see "Notes for the native host" below). The hello message
  reports `"browser":"safari"` there.

## Native messaging registration

Users never touch a terminal, and there is nothing to connect by hand.

- **The app registers itself.** Every time XDM starts it writes the host manifest for each
  browser on the computer (Chrome, Edge, Brave, Opera, Vivaldi, Chromium, Firefox, and their
  Beta/Dev/Canary editions and common forks), and it looks again every two minutes, so a
  browser installed while XDM is open is picked up too. On Windows the installer does the same
  at install time; the Linux `.deb`/`.rpm` install system-wide manifests for Chrome, Chromium,
  Edge and Firefox. On macOS (drag-to-Applications, no installer) XDM has to be opened once.
- **The extension finds it.** It asks for the host when the browser starts and keeps asking
  (every 1–8 s while XDM isn't there yet, and from a one-minute alarm that wakes a sleeping
  background script). The popup shows **"Waiting for XDM"** until then, and switches to
  **"Connected to XDM"** by itself.
- **The browser can start XDM.** If the browser starts first, the host starts XDM in the
  background (no window) on the extension's first greeting, so the two are connected without
  opening anything. This can be turned off in XDM → Settings → Browser Integration
  ("Start XDM when a browser needs it"); a download always starts XDM.
- **Closing and reopening XDM** needs nothing either: the extension asks every 5 s while XDM is
  closed, greets it again when it is back, and receives the current rules with every answer.

`scripts/extension-connect-test.mjs` checks all of this in a real Chromium with the real app.

For reference, the host manifest the app writes (path to the host binary differs per platform):

```json
{
  "name": "com.xdmmanager.host",
  "description": "XDM native messaging host",
  "path": "/absolute/path/to/xdm-native-host",
  "type": "stdio",
  "allowed_origins": ["chrome-extension://eoegleljilhhmnfbbibbjeekkfomplfa/"]
}
```

Firefox uses `"allowed_extensions": ["xdm@xdmmanager.app"]` instead of `allowed_origins`.

Once the Chrome Web Store and Edge Add-ons assign their IDs, add `chrome-extension://<store-id>/`
for each to `allowed_origins` too (see "Publishing").

Where the manifest goes:

| Browser | macOS (per user) | Linux (per user) | Windows |
|---|---|---|---|
| Chrome | `~/Library/Application Support/Google/Chrome/NativeMessagingHosts/` | `~/.config/google-chrome/NativeMessagingHosts/` | registry `HKCU\Software\Google\Chrome\NativeMessagingHosts\com.xdmmanager.host` |
| Edge | `~/Library/Application Support/Microsoft Edge/NativeMessagingHosts/` | `~/.config/microsoft-edge/NativeMessagingHosts/` | `HKCU\Software\Microsoft\Edge\NativeMessagingHosts\…` |
| Brave | `~/Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts/` | `~/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts/` | uses Chrome's key |
| Vivaldi | `~/Library/Application Support/Vivaldi/NativeMessagingHosts/` | `~/.config/vivaldi/NativeMessagingHosts/` | uses Chrome's key |
| Opera | uses Chrome's location | uses Chrome's location | uses Chrome's key |
| Chromium | `~/Library/Application Support/Chromium/NativeMessagingHosts/` | `~/.config/chromium/NativeMessagingHosts/` | uses Chrome's key |
| Firefox | `~/Library/Application Support/Mozilla/NativeMessagingHosts/` | `~/.mozilla/native-messaging-hosts/` | `HKCU\Software\Mozilla\NativeMessagingHosts\…` |

File name: `com.xdmmanager.host.json`. On Windows the registry value's default is the full path to
that JSON file.

## Features

- **Right-click menu:** "Download with XDM" on links, images, video and audio; "Download all
  links on this page with XDM" on the page (links are collected by the content script,
  de-duplicated, and sent one by one; at most 2000).
- **Download capture:** only while XDM is running and its own capture setting is on (from
  `hello_ack.intercept`), and the popup's **Capture downloads** toggle is on (default on).
  - Chromium: the browser download is paused the moment it is created, checked, and sent. If
    XDM accepts it (or already has it), the browser download is cancelled and removed from
    the list; otherwise it is resumed, so a download is never lost.
  - Firefox: pausing is tried first and used when it works. When Firefox can't pause a download that
    has just started, and only when XDM is confirmed connected and running, the extension
    cancels the browser download, sends it to XDM, and if XDM doesn't take it
    (rejected, timeout, disconnected) starts it again in Firefox. The restarted download uses
    Firefox's own cookies; a download that needed a form POST can't be restarted this way.
  - Skipped: `blob:`/`data:` and other non-web URLs, files smaller than the minimum size when the
    size is known, private/incognito windows. Eligible: file type in the list, or known size at or
    above the minimum.
  - Holding Alt/Option to bypass can't be detected from the downloads API; use the toolbar toggle.
  - The options page can replace XDM's size and file-type rules with this browser's own.
- **Duplicates:** the same URL is not sent again within 10 seconds. If XDM answers
  `duplicate: true`, the user sees "Already in XDM".
- **Media list:** `<video>`, `<audio>`, `<source>` with web addresses (not `blob:`), Open Graph
  video/audio tags that point at media, links to `.mp4 .webm .mkv .mov .m4v .avi .mp3 .m4a .aac .wav
  .flac .ogg .opus .m3u8 .mpd`, plus network responses of type `video/*`, `audio/*`, HLS and DASH
  manifests. Segments (`.ts`, `.m4s`…) and responses under 300 KB (except manifests) are ignored.
  Up to 50 per tab, shown as a badge count, cleared on navigation and when the tab closes.
- **Protected media:** when the page uses encrypted media (a `<video>` with `mediaKeys`, or an
  `encrypted` event), items are marked **"Protected — can't be downloaded"** and their Download
  button is disabled. Detection is best effort; the extension never claims DRM media can be saved.
- **Popup:** real connection state of the native port (green **Connected to XDM**, amber
  **XDM not running**, red **Waiting for XDM** until XDM has been installed and opened once),
  licence state, capture toggle, media list, **Send current page to XDM**, link to Settings.
- **Settings:** minimum size (MB), file types, right-click menu on/off, media detection on/off.

## Permissions and why they are needed

| Permission | Why |
|---|---|
| `nativeMessaging` | Talk to the XDM app (`com.xdmmanager.host`). |
| `alarms` | Wake once a minute to look for XDM again, so the extension connects by itself when XDM is installed or opened later. |
| `downloads` | See new browser downloads, pause, resume, cancel and remove the ones XDM takes. |
| `contextMenus` | "Download with XDM" right-click items. |
| `cookies` | Pass the site's cookies with a download so signed-in downloads work in XDM. Read only for the URL being sent. |
| `webRequest` | Notice video/audio responses and streaming manifests (read-only, non-blocking). |
| `scripting` | Add the content script to tabs that were open before the extension was installed, for "Download all links". |
| `storage` | Settings (local) and the per-tab media list (session, cleared when the browser closes). |
| `notifications` | Short messages such as "XDM isn't running. Open the app and try again." |
| `host_permissions: <all_urls>` | Content script on every page, cookies and response headers for any site, tab address and title. |

`tabs` is not requested: with `<all_urls>` host access the extension already gets the tab address
and title, so it would add nothing.

## Security

- No secrets in the extension. Cookies are read only for the URL being sent and passed straight
  to the local app; nothing is sent to any server by the extension.
- Only `http`, `https` and `ftp` URLs are ever sent.
- The content script only reads the DOM; it never runs page-provided code. Pages can't message the
  extension (`externally_connectable` is not declared) and the background checks every sender.
- No inline scripts; MV3's default content security policy applies. No `innerHTML` with page data.

## Publishing

- **Version:** bump `version` in both manifests (they must match; the build checks).
- **Chrome Web Store / Edge Add-ons:** upload `dist/packages/xdm-chromium-store-<v>.zip`.
  The stores don't accept the `key` field, so the package omits it and each store assigns its own
  extension ID. Add each store ID to the native host's `allowed_origins` (in the desktop app) before
  release, keeping `eoegleljilhhmnfbbibbjeekkfomplfa` for unpacked/enterprise installs. Justify
  `nativeMessaging`, `<all_urls>`, `cookies`, `downloads` and `webRequest` in the review form using
  the table above; a privacy policy URL is required because cookies and URLs are handled.
  Enterprise/self-hosted installs can use a `.crx` packed with `signing/chromium-extension-key.pem`
  (keeps the fixed ID); never ship the `.pem`.
- **Firefox (AMO):** upload `dist/packages/xdm-firefox-<v>.zip`. The manifest declares
  `data_collection_permissions: { required: ["none"] }` because the extension itself transmits
  nothing off the device (data only goes to the local XDM app); review this if that
  changes. Firefox versions older than 140 ignore that key with a warning.
- **Safari / Mac App Store:** archive the converted Xcode project and submit through App Store
  Connect, or notarize the app for direct distribution.

## Message protocol (implemented)

One long-lived `runtime.connectNative("com.xdmmanager.host")` port. If it closes, the extension
reconnects after 1 s, 2 s, 4 s… up to 30 s; a user action (menu, popup) reconnects at once.

Extension → host:

```json
{"type":"hello","browser":"chrome|edge|brave|firefox|opera|vivaldi|chromium","extension_version":"1.0.0"}
{"type":"ping"}
{"type":"download","id":"<uuid>","url":"…","referrer":"…","filename":"…","mime":"…","file_size":0,
 "cookies":"a=b; c=d","user_agent":"…","source":"context_menu|intercept|media|popup",
 "page_url":"…","page_title":"…","media":{"kind":"video|audio","label":"…"}}
```

- `hello` is sent right after connecting; `ping` every 25 seconds after `hello_ack`.
- In `download`: `referrer`, `filename`, `mime`, `page_url`, `page_title` are always present and are
  `""` when unknown; `file_size` is always present and is `0` when unknown; `cookies` is left out
  when there are none; `media` only appears for media items. `filename` is a bare file name (no
  folders). With `"source":"popup"` the `url` is the page itself, for the app to analyse.

Host → extension: `hello_ack`, `pong`, `download_ack`, `error` as specified. Each `download` waits
up to 15 seconds for the `download_ack` with the same `id`; after that it counts as failed (and a
captured browser download is resumed). Unknown message types are ignored.
