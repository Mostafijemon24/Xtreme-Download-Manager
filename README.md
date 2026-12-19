<p align="center">
  <img src="docs/media/banner.png" alt="XDM — Xtreme Download Manager" width="100%" />
</p>

<p align="center">
  <img src="docs/media/icon.png" alt="XDM icon" width="72" />
</p>

<h1 align="center">XDM — Xtreme Download Manager</h1>

<p align="center">
  Fast multi-connection downloads · video &amp; music sites · torrents · browser integration<br/>
  <strong>macOS · Windows · Linux · Android</strong>
</p>

<p align="center">
  <a href="https://github.com/Mostafijemon24/Xtreme-Download-Manager/releases"><img alt="Release" src="https://img.shields.io/github/v/release/Mostafijemon24/Xtreme-Download-Manager?style=flat-square&color=2563eb" /></a>
  <a href="https://github.com/Mostafijemon24/Xtreme-Download-Manager/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/Mostafijemon24/Xtreme-Download-Manager/total?style=flat-square&color=0f766e" /></a>
  <img alt="Platforms" src="https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux%20%7C%20Android-1e293b?style=flat-square" />
  <img alt="License" src="https://img.shields.io/badge/license-MIT-22c55e?style=flat-square" />
</p>

---

**Free and open in this release** — no licence key, account, or trial. Original source is **MIT** (`LICENSE`). Android APKs also ship GPL-3.0 helper binaries — see `CREDITS.md`.

The `license-server/` folder is an **optional, dormant** backend kept for a possible future paid mode. It is not started by the app and is not required to build or use XDM 1.0.0.  
See also [`docs/INSTALL.md`](docs/INSTALL.md), [`docs/TEST-REPORT.md`](docs/TEST-REPORT.md), [`docs/RELEASE-NOTES.md`](docs/RELEASE-NOTES.md), [`docs/YOUTUBE-AND-MEDIA.md`](docs/YOUTUBE-AND-MEDIA.md), and [`docs/SOURCES-SURVEY.md`](docs/SOURCES-SURVEY.md).

## Download

| Platform | File | Notes |
|---|---|---|
| **macOS** (Apple Silicon + Intel) | [`XDM-1.0.0-macOS-universal.dmg`](https://github.com/Mostafijemon24/Xtreme-Download-Manager/releases/latest) | macOS 11+. Not notarized — right-click → Open the first time. |
| **Windows** 10/11 (x64) | [`XDM-1.0.0-Windows-x64-setup.exe`](https://github.com/Mostafijemon24/Xtreme-Download-Manager/releases/latest) | Registers browser integration at install. |
| **Linux** (amd64) | [`.deb`](https://github.com/Mostafijemon24/Xtreme-Download-Manager/releases/latest) · [`.rpm`](https://github.com/Mostafijemon24/Xtreme-Download-Manager/releases/latest) | Ubuntu 22.04+ / Fedora and similar. |
| **Android** (arm64) | [`XDM-1.0.0-Android-arm64.apk`](https://github.com/Mostafijemon24/Xtreme-Download-Manager/releases/latest) | Share → XDM. Sideload / allow unknown apps. |
| **Browser extension** (Chrome / Edge / Brave / …) | [`XDM-1.0.0-Extension-Chromium.zip`](https://github.com/Mostafijemon24/Xtreme-Download-Manager/releases/latest/download/XDM-1.0.0-Extension-Chromium.zip) | Unzip → browser Extensions → Developer mode → **Load unpacked** → choose the `xdm-chromium` folder. |
| **Browser extension** (Firefox) | [`XDM-1.0.0-Extension-Firefox.zip`](https://github.com/Mostafijemon24/Xtreme-Download-Manager/releases/latest/download/XDM-1.0.0-Extension-Firefox.zip) | Unzip → `about:debugging` → **Load Temporary Add-on…** → pick `manifest.json`. Permanent install needs Mozilla signing (`…-Firefox-AMO.zip`). |

Checksums: `SHA256SUMS.txt` on the [Releases](https://github.com/Mostafijemon24/Xtreme-Download-Manager/releases) page.

## What it does

| Area | Status |
|---|---|
| Multi-connection segmented downloads, pause / resume, retries, crash recovery | ✅ |
| Link analysis (direct files, HLS, DASH, HTML5/OG, Archive.org, Wikimedia) | ✅ |
| Video & music sites through **yt-dlp** (YouTube and 350+ sources verified — see survey) | ✅ |
| FFmpeg conversion & merge (MP4, MKV, WebM, MP3, …) | ✅ |
| Magnet / torrents (download + optional seeding) | ✅ |
| Wi-Fi / mobile / hybrid networking modes | ✅ |
| Queues & scheduler | ✅ |
| Browser extension (Chrome, Edge, Brave, Chromium, Vivaldi, Opera, Firefox) — **connects by itself** | ✅ desktop |
| Android Share → XDM, bundled Python / FFmpeg / yt-dlp | ✅ |

**Stack:** Tauri 2 · Rust · React + TypeScript · FFmpeg · yt-dlp · WebExtensions

## Browser connection (desktop)

Install XDM, then add the extension once in each browser. Nothing else to set up: XDM registers itself and the extension finds it automatically. A browser can also start XDM in the background (Settings → Browser Integration).

On Android there are no browser extensions — use **Share → XDM**.

## Build from source

```bash
npm install && npm run build && node extension/build.mjs
cargo build                 # debug
npx tauri build            # desktop installers

# Linux packages from a Mac (Docker):
bash scripts/linux-docker-build.sh amd64

# Windows installer from a Mac:
# brew install mingw-w64 makensis && rustup target add x86_64-pc-windows-gnu
CARGO_TARGET_DIR=target/windows npx tauri build --target x86_64-pc-windows-gnu --bundles nsis

# Android (needs JDK 17, Android SDK/NDK):
bash scripts/android-bundle-tools.sh
npx tauri android build --target aarch64
```

Tests: `cargo test --workspace` · UI self-test: `xdm --self-test out.json`

## Honest limits

- Safari extension, Apple notarization, and Windows code signing need developer certificates.
- Firefox add-on needs Mozilla signing for a permanent install.
- DRM services (Netflix, Spotify, …) are refused on purpose.
- Android APK in this release is debug-signed for sideloading; use a release keystore for store builds.
- Full survey caveats: [`docs/SOURCES-SURVEY.md`](docs/SOURCES-SURVEY.md).

## Licence & credits

Original XDM code and UI: [MIT](LICENSE). Third-party tools (yt-dlp, FFmpeg, Android Python/FFmpeg packages) keep their own licences — see [`CREDITS.md`](CREDITS.md).

---

<p align="center">Made by <a href="https://github.com/Mostafijemon24">Mostafijemon24</a></p>

---

<div align="center">

### Author

**Md Mostafijur Rahman (Mostafij Emon)**<br>
Lead Website Designer &amp; full-stack developer · Dhaka, Bangladesh

[![Portfolio](https://img.shields.io/badge/Portfolio-mostafijemon.com-0D152C?style=flat-square)](https://mostafijemon.com)
[![GitHub](https://img.shields.io/badge/GitHub-Mostafijemon24-181717?style=flat-square&logo=github)](https://github.com/Mostafijemon24)
[![Email](https://img.shields.io/badge/Email-hello%40mostafijemon.com-EA4335?style=flat-square&logo=gmail&logoColor=white)](mailto:hello@mostafijemon.com)

If this project is useful to you, please give it a ⭐. It helps other people find it.

</div>
