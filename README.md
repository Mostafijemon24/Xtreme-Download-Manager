This build contains the original game's own files, for the private use of the person who owns the game, on their own computer. It must not be shared or published.

> Note: the line above is a required project header. XDM actually contains **none** of the original program's files, code, names or artwork — see `CREDITS.md`.

# XDM — Extreme Download Manager (XDM Manager)

**This release is free and open: no licence key, account or trial.** Licensing is dormant and can be switched on later; see `docs/LICENSING.md`. See also `docs/INSTALL.md`, `docs/TEST-REPORT.md`, `docs/RELEASE-NOTES.md`, `docs/YOUTUBE-AND-MEDIA.md` (video and music sites through the yt-dlp engine) and `docs/SOURCES-SURVEY.md` (every yt-dlp source checked through XDM, with the result for each).

A professional download manager for macOS, Windows and Linux (Android is not started; see the limits below), inspired by the ease of use of classic download managers, with its own original design.

**Stack:** Tauri 2 · Rust (Tokio, reqwest, SQLite) · React + TypeScript · FFmpeg/FFprobe · yt-dlp (installed on request) · WebExtensions + Native Messaging · separate Rust licence server.

## What works (and is tested)

| Area | Status |
|---|---|
| Multi-connection segmented downloads with dynamic segment splitting, range validation, single-connection fallback | ✅ tested (`tests/integration.rs`, self-test) |
| Pause / resume, automatic retries with back-off, recovery after dropped connections, crash/restart recovery of segments, change detection (ETag/Last-Modified/size) | ✅ tested |
| Verification: size, SHA-256, file-signature check (HTML never saved as media, wrong extensions corrected), FFprobe playability | ✅ tested |
| Intelligent link analysis (validate → redirects → headers → type → disposition → file/page → adapter → formats) | ✅ tested |
| Adapters: direct files, HTML5/Open Graph pages, HLS (variants + alternate audio), DASH, Internet Archive API, Wikimedia Commons API; DRM/live/unsupported services refused honestly | ✅ HLS/HTML/direct tested locally; archive.org & Commons need internet |
| Video and music sites (YouTube, Vimeo, TikTok, Instagram, Facebook, X, Twitch, SoundCloud and others) through the **yt-dlp engine**: installed on request with checksum verification, real quality list, audio-only, playlists/channels, pause/resume, sign-in cookies; DRM services still refused | ✅ 1631 of yt-dlp's 1751 sources checked through XDM on macOS: 358 downloaded, 199 lists read, 968 not readable from here (link gone, sign-in, region, blocked, extractor out of date), details in `docs/SOURCES-SURVEY.md`; YouTube also in `tests/live.rs`; whole path tested offline with a stand-in engine. Sign-in cookies and real downloads on Windows/Linux not tested |
| FFmpeg: stream copy vs real transcode per container (MP4, MKV, WebM, MOV, M4V, AVI; MP3, M4A, AAC, WAV, FLAC, Opus, OGG), separate audio+video merge, output verification | ✅ tested (MP3, MKV copy, WebM VP9/Opus, HLS→MP4 merge) |
| Magnet links + .torrent export (BitTorrent v1 info hash, cross-checked with an independent implementation) | ✅ tested |
| Networks: Wi-Fi / Ethernet / USB-tethered mobile detection, per-interface bound connections, Wi-Fi only / Mobile only / Automatic / Hybrid (segments spread over interfaces), measured per-interface speed and data, latency, failover, monthly mobile limit | ✅ distribution & accounting tested; real two-network bonding needs two live networks |
| Queues & scheduler (priorities, limits, sequential, daily/weekly/once, overnight windows) | ✅ unit tested |
| Browser extension (Chrome, Edge, Brave, Chromium, Vivaldi, Opera, Firefox) + native messaging host + secure local IPC. **Connects by itself:** XDM registers with every browser when it is installed/opened and keeps the registration current; the extension keeps trying, starts XDM in the background when the browser needs it (can be turned off), and reconnects after XDM is closed and reopened | ✅ tested in a real browser (Chrome for Testing on macOS, Chromium on Linux x86_64) with `scripts/extension-connect-test.mjs`, 8 of 8 checks; Chrome, Edge, Brave, Opera, Vivaldi and Firefox themselves, and Windows, not tested. Adding the extension to each browser is still one step by the person |
| Licensing: **switched off in 1.0.0** (open access). The dormant module (device key, signed entitlements, one active device, transfer, revocation, history, trial) is tested with licensing switched on in tests only | ✅ open-access verified (0 licence requests); module tested |
| Admin dashboard (licences, customers, subscriptions, releases, audit, RBAC) | ✅ tested (in `license-server/`) |
| Updater (signed updates via the licence server's `/v1/updates`) | configured; needs a published release |

## Not finished in this version (honest limits)

- **Safari extension:** needs full Xcode + an Apple developer account (`xcrun safari-web-extension-converter extension/dist/safari-source`). Shown as "Not available yet" in the app.
- **Apple signing/notarization, Windows code signing:** set up in `.github/workflows/release.yml`, needs certificates.
- **Windows:** the installer `XDM_1.0.0_x64-setup.exe` (NSIS) is cross-built on the Mac and has **never been run on Windows**. It is unsigned, so SmartScreen will warn. The MSI needs a Windows machine (WiX).
- **Linux:** x86_64 `.deb` and `.rpm` are built in an Ubuntu 22.04 container, where the tests, the 20-step self-test (real window under Xvfb) and the browser connection test pass. Not tried on a real Linux desktop. No AppImage (linuxdeploy fails in the container), no arm64 package. The command name `/usr/bin/xdm` is also used by the old X display manager package.
- **Android:** a full app is built (Tauri 2 + bundled Python/FFmpeg/yt-dlp). Links arrive through Share → XDM (there are no browser extensions on Android). Release APK: `gen/android/app/build/outputs/apk/universal/release/` (sign before installing). Tested on the Pixel_10_Pro emulator: UI opens, Share delivers a link into Add URL; a finished download on the emulator was not completed in this round (emulator kept disconnecting).
- **Firefox:** a release needs the add-on signed by Mozilla; until then it loads as a temporary add-on.
- **Remote bonding relay / MPTCP:** hybrid mode aggregates bandwidth for servers that allow multi-part (range) downloads. A relay for arbitrary traffic is documented in `docs/networking.md` but not included.
- **Seeding:** magnet links/torrents are created, never published or seeded automatically; open the .torrent in a torrent app to share.
- **Update rollback:** the Tauri updater has no rollback; keep the previous installer.
- **FTP:** not supported in this version (http/https only).
- **yt-dlp engine extras:** no subtitles, SponsorBlock, chapters, live-stream recording, proxy setting or followed channels; course platforms, image galleries and Telegram aren't covered. YouTube needs Deno, Node.js or Bun installed for all formats. See `docs/YOUTUBE-AND-MEDIA.md`.

## Running

- Build: `npm install && npm run build && node extension/build.mjs && cargo build` (debug) or `npx tauri build` (installers).
- Linux packages from a Mac: `bash scripts/linux-docker-build.sh amd64` (Docker; builds, tests and packages inside Ubuntu 22.04; results in `target/linux/amd64/out`).
- Windows installer from a Mac: `brew install mingw-w64 makensis`, `rustup target add x86_64-pc-windows-gnu`, then `CARGO_TARGET_DIR=target/windows npx tauri build --target x86_64-pc-windows-gnu --bundles nsis`.
- Browser connection test: `node scripts/extension-connect-test.mjs` (needs `playwright-core` and a Chromium; see the top of the script).
- Licence server for development: double-click `scripts/Start Licence Server (development).command`; the test key and admin login are in `license-server/dev-data/DEV-CREDENTIALS.txt`.
- Production licence server: see `license-server/README.md`, then put its URL and public key into `config/license.json` before building.
- Tests: `cargo test --workspace` (unit + end-to-end + licence server). Internet tests: `cargo test --test live -- --ignored`.
- `xdm --self-test out.json` drives the real UI end to end in an isolated temp folder; `xdm --screenshot out.png` captures the window with real transfers.

See `docs/architecture.md`, `docs/networking.md`, `MECHANICS.md`.
