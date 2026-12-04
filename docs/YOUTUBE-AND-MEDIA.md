# YouTube and online media in XDM

## Video and music sites: the yt-dlp engine

**What changed and why.** Earlier versions refused YouTube, Vimeo and similar sites on purpose and only showed the video's details. At the owner's request XDM now reads those sites with **yt-dlp**, the free, open-source program that OmniGet and most other download managers use for the same job. OmniGet's feature list was the reference for what to support; none of its code is used (it is GPL-3.0, XDM's code is original).

**How it works.**
- yt-dlp is **not bundled**. Settings → Video & audio (or the Install button shown when a link needs it) downloads the official release from `github.com/yt-dlp/yt-dlp`, checks it against the release's published `SHA2-256SUMS`, and keeps it in XDM's data folder (`tools/yt-dlp`). A copy already on the computer, or one you choose, can be used instead.
- For a link to a known site (YouTube, Vimeo, TikTok, Instagram, Facebook, X, Twitch, Dailymotion, SoundCloud, Reddit, Bilibili and others), and for any page where XDM's own adapters find nothing, XDM asks yt-dlp to describe the link and lists **only the formats that really exist**: one row per resolution, frame rate and codec, plus sound-only tracks.
- The download is run by yt-dlp (progress, speed, pause/resume, speed limit and network choice come from XDM). XDM's existing FFmpeg step then makes the container you chose, FFprobe checks the result, and the SHA-256 is recorded.
- **Playlists and channels** are listed (up to 500 items); you tick the items and choose one quality and format for all of them. Each becomes its own download in a folder named after the list.
- **Sign-in.** Links sent by the browser extension carry that site's cookies (written to a private temporary file, never put on a command line, deleted after the run). Otherwise you can let yt-dlp read a chosen browser's cookies (off by default).
- YouTube needs a JavaScript runtime (Deno, Node.js or Bun) for all of its formats; Settings shows whether one was found.

**What stays refused.**
- **DRM.** Netflix, Prime Video, Disney+, Hulu, Max, Spotify, Apple TV/Music, Peacock, Paramount+ and Crunchyroll are refused by name, and any format yt-dlp marks as DRM-protected is dropped. XDM doesn't bypass copy protection.
- **Live streams** that are still running.

**Your responsibility.** Many sites' terms only allow downloading through their own features. Download only media that is yours, that is freely licensed, or that you otherwise have the right to save.

**Verified live** (`tests/live.rs`, `ytdlp_engine_installs_and_downloads_from_youtube`, run on macOS/Apple silicon with yt-dlp 2026.11.23 and Node.js as the JavaScript runtime), using Big Buck Bunny on YouTube (Blender Foundation, CC BY 3.0):
- yt-dlp was installed from the official release and its checksum matched;
- 26 real options were listed (144p–2160p in H.264, VP9 and AV1, plus AAC and Opus sound);
- 360p H.264 + AAC saved as MP4 with a pause and resume part-way (634.6 s, FFprobe OK, SHA-256 recorded);
- sound only converted to real MP3;
- 144p VP9 + Opus (separate tracks) joined into WebM without re-encoding;
- a running download deleted: yt-dlp stopped and no partial files were left;
- the Blender channel's uploads listed (cut at 500), and one item downloaded with "up to 360p, MP4" into a folder named after the list.

**Tested without the internet** with a stand-in for yt-dlp: `tests/integration.rs` (`ytdlp_engine_pipeline`) and the self-test step `ytdlp_engine`, which drives the real window (video link → MP4, playlist → one ticked item → MP3, Settings card).

**All sources checked** (`docs/SOURCES-SURVEY.md`): the 1631 yt-dlp sources that have a reference link were read through XDM on macOS. 358 downloaded a real sample, 199 lists were read, and 968 could not be read from this computer (link gone, sign-in needed, region, site blocks tools, extractor out of date). The result and reason for each source are in `docs/sources-survey.json`. Two things were fixed from that check: list items that only have a site-internal address (for example `audius:…`) are now downloaded, and addresses that answer with script, JSON, XML or plain text are offered to the engine before being treated as a plain file.

**Not tested:** sign-in cookies (from the extension or from a browser); binding a yt-dlp download to a chosen network (Wi-Fi only / Mobile only); the Windows and Linux builds of yt-dlp; installing on Intel Macs.

**Not included (OmniGet has these):** course platforms (Hotmart, Udemy and similar plugins), image galleries (gallery-dl), Telegram, P2P file transfer, subtitles, SponsorBlock and chapter options, recording live streams, followed channels, proxy settings.

## What does download (permitted sources, tested end to end with real files)
| Source | How XDM gets it | Live result (`docs/live-test-results.txt`) |
|---|---|---|
| Wikimedia Commons (Big Buck Bunny, CC BY 3.0) | Official MediaWiki API: all versions with stated codecs and sizes | 5 real versions found (2250p VP8, 1080p/480p/240p VP9, 360p MPEG-4). 240p WebM downloaded and kept as VP9 + Opus (634.6 s, FFprobe OK). Audio-only made into AAC M4A (634.2 s, no video) |
| Internet Archive ("Popeye for President", public domain) | Official metadata API | 3 real versions found (MPEG-2 480p, Theora 300p, H.264 240p). MP4 downloaded: H.264 + AAC, 370.3 s, SHA-256 recorded. Audio-only made into real MP3 (370.2 s) |
| Any page that publishes its media openly (HTML5 video/audio, Open Graph, schema.org) | Page scan + header and signature checks | Tested locally (self-test): page video → MP3, and a browser detection → MP4 |
| HLS (.m3u8) and DASH (.mpd) without DRM | Playlist/manifest parsing + FFmpeg | HLS tested locally: 2 real quality levels, merged video + audio as MP4 |
| Direct files of any type | Headers + file signature (never the URL extension alone) | 24 MB multi-part download, flaky-server recovery, pause/resume (self-test) |

## Browser detection
The extension sees HTML5 media elements, Open Graph tags, links to media and network responses with media content types, including addresses without a file extension. It now reports each new find to XDM (setting "Show detected media in XDM"). XDM lists it under **Tools → Detected Media**, with a notice, or opens the download window if you choose that in Settings → Browser Integration. Nothing downloads without your click. Media using DRM (Encrypted Media Extensions) is marked **Protected**. Magnet links you click (setting "Capture magnet links") go to XDM's torrent engine unchanged.

Tested: the desktop side, using the same message the extension sends (self-test step `browser_detection`: detection → Detected Media → one click → verified MP4). The extension's connection to XDM is tested in a real browser (Chrome for Testing on macOS, Chromium on Linux; `scripts/extension-connect-test.mjs`). Detection on real sites inside the browser hasn't been tested.
