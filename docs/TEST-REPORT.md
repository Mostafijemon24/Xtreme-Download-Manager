# XDM 1.0.0 — test report

**Latest round (source survey, automatic browser connection, Windows and Linux packages):**
- **Source survey.** All 1751 sources of yt-dlp 2026.11.23 were listed; the 1631 that have a reference link were read through XDM's own analysis, and for each one the engine could read, a real sample was fetched. 358 downloaded, 199 lists read, 27 listed but the sample fetch failed, 74 read by XDM's own reader, 5 plain files, 968 not readable from this computer, 120 without a reference link. Every source and its reason: `docs/SOURCES-SURVEY.md`, `docs/sources-survey.json`. One run, from one network in one country, without sign-in.
- **Automated tests: 75 pass** on macOS (`cargo test --workspace`: 37 unit, 10 end-to-end, 28 licence server) and the same tests pass on Linux x86_64 (Ubuntu 22.04 container).
- **Self-test: 20 of 20** on macOS (debug build and the universal bundle, `docs/selftest-macos-bundle.json`) and on Linux x86_64 in a real WebKitGTK window under Xvfb (`docs/selftest-linux.json`). New step `browser_connection`.
- **Browser connection in a real browser** (`scripts/extension-connect-test.mjs`, the extension loaded into the browser, a separate empty home folder): **8 of 8** on macOS with Chrome for Testing (`docs/extension-connect-macos.json`) and on Linux x86_64 with Chromium (`docs/extension-connect-linux.json`). Checks: waits before XDM was ever opened; XDM registers itself; connects by itself (about 1 s); notices XDM closing; reconnects by itself (about 5 s); a page sent from the browser is answered; a browser that starts first opens XDM in the background; with that switched off XDM stays closed.
  - One macOS run gave 6 of 8 while a Linux release build was running on the same machine (the extension did not connect within 40 s, then connected late). Five later runs, one of them with every processor core kept busy, gave 8 of 8. The cause of that one run was not found.
- **Linux package:** the `.deb` was installed in the container; the four system-wide browser registrations are in place and the installed `/usr/bin/xdm` answers a browser greeting. Not tried on a real Linux desktop.
- **Windows:** `cargo check` and the NSIS installer build succeed with the mingw toolchain on the Mac. The installer was **not run**; nothing was tested on Windows.
- Live internet tests: `wikimedia_commons_video_and_audio` and `youtube_link_without_engine_is_recognised_not_faked` pass. `internet_archive_mp4_and_mp3` failed once while archive.org's own metadata API was timing out (checked with curl) and passed when run again.
- NOT TESTED: Chrome, Edge, Brave, Opera, Vivaldi and Firefox themselves; the browser starting the installed macOS bundle (only the plain program was started this way); sign-in cookies; Windows at run time; Linux arm64; Intel Macs; Android (not started).

**Earlier round (yt-dlp engine for video and music sites):** see `docs/YOUTUBE-AND-MEDIA.md`.
- Automated tests: **70 pass** (`cargo test --workspace`: 32 unit, 10 end-to-end, 28 licence server), including 8 unit tests for the engine and the end-to-end `ytdlp_engine_pipeline`, which uses a stand-in for yt-dlp.
- Live internet test `ytdlp_engine_installs_and_downloads_from_youtube` **passes** on macOS (Apple silicon, yt-dlp 2026.11.23, Node.js runtime): real install with checksum match, 26 formats listed, MP4 with pause/resume, MP3, VP9 + Opus join, delete with no leftovers, channel list, one playlist item.
- The other live tests pass (`wikimedia_commons_video_and_audio`, `internet_archive_mp4_and_mp3`, `youtube_link_without_engine_is_recognised_not_faked`). The Internet Archive test failed once at the analysis step when all four ran at the same time and passed when run alone; that run found 2 of the 3 versions listed below.
- Self-test of the newly built universal bundle (`target/universal-apple-darwin/release/bundle/macos/XDM.app`): **19 of 19** steps (`docs/selftest-macos-bundle.json`), including the new `ytdlp_engine` step that drives the window (stand-in engine).
- The new screens were also looked at in a browser with sample data (light and dark). They were **not** inspected in the real app window, and the copy in `/Applications` was not replaced or run.
- NOT TESTED: sites other than YouTube, sign-in cookies, a chosen network for yt-dlp downloads, Windows, Linux, Intel Macs.

**Earlier round (YouTube screenshot):** see `docs/YOUTUBE-AND-MEDIA.md`. The YouTube refusal is deliberate and now shows official details and alternatives. Permitted online sources were tested end to end (Wikimedia Commons WebM + M4A, Internet Archive MP4 + MP3, verified with FFprobe). A real BitTorrent engine was added (magnet → download from a live peer, SHA-256 match). The installed universal build passes **18 of 18** self-test steps (`docs/selftest-macos-installed.json`). Automated tests: 61 pass, plus 3 live internet tests (`cargo test --test live -- --ignored`).

Status words: **PASS** = tested successfully on that real system · **FAIL** = tested and failed · **NOT TESTED** = no real test was done · **BLOCKED** = testing needs a system or account that wasn't available.

## The MacBook crash (screenshot: "XDM quit unexpectedly", then named DownloadPro)

