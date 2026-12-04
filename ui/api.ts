import { invoke } from "@tauri-apps/api/core";

export type Segment = { idx: number; start: number; end: number; pos: number; iface?: string | null };

export type Download = {
  id: number;
  url: string;
  final_url?: string | null;
  file_name: string;
  save_dir: string;
  category: string;
  mime?: string | null;
  size?: number | null;
  downloaded: number;
  status: string;
  error?: string | null;
  resumable: boolean;
  sha256?: string | null;
  created_at: number;
  completed_at?: number | null;
  queue_id?: number | null;
  kind: string;
  media?: any;
  connections: number;
  net_mode?: string | null;
  magnet?: string | null;
  torrent_path?: string | null;
  info_hash?: string | null;
  avg_speed: number;
  peak_speed: number;
  elapsed_ms: number;
  verification: string;
  stage?: string | null;
  stage_progress?: number | null;
  segments: Segment[];
  source?: string | null;
  note?: string | null;
  speed: number;
  eta_secs?: number | null;
  active_segments: number;
  networks: string[];
};

export type NetIface = {
  name: string;
  display: string;
  kind: "wifi" | "ethernet" | "mobile" | "other";
  ipv4: string[];
  is_default: boolean;
  latency_ms?: number | null;
  healthy: boolean;
  speed_bps: number;
  total_bytes: number;
};

export type License = {
  state: string;
  licensed: boolean;
  license_type?: string | null;
  key_hint?: string | null;
  device_name: string;
  device_id: string;
  license_expires_at?: number | null;
  token_expires_at?: number | null;
  last_validated?: number | null;
  message?: string | null;
  server_url: string;
  features: string[];
};

export type Schedule = { enabled: boolean; start?: string | null; stop?: string | null; days: number[]; repeat: string; once_date?: string | null };
export type Queue = { id: number; name: string; priority: number; max_concurrent: number; sequential: boolean; net_mode?: string | null; schedule: Schedule; running: boolean; last_started?: number | null };

export type Snapshot = {
  downloads: Download[];
  stats: { active: number; total_speed: number; downloaded_today: number; completed: number; failed: number };
  net: { interfaces: NetIface[]; aggregate_speed: number; mode: string; mobile_used: number; mobile_limit: number; hybrid_available: boolean };
  license: License;
  queues: Queue[];
  torrents: TorrentRow[];
  detections: Detection[];
};

export type TorrentRow = { id: number; name: string; info_hash: string; state: string; progress_bytes: number; total_bytes: number; uploaded_bytes: number; down_bps: number; up_bps: number; peers_live: number; peers_seen: number; error?: string | null; output_dir: string; source: string; seeding: boolean };
export type Detection = { url: string; kind: string; mime: string; label: string; size?: number | null; page_url: string; page_title: string; browser: string; protected: boolean; at: number };

export type Settings = {
  download_dir: string;
  organize_by_category: boolean;
  connections: number;
  max_active: number;
  max_retries: number;
  speed_limit_kbps: number;
  network_mode: string;
  mobile_limit_mb: number;
  theme: string;
  density: string;
  notifications: boolean;
  start_at_login: boolean;
  auto_resume: boolean;
  intercept_enabled: boolean;
  intercept_min_size_kb: number;
  intercept_extensions: string[];
  ffmpeg_path: string;
  auto_magnet: boolean;
  magnet_trackers: string[];
  verify_media: boolean;
  license_server_url: string;
  server_limits: { host: string; connections: number }[];
  prompt_on_detect: boolean;
  ytdlp_path: string;
  ytdlp_cookies_browser: string;
  browser_autostart: boolean;
};

export type OutputChoice = { ext: string; mode: string; description: string; available: boolean };
export type Variant = {
  id: string;
  label: string;
  kind: string;
  width?: number | null;
  height?: number | null;
  vcodec?: string | null;
  acodec?: string | null;
  bitrate?: number | null;
  size?: number | null;
  container?: string | null;
  separate_audio: boolean;
  video_outputs: OutputChoice[];
  audio_outputs: OutputChoice[];
};
export type Analysis = {
  id: string;
  input_url: string;
  final_url?: string | null;
  kind: "file" | "media" | "page" | "unsupported" | "error" | "torrent" | "playlist";
  torrent?: { source: string; name?: string | null; info_hash?: string | null } | null;
  provider?: { name: string; title?: string | null; author?: string | null; thumbnail?: string | null; official_options: [string, string][] } | null;
  steps: { name: string; ok: boolean; detail: string }[];
  message?: string | null;
  file?: { file_name: string; size?: number | null; mime?: string | null; category: string; resumable: boolean } | null;
  media?: { title?: string | null; thumbnail?: string | null; duration?: number | null; adapter: string; provider: string; variants: Variant[] } | null;
  page_title?: string | null;
  playlist?: Playlist | null;
  /// The yt-dlp engine could read this link, but it isn't installed.
  needs_ytdlp?: boolean;
};

