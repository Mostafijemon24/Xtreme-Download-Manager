# XDM — the numbers that shape how it behaves

## Where the original's values come from
The target file is IDM's installer, not the download manager itself. Its code was decompiled:
- **sub_4018f0** is the installer's main routine. It allows one running copy (mutex), then checks free space by calling **sub_401000** with **0x9c4000 = 10,240,000 bytes** (at 0x401a83).
- **sub_402000** (run on the thread at 0x402400) finds the payload. The payload ends with the marker `!--END FILE--!`, and each file in it has a 32-byte header (unpacked size, packed size, file times) followed by a zlib stream.
- **sub_404910** decodes each stream with zlib 1.1.4 (`inflateInit_("1.1.4", sizeof(z_stream)=0x38)`, then `inflate(Z_FINISH)`). This is compression, not encryption.
- **sub_4016b0** then starts the extracted setup with `-rmsetup`.

The payload was unpacked into `checks/idm-payload` (188 files, sizes verified). Entry 5 is **IDMan.exe** (sha256 8c7dd064…), and that file was decompiled for the engine values below. Rows marked "IDMan.exe" come from its code. Rows marked *XDM* were looked for in the code and not found, so they are XDM's own choices.

| Original rule | Where in IDMan.exe | XDM |
|---|---|---|
| Default connections per download = **8** (stored when the registry value `MaxConnectionsNumber` is missing) | RegQueryValueExA at 0x5006ad → `mov [esi],8` at 0x5006b7; DWORD write at 0x4ffd7c | `engine::DEFAULT_CONNECTIONS = 8` |
| Per-server connection limits | registry key `Software\DownloadManager\MCN\<server>` (0x731d24), dialog class `CMaxConnNumbers` | `Settings::server_limits` + `Core::connections_for` (subdomains included), editor under Settings → Connections |
| A connection with **no data for 30 s** is restarted ("Connection restarted because of timeout") | sub_569900 = now − last-data time (field +0x440), in seconds; sub_5935b0 compares it with 0x1e at 0x593c03 and 0x593fe7 | `engine::STALL_TIMEOUT_SECS = 30`, a watchdog on every connection's stream (segments and single stream) plus the client read timeout; tested by `stalled_connection_is_restarted_after_30s` |
| The same timeout is **300 s** when download field +0x14c == 2, otherwise 30 s | 0x5951d5–0x5951f6 (`(x==2) ? 0x12c : 0x1e`, done without a branch) | not copied: what mode 2 means is unknown (see unknowns) |
| Free disk space reserve **10,240,000 bytes** | installer sub_401000(0x9c4000) | `engine::DISK_SPACE_RESERVE = 0x9c4000` on top of the bytes still needed |
| One licence (serial) per computer; a serial used elsewhere is refused | message 0x721730 (shown from sub_4edcb0) | the licence server's one-active-device rule |
| Dial-up redial: attempts 0 = forever, 30 s between tries | sub_438860 (`mAttempts`, `mRedialTime` default 0x1e) | not applicable (no dial-up) |

## Download engine (`src/engine.rs`, `src/model.rs`)
| Value | Setting | Source |
|---|---|---|
| Connections per download | 8 (1–32) | IDMan.exe 0x5006b7 (default 8); range 1–32 is XDM's |
| Downloads at the same time | 3 (1–20) | `Settings::default` — XDM |
| Smallest split segment | 256 KiB | `engine::MIN_SPLIT` — XDM (looked for in IDMan.exe, not found) |
| Minimum size for multi-part | 1 MiB | `engine::MIN_SEGMENTED_SIZE` |
| Dynamic splitting | the largest running segment is halved when a connection is free and its remainder ≥ 2 × 256 KiB | `engine::claim_segment` |
| Retries per connection | 8 (0–50) | `Settings::max_retries` — XDM (IDM's per-file retry setting exists in its dialog, 0x8245ae, but its default wasn't found in code) |
| Retry back-off | 0.5 s × 2^n, capped at 30 s | `segment_worker`, `single_stream` |
| Connection stagger | 40 ms between new connections | `Core::transfer` |
| Connect timeout | 15 s | `net::build_client` — XDM |
| No-data timeout → restart connection | 30 s | IDMan.exe 0x593c03 / 0x593fe7 (`STALL_TIMEOUT_SECS`) |
| Redirect limit | 10 | `net::build_client` |
| Disk space reserve | needed bytes + 10,240,000 B | installer sub_401000(0x9c4000) (`DISK_SPACE_RESERVE`) |
| Progress refresh | 500 ms UI tick; saved to SQLite every 2 s | `lib.rs` tick loop |
| Speed smoothing | EMA 50/50 per download; 60/40 per interface | `Live::sample_speed`, `NetManager::sample` |
| Compression | refused (`Accept-Encoding: identity`) so byte ranges stay exact | `engine::apply_headers` |

