# Architecture

```
app/
  src/            Rust core (Tauri 2 app + native messaging host in one binary)
    engine.rs     probe, segmented transfer, dynamic splitting, retries, verification
    core.rs       state, start/pause/delete, progress tick, crash recovery
    analysis.rs   link analysis engine + provider adapters
    media.rs      FFmpeg/FFprobe: plan copy vs transcode, merge, verify
    ytdlp.rs      yt-dlp engine: verified install, analysis, playlists, download, cookies
    torrent.rs    bencode, .torrent, info hash, magnet URI
    net.rs        interfaces, bound clients, speeds, latency, failover
    queue.rs      queues, dispatch, scheduler
    license.rs    device key (Keychain), entitlements, activate/transfer/validate
    ipc.rs        loopback IPC (token file 0600) + native host process
    browser.rs    browser detection, native host manifests, extension helpers
    db.rs         SQLite (WAL, quick_check, transactions)
    testserver.rs / selftest.rs   local fixtures for tests, --self-test, --screenshot
  ui/             React + TypeScript interface (design tokens in styles.css)
  extension/      WebExtension (Chromium + Firefox builds, Safari source)
  license-server/ independent licence server + admin dashboard (deployable separately)
  installers/     macOS entitlements, Windows NSIS hooks, Flatpak manifest
  .github/workflows/release.yml   macOS (arm64 + x64), Windows, Linux, Flatpak builds
```

**Browser → app path.** extension → `connectNative("com.xdmmanager.host")` → the browser starts `xdm` as the host (it recognises the `chrome-extension://…` or Firefox manifest arguments) → the host reads `ipc.json` (port + random token, owner-only) → POST `http://127.0.0.1:<port>/native` → the app. No secret is ever in the extension. If the app isn't running, the host starts it and retries.

**Licensing.** The app holds an Ed25519 device key in the OS keychain and signs every request (timestamp + nonce + body hash). The server answers with an entitlement signed by its own key; the public key is compiled into the app (`config/license.json`). Entitlements last 3 days, then must be renewed. A transfer revokes the old device atomically, and that device learns about it at its next check.

**Data safety.** Downloads write to `.<name>.dpart` with positional writes, then are checked (size, signature, SHA-256, FFprobe for media) and renamed into place. Names are sanitised and paths checked against traversal. Downloaded files are never opened or run by the app.