export type PlaylistEntry = { index: number; title: string; url: string; duration?: number | null };
export type Playlist = { title?: string | null; uploader?: string | null; provider: string; truncated: boolean; entries: PlaylistEntry[] };
export type YtdlpStatus = { path?: string | null; version?: string | null; managed: boolean; can_install: boolean; installing: boolean; progress?: number | null; js_runtime?: string | null; cookie_browsers: string[] };

export type BrowserStatus = { id: string; name: string; installed: boolean; host_registered: boolean; connected: boolean; last_seen?: number | null; extension_version?: string | null; supported: boolean; note?: string | null };
export type TorrentInfo = { info_hash: string; magnet: string; piece_length: number; pieces: number; size: number; name: string; torrent_path: string };

export const api = {
  snapshot: () => invoke<Snapshot>("snapshot"),
  analyze: (req: { url: string; referrer?: string | null; cookies?: string | null; user_agent?: string | null }) => invoke<Analysis>("analyze", { req }),
  addDownload: (req: Record<string, unknown>) => invoke<number>("add_download", { req }),
  addMedia: (a: { analysisId: string; variantId: string; output: string; audioOnly: boolean; fileName?: string | null; saveDir?: string | null; queueId?: number | null; start: boolean }) => invoke<number>("add_media", a),
  addPlaylist: (a: { analysisId: string; indexes: number[]; quality: string; output: string; saveDir?: string | null; queueId?: number | null; start: boolean }) => invoke<number[]>("add_playlist", a),
  ytdlpStatus: () => invoke<YtdlpStatus>("ytdlp_status"),
  ytdlpInstall: () => invoke<YtdlpStatus>("ytdlp_install"),
  checkDuplicate: (url: string) => invoke<Download | null>("check_duplicate", { url }),
  start: (id: number) => invoke<void>("start_download", { id }),
  pause: (id: number) => invoke<void>("pause_download", { id }),
  remove: (id: number, deleteFile: boolean) => invoke<void>("delete_download", { id, deleteFile }),
  startAll: () => invoke<number>("start_all"),
  pauseAll: () => invoke<number>("pause_all"),
  setQueue: (id: number, queueId: number | null) => invoke<void>("set_download_queue", { id, queueId }),
  rename: (id: number, newName: string) => invoke<string>("rename_download", { id, newName }),
  detail: (id: number) => invoke<{ download: Download; file_exists: boolean; path: string; net_usage: { iface: string; kind: string; bytes: number }[] }>("download_detail", { id }),
  reveal: (id: number) => invoke<void>("reveal_download", { id }),
  openFile: (id: number) => invoke<void>("open_download", { id }),
  openExternal: (url: string) => invoke<void>("open_external", { url }),
  torrentAdd: (source: string) => invoke<number>("torrent_add", { source }),
  torrentPause: (id: number) => invoke<void>("torrent_pause", { id }),
  torrentResume: (id: number) => invoke<void>("torrent_resume", { id }),
  torrentRemove: (id: number, deleteFiles: boolean) => invoke<void>("torrent_remove", { id, deleteFiles }),
  torrentSeed: (id: number, authorized: boolean) => invoke<number>("torrent_seed", { id, authorized }),
  detectionsClear: () => invoke<void>("detections_clear"),
  selftestTorrent: () => invoke<any>("selftest_torrent"),
  selftestDetect: (url: string) => invoke<any>("selftest_detect", { url }),
  selftestYtdlpStub: (enable: boolean) => invoke<{ available: boolean; reason?: string; video_url?: string; playlist_url?: string }>("selftest_ytdlp_stub", { enable }),
  revealPath: (path: string) => invoke<void>("reveal_path", { path }),
  createMagnet: (id: number, authorized: boolean) => invoke<TorrentInfo>("create_magnet", { id, authorized }),
  exportTorrent: (id: number, dest: string) => invoke<string>("export_torrent", { id, dest }),
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),
  listQueues: () => invoke<Queue[]>("list_queues"),
  saveQueue: (queue: Queue) => invoke<number>("save_queue", { queue }),
  deleteQueue: (id: number) => invoke<void>("delete_queue", { id }),
  startQueue: (id: number) => invoke<void>("start_queue", { id }),
  stopQueue: (id: number) => invoke<void>("stop_queue", { id }),
  netInterfaces: (refresh: boolean) => invoke<NetIface[]>("net_interfaces", { refresh }),
  setNetworkMode: (mode: string) => invoke<void>("set_network_mode", { mode }),
  usageReport: (days: number) => invoke<{ by_day: { day: string; kind: string; bytes: number }[]; events: { at: number; kind: string; download_id?: number; message: string }[] }>("usage_report", { days }),
  exportReport: (path: string) => invoke<string>("export_report", { path }),
  licenseActivate: (key: string) => invoke<License>("license_activate", { key }),
  licenseTransfer: (key: string, email: string) => invoke<{ summary: License; previous_device?: string | null }>("license_transfer", { key, email }),
  licenseTrial: (email?: string) => invoke<License>("license_trial", { email }),
  licenseValidate: () => invoke<License>("license_validate"),
  licenseDeactivate: () => invoke<License>("license_deactivate"),
  licenseHistory: () => invoke<{ device_name: string; platform: string; status: string; activated_at: number; deactivated_at?: number | null; reason?: string | null }[]>("license_history"),
  licenseSavedKey: () => invoke<string | null>("license_saved_key"),
  browsers: () => invoke<BrowserStatus[]>("browser_statuses"),
  browserRegister: (id?: string) => invoke<string[]>("browser_register", { id }),
  browserUnregister: (id: string) => invoke<void>("browser_unregister", { id }),
  openExtensionsPage: (id: string) => invoke<void>("open_extensions_page", { id }),
  extensionFolder: (flavour: string, reveal: boolean) => invoke<string>("extension_folder", { flavour, reveal }),
  tools: () => invoke<{ ffmpeg?: string | null; ffprobe?: string | null; ffmpeg_version?: string | null; adapters: { id: string; name: string; description: string }[] }>("tools_status"),
  appInfo: () => invoke<{ version: string; os: string; arch: string; data_dir: string; mode: string; download_dir: string; startup_notice?: string | null; log_dir?: string }>("app_info"),
  platformInfo: () => invoke<{ mobile: boolean; os: string; shared_downloads?: boolean; tools_bundled?: boolean }>("platform_info"),
  takeSharedLinks: () => invoke<string[]>("take_shared_links"),
  selftestEnv: () => invoke<any>("selftest_env"),
  selftestLicenseChecks: () => invoke<any[]>("selftest_license_checks"),
  selftestProbe: (id: number) => invoke<any>("selftest_probe", { id }),
  selftestFinish: (steps: any[]) => invoke<void>("selftest_finish", { steps }),
  screenshotReady: () => invoke<void>("screenshot_ready"),
};

