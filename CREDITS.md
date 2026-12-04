# Credits

## Original program's files

None. The target (`/Users/mostafijemon/Downloads/idman643build20.exe`, IDM 6.43 build 20) turned out to be only the installer stub; it was inspected (strings and resources) but no file, code, text, icon or artwork from it is used in XDM. The name, interface and icon are original.

## Made for this project

- App and extension icon (`icons/source-icon.png` and generated sizes): drawn procedurally by a script written for this project (no AI image service was available).
- All code, styles and copy: written for this project.

No assets were generated with fal.ai.

## Third-party software (used under their licences)

- Tauri 2, tauri plugins (MIT/Apache-2.0)
- Rust crates: tokio, reqwest, rustls, axum, rusqlite (bundled SQLite, public domain), ed25519-dalek, sha1/sha2, infer, roxmltree, keyring, if-addrs, socket2, chrono and others listed in `Cargo.lock` (MIT/Apache-2.0/BSD)
- librqbit (Apache-2.0): BitTorrent engine
- React, lucide-react icons (ISC), Vite, TypeScript (MIT/Apache-2.0)
- yt-dlp (The Unlicense) — **not bundled**; the official release is downloaded on the person's request from `github.com/yt-dlp/yt-dlp`, checked against its published SHA-256 list and run as a separate program.
- OmniGet (GPL-3.0) was looked at as a reference for which download features to offer. None of its code, text or artwork is used.
- FFmpeg/FFprobe — **not bundled**; used from the system install. When bundling for distribution, ship an LGPL build and follow FFmpeg's licence terms.

## Android video tools
- On Android, Python 3.12, QuickJS, FFmpeg and FFprobe are bundled from [youtubedl-android](https://github.com/yausername/youtubedl-android) (GPL-3.0), via the Maven packages published by junkfood02. The Android app therefore ships under GPL-3.0 terms for those components; the rest of XDM remains original code.
- yt-dlp itself is the official Unlicense release, copied into the APK and unpacked on first launch.