## Network acceleration (`src/net.rs`)
| Value | Setting | Source |
|---|---|---|
| Modes | Wi-Fi only, Mobile only, Automatic (default route), Hybrid (all healthy Wi-Fi/Ethernet/mobile) | `NetManager::paths_for_mode` |
| Hybrid needs | ≥ 2 healthy interfaces, otherwise falls back to one with a message | `paths_for_mode` |
| Interface marked down | after 3 consecutive failures, for 30 s (failover) | `report_failure` |
| Latency probe | TCP connect to 1.1.1.1:443 bound to the interface, 3 s timeout, every 60 s | `tcp_probe` |
| Mobile data limit | 2048 MB per calendar month (editable) | `Settings::mobile_limit_mb`, `Core::mobile_limit_reached` |

## Media (`src/media.rs`, `src/analysis.rs`)
| Value | Setting | Source |
|---|---|---|
| H.264 encode | libx264 veryfast CRF 20, yuv420p (fallback VideoToolbox 6 Mb/s, then MPEG-4 q3) | `media::plan` |
| AAC / MP3 / Opus / Vorbis | 192 kb/s / LAME q2 / 128 kb/s / q5 | `media::plan` |
| WebM | VP9 CRF 32, realtime, cpu-used 8 | `media::plan` |
| Output must be ≥ 90 % of source duration (sources > 5 s) | else discarded | `Core::run_media` |
| FFprobe timeout | 40 s | `run_probe` |
| Page scan limit | 5 MiB HTML, 8 candidate media addresses | `adapter_html`, `page_candidates` |

## Magnet links (`src/torrent.rs`)
| Value | Setting | Source |
|---|---|---|
| Piece length | power of two, 16 KiB–16 MiB, ≈ ≤ 1500 pieces | `piece_length_for` |
| Format | BitTorrent v1 single-file, SHA-1 info hash, `magnet:?xt=urn:btih:…&dn=…&xl=…[&tr=…]` | `build_torrent`, `magnet_uri` |

## Licensing (`license-server/`, `src/license.rs`)
| Value | Setting | Source |
|---|---|---|
| Active devices per licence | 1 (database-enforced) | licence server partial unique index |
| Entitlement lifetime | 3 days, never beyond licence expiry | `ServerConfig::new` |
| Background revalidation | at start, then every 6 h | `lib.rs` (k % 360 of 60 s ticks) |
| Clock rollback tolerance | 1 h | `LicenseManager::check` |
| Request replay window | ±300 s, nonces kept 10 min | licence server |
| Rate limit | 60 requests/min per IP | `ServerConfig::new` |
| Trial | 14 days, one per device | licence server |
| Customer transfers | at most 10 per 30 days | licence server |

## Browser integration (`src/ipc.rs`, `src/browser.rs`, `extension/`)
| Value | Setting | Source |
|---|---|---|
| "Connected" window | extension message within the last 75 s (it pings every 25 s) | `CONNECTED_WINDOW_SECS` |
| Capture threshold | ≥ 1024 KB or listed file type | `Settings::intercept_min_size_kb` |
| Native host waits for app launch | up to 12 s | `run_native_host` |

## Controls
Toolbar: Add URL, Paste Link, Start All, Pause All, Search, network chip, licence chip, Settings. Rows: click to select, double-click a finished file to show it in its folder (never runs it), right-click or ⋯ for actions. Esc closes dialogs; Enter submits the URL and licence fields.