export function errText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e && typeof e === "object" && "message" in e) return String((e as any).message);
  return String(e);
}

export function fmtBytes(n?: number | null): string {
  if (n === undefined || n === null) return "—";
  if (n < 1024) return `${n} B`;
  const u = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < u.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v >= 100 ? v.toFixed(0) : v.toFixed(1)} ${u[i]}`;
}

export function fmtSpeed(bps?: number | null): string {
  if (!bps || bps < 1) return "—";
  return `${fmtBytes(bps)}/s`;
}

export function fmtEta(s?: number | null): string {
  if (s === undefined || s === null) return "—";
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s`;
  return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
}

export function fmtDuration(s?: number | null): string {
  if (!s) return "—";
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = Math.floor(s % 60);
  return h ? `${h}:${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}` : `${m}:${String(sec).padStart(2, "0")}`;
}

export function fmtDate(t?: number | null): string {
  if (!t) return "—";
  return new Date(t * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}

export function progressOf(d: Download): number {
  if (d.status === "completed") return 1;
  if ((d.status === "processing" || d.status === "verifying") && d.stage_progress != null) return Math.min(0.99, d.stage_progress);
  if (d.size && d.size > 0) return Math.min(d.status === "completed" ? 1 : 0.999, d.downloaded / d.size);
  return 0;
}