- **What was wrong.** The six crash reports from 04:39–04:44 (`~/Library/Logs/DiagnosticReports/downloadpro-*.ips`) all show `SIGABRT` raised inside macOS's "app launched" event. That is how Tauri ends the app when its setup step fails. Setup opens the download database, and the folder it used (`~/Library/Application Support/DownloadPro`) was shared with an older app of the same name (its `Inbox`/`Logs` folders date from 02:30). That app's `downloads` table has a different layout, so creating the new index failed, setup returned an error, and macOS showed "quit unexpectedly".
- **Fix.**
  1. XDM has its own data folder (`~/Library/Application Support/XDM`), so the clash can't happen again. The old list is copied once (never moved) and converted.
  2. A database that can't be read no longer stops the app: it is set aside as `xdm.sqlite.unreadable-<time>`, a new one is created, and a notice is shown.
  3. Every crash is now written to `~/Library/Logs/XDM/xdm.log` with a backtrace.
  4. The bundle is now properly ad-hoc signed (`codesign --verify --deep --strict` passes).
- **Tests.** `startup::tests::conflicting_old_table_layout_is_handled` and `unreadable_database_does_not_stop_startup` reproduce both conditions. The installed app was opened with `open` (as Finder does) against the person's real old database: it imported it, didn't crash and relaunched fine. No new crash reports were created.

## Platform matrix

| Requirement | macOS | Windows | Linux |
|---|---|---|---|
| Build succeeds | PASS (universal arm64 + x86_64) | PASS as a cross-build from macOS (x86_64, mingw) | PASS in an Ubuntu 22.04 container (x86_64) |
| Installer/package created | PASS (`XDM_1.0.0_universal.dmg`, `XDM.app`) | PASS for NSIS (`XDM_1.0.0_x64-setup.exe`, unsigned); MSI NOT TESTED (needs Windows) | PASS for `.deb` and `.rpm`; AppImage FAIL (linuxdeploy does not run in the container) |
| Installation succeeds | PASS (copied from the DMG) | NOT TESTED | PASS for the `.deb` in the container; `.rpm` NOT TESTED |
| Application launches | PASS (Apple Silicon); Intel NOT TESTED | NOT TESTED | PASS in the container (Xvfb); real desktop NOT TESTED |
| Main UI works | PASS (self-test drives the UI) | NOT TESTED | PASS (self-test 20 of 20 in the container) |
| Real file download | PASS | NOT TESTED | PASS (local test servers in the container) |
| Pause/resume | PASS | NOT TESTED | PASS (container) |
| Video validation | PASS (FFmpeg/FFprobe from Homebrew) | NOT TESTED | PASS (FFmpeg from Ubuntu, container) |
| Browser integration | PASS in Chrome for Testing (8 of 8 connection checks); other browsers NOT TESTED | NOT TESTED | PASS in Chromium in the container (8 of 8); other browsers NOT TESTED |
| Video detection (detected media → download) | PASS (app side, via the extension's message) | NOT TESTED | NOT TESTED |
| Audio-only download | PASS (MP3, M4A from real sources) | NOT TESTED | NOT TESTED |
| WebM / MP4 validation | PASS (FFprobe: VP9/Opus WebM, H.264/AAC MP4) | NOT TESTED | NOT TESTED |
| Video and music sites (yt-dlp engine) | PASS for the sources listed as downloaded in `docs/SOURCES-SURVEY.md` | NOT TESTED | NOT TESTED with the real engine (stand-in engine PASS) |
| Torrents / magnet | PASS (local peer round trip; magnet analysis; seeding of own files) | NOT TESTED | NOT TESTED |
| Licence-free operation | PASS | NOT TESTED | NOT TESTED |
| Full feature access | PASS | NOT TESTED | NOT TESTED |
| Gatekeeper (downloaded copy) | BLOCKED: notarization needs an Apple Developer ID | — | — |

The Windows installer is a cross-build and was never run. The Linux results come from an Ubuntu 22.04 container on this Mac, not a real desktop. `.github/workflows/release.yml` builds both on GitHub's Windows and Ubuntu runners (also the MSI and AppImage); those would be CI results, not real-device verification.

### macOS details
- System: macOS 27.2.1 (build 26B131), Apple Silicon (arm64).
- App: XDM 1.0.0, bundle id `com.xdmmanager.xdm`, universal binary (`lipo -archs`: x86_64 arm64), ad-hoc signed, minimum macOS 11.
- Installed self-test (`XDM.app/Contents/MacOS/xdm --self-test`): **15 of 15 passed** (`docs/selftest-macos-installed.json`). Steps:
  - interface: nine sections, toolbar and status bar; navigating every section
  - downloads: 24 MB multi-part download (SHA-256 match), toolbar Pause/Resume, recovery after three dropped connections
  - link analysis: a web page posing as .mp4 refused, YouTube refused with a reason
  - media: page video → real MP3, HLS → MP4 with merged audio
  - magnet link
  - network detection
  - licence: licence-free mode, trial inactive, **0 licence-server requests**
- Automated tests (`cargo test --workspace`): 59 passed, including the 30-second stalled-connection restart, crash recovery, multi-path accounting, per-server limits, and the dormant licence module run with licensing switched on in a temporary folder.
- Known issues:
  - The build isn't notarized, so a copy downloaded from the internet needs right-click → Open the first time.
  - The Intel slice was built but not run on an Intel Mac.
  - FFmpeg isn't bundled: video conversion uses an installed FFmpeg.
- Logs: `~/Library/Logs/XDM/xdm.log`.

## How to test the remaining platforms
1. **Windows 10/11:** run `XDM_1.0.0_x64-setup.exe`. Open XDM, add a large file link, pause and resume, then convert a video. Add the extension in Chrome or Edge; its window should say Connected without any other step. Finally, uninstall from Settings → Apps.
2. **Linux (Ubuntu 22.04+):**
   - Install with `sudo apt install ./XDM_1.0.0_amd64.deb` (or run the AppImage), then repeat the Windows steps.
   - Remove with `sudo apt remove xdm`.
3. Send back each result (PASS/FAIL) and `xdm.log`, which is under `%APPDATA%\XDM\logs` on Windows and `~/.local/share/XDM/logs` on Linux.
