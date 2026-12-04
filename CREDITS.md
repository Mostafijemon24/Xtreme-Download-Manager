# Credits

## Original program's files

None. All code, UI, name and icons for XDM were written for this project. No file, code, text, icon or artwork from any third-party download manager is used.

## Made for this project

- App and extension icon (`icons/source-icon.png` and generated sizes): drawn procedurally by a script written for this project (no AI image service was available).
- All code, styles and copy: written for this project.

No assets were generated with fal.ai.

## Third-party software (used under their licences)

- Tauri 2, tauri plugins (MIT/Apache-2.0)
- Rust crates: tokio, reqwest, rustls, axum, rusqlite (bundled SQLite, public domain), ed25519-dalek, sha1/sha2, infer, roxmltree, keyring, if-addrs, socket2, chrono and others listed in `Cargo.lock` (MIT/Apache-2.0/BSD)
- librqbit (Apache-2.0): BitTorrent engine
- React, lucide-react icons (ISC), Vite, TypeScript (MIT/Apache-2.0)
- yt-dlp (The Unlicense) — on desktop **not bundled**; the official release is downloaded on the person's request from `github.com/yt-dlp/yt-dlp`, checked against its published SHA-256 list and run as a separate program. On Android the official program is packed inside the APK and unpacked on first launch.
- OmniGet (GPL-3.0) was looked at as a reference for which download features to offer. None of its code, text or artwork is used.
- FFmpeg/FFprobe — on desktop **not bundled**; used from the system install. When bundling for distribution, ship an LGPL build and follow FFmpeg's licence terms.

## Android video tools

- On Android, Python 3.12, QuickJS, FFmpeg and FFprobe are bundled from [youtubedl-android](https://github.com/yausername/youtubedl-android) (GPL-3.0), via the Maven packages published by junkfood02. Those bundled components are GPL-3.0; the original XDM code remains under the MIT licence in `LICENSE`. Distributing the Android APK therefore means complying with GPL-3.0 for the bundled parts (including offering corresponding source for those components).

## Licence server

The `license-server/` crate is an optional, dormant backend. This release of the desktop and Android apps runs with licensing switched off (no key, account or trial). The server is kept in-tree so licensing can be turned on later without rewriting the protocol; it is not required to build or use XDM 1.0.0.
