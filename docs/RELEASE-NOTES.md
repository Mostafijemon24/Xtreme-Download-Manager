# XDM 1.0.0 (XDM Manager — Extreme Download Manager)

## This round: sources checked, browsers connect by themselves, Windows and Linux packages
- **Every yt-dlp source checked.** 1631 sources were read through XDM and a sample was fetched where possible. The result for each is in `docs/SOURCES-SURVEY.md`.
- **Fixed from that check.**
  - Lists whose items have a site-internal address (Audius, CBC and others) are now read and downloaded.
  - Player and API addresses that answer with script or JSON are offered to the engine first, instead of as a plain file.
  - An empty list now says so.
- **Browsers connect by themselves.**
  - XDM registers with Chrome, Edge, Brave, Chromium, Vivaldi, Opera and Firefox when it is installed or opened, and checks the registration every two minutes, so a browser installed later is covered too.
  - The extension keeps trying quietly, connects as soon as XDM is there, and reconnects after XDM is closed and reopened.
  - A browser can start XDM in the background. Settings → Browser Integration → "Start XDM when a browser needs it" turns this off.
  - On Windows the installer registers every browser; on Linux the `.deb`/`.rpm` install system-wide registrations.
- **Packages.** macOS universal `.dmg`; Windows `XDM_1.0.0_x64-setup.exe` (cross-built, unsigned, not yet run on Windows); Linux x86_64 `.deb` and `.rpm` (built and tested in an Ubuntu 22.04 container).

## Earlier round: video and music sites
- **yt-dlp engine.** Links to YouTube, Vimeo, TikTok, Instagram, Facebook, X, Twitch, SoundCloud and many other sites are now read with yt-dlp. XDM installs the official release on request (checked against its SHA-256 list) from Settings → Video & audio or straight from the Add URL window.
- **Real quality list.** Every resolution, frame rate and codec the site offers, plus sound-only tracks; the file is finished with FFmpeg and checked with FFprobe as before.
- **Playlists and channels.** Tick the items, choose one quality and format, and each item becomes its own download in a folder named after the list.
- **Sign-in.** Cookies from the browser extension, or from a browser you choose in Settings.
- **Still refused:** DRM-protected services (Netflix, Spotify and similar) and running live streams.
- See `docs/YOUTUBE-AND-MEDIA.md` for what was tested and what isn't included.

## Earlier round
- **YouTube (screenshot).** The refusal is intentional, since YouTube's streams are protected. XDM now shows the video's real title, channel and thumbnail from YouTube's official oEmbed API, explains why it stops, and links to the official ways to get your media. See `docs/YOUTUBE-AND-MEDIA.md`.
- **Permitted sources tested live.**
  - The Wikimedia Commons adapter now reads every version's codecs and size from the official API, so it finds 5 versions instead of 1–2 and no longer gets throttled.
  - The Internet Archive adapter now resolves redirects before reading media, so it finds all 3 versions instead of 1.
  - Downloads from those servers use at most 2–4 connections, as they ask.
- **Torrents.** A real BitTorrent engine (librqbit):
  - magnet links and .torrent files, with progress, speeds, peers, pause/resume and remove;
  - "Share (seed)" for your own files, only when you press it;
  - a new **Torrents** section.
  - Magnet links are kept as they are, and normal links are never turned into magnet links.
- **Browser detection.**
  - The extension reports detected video, audio and files to XDM, which lists them in **Detected Media**. You can choose a notice, or opening the download window automatically.
  - Clicked magnet links are captured, and there's a new context-menu entry "Open magnet link in XDM".
- **Download confirmation.** Download Now, Add to Queue, Schedule and Cancel, with the source website and destination folder shown.
- **New sections.** Audio Downloads, Torrents, and Detected Media (under Tools).


- **New name.** The app, icon, installer, bundle id (`com.xdmmanager.xdm`), browser extension (`XDM Manager Integration`, native host `com.xdmmanager.host`), data folder and documents now use the XDM name.
- **Mac crash fixed.**
  - XDM now has its own data folder.
  - An older download list from another app is imported, not fatal.
  - A damaged database is set aside instead of stopping startup.
  - Crashes are logged to `~/Library/Logs/XDM/xdm.log`.
  - The app is properly ad-hoc signed and built as a universal Apple Silicon + Intel binary.
- **Free and open.** No licence key, account or trial. Licensing is dormant and can be switched on later (`docs/LICENSING.md`).
- **New layout.**
  - Navigation: All Downloads, Downloading, Completed, Video Downloads, Queued, Scheduled, Failed, Categories and Settings, plus Download History and Network Acceleration under Tools.
  - Toolbar: Add URL, Start, Pause, Resume, Delete, Queue and Settings.
  - Each row shows the source and the destination folder.
  - Finished files can be opened; programs ask for confirmation first.
  - The About section is in Settings → About & updates.
- **Unchanged.**
  - real segmented downloads with pause/resume/recovery and the 30 s stall restart
  - link analysis that never saves web pages as media
  - FFmpeg conversion and merging
  - magnet links for your own files
  - Wi-Fi/mobile modes
  - queues and scheduler
  - browser extension

**Known limitations:**
- Not notarized.
- The Windows installer has not been run on Windows; no MSI. Linux packages were tested in a container only; no AppImage, no arm64.
- No Android app.
- The Firefox add-on isn't signed by Mozilla yet.
- Safari extension not built (needs Xcode).
- Magnet links are created but not seeded by XDM.
- The bonding relay isn't included.
- FFmpeg isn't bundled.
