/**
 * 与 Rust 侧 `src-tauri/src/dto/*` 一一对应的 TS 类型。
 *
 * 约定（架构 §11.4）：
 * - 跨边界字段一律 camelCase（Rust 侧 `#[serde(rename_all = "camelCase")]`）；
 * - 时间戳统一 Unix 毫秒 `number`；
 * - 时长统一毫秒，字段名带 `Ms` 后缀；
 * - 枚举在 Rust 侧 `rename_all = "lowercase"`（ViewKind / SortKey 为 camelCase），
 *   TS 侧用字符串字面量联合类型。
 *
 * ⚠️ 本文件与 Rust DTO 必须保持字段级一致，修改任何一侧都要同步另一侧。
 */

/* ===================== 曲目 ===================== */

/** 曲目（对应 `dto::track::Track`）。 */
export interface Track {
  id: number;
  path: string;
  title: string;
  titleSort: string;
  artistId: number;
  artistName: string;
  albumId: number;
  albumTitle: string;
  genre: string;
  year: number | null;
  trackNo: number | null;
  discNo: number | null;
  durationMs: number;
  bitrate: number | null;
  sampleRate: number | null;
  channels: number | null;
  format: string;
  coverKey: string | null;
  favorite: boolean;
  playCount: number;
  /** 0 = 正常，1 = 文件缺失（`mark_missing_files` 标记）。 */
  status: number;
}

/** 标签补丁（对应 `dto::track::TagPatch`）；缺省字段表示不改。 */
export interface TagPatch {
  title?: string | null;
  artist?: string | null;
  album?: string | null;
  albumArtist?: string | null;
  genre?: string | null;
  year?: number | null;
  trackNo?: number | null;
  discNo?: number | null;
  composer?: string | null;
  comment?: string | null;
  lyrics?: string | null;
  /** false = 仅改库；true = 同时写回文件标签。 */
  writeToFile: boolean;
}

/** 重复曲目分组（对应 `dto::track::DuplicateGroup`）。 */
export interface DuplicateGroup {
  /** 判定依据的签名（哈希或标签组合）。 */
  signature: string;
  /** 判定原因：`content_hash` / `tag` / `path`。 */
  reason: string;
  trackIds: number[];
  tracks: Track[];
}

/** 歌词来源。 */
export type LyricsSource = 'lrc' | 'embedded' | 'manual';

/** 歌词载荷（对应 `dto::track::LyricsPayload`）。 */
export interface LyricsPayload {
  source: LyricsSource;
  /** 原始歌词文本（LRC 或纯文本）。 */
  text: string;
  /** 歌词时间偏移（毫秒，可为负）。 */
  offsetMs: number;
  /** 外挂 LRC 文件路径（仅 source = 'lrc' 时有值）。 */
  lrcPath: string | null;
}

/* ===================== 专辑 / 艺术家 / 歌单 ===================== */

/** 专辑（对应 `dto::album::Album`）。 */
export interface Album {
  id: number;
  title: string;
  titleSort: string;
  artistId: number;
  artistName: string;
  year: number | null;
  genre: string;
  coverKey: string | null;
  trackCount: number;
  durationMs: number;
}

/** 专辑详情（对应 `dto::album::AlbumDetail`）。 */
export interface AlbumDetail {
  album: Album;
  /** 服务端视图句柄，曲目分页走 `query_view`。 */
  viewId: number;
  total: number;
  /** 首屏曲目；其余通过 viewId 分页拉取，禁止一次性取全量。 */
  tracks: Track[];
}

/** 艺术家（对应 `dto::artist::Artist`）。 */
export interface Artist {
  id: number;
  name: string;
  nameSort: string;
  namePinyin: string;
  coverKey: string | null;
  trackCount: number;
  albumCount: number;
}

/** 艺术家详情（对应 `dto::artist::ArtistDetail`）。 */
export interface ArtistDetail {
  artist: Artist;
  albums: Album[];
  viewId: number;
  total: number;
  tracks: Track[];
}

/** 歌单（对应 `dto::playlist::Playlist`）。 */
export interface Playlist {
  id: number;
  name: string;
  description: string;
  coverKey: string | null;
  trackCount: number;
  durationMs: number;
  sortOrder: number;
}

/** 歌单详情（对应 `dto::playlist::PlaylistDetail`）。 */
export interface PlaylistDetail {
  playlist: Playlist;
  viewId: number;
  total: number;
  tracks: Track[];
}

/* ===================== 视图与分页 ===================== */

/** 视图种类（对应 `dto::view::ViewKind`）。 */
export type ViewKind =
  | 'songs'
  | 'albums'
  | 'artists'
  | 'albumDetail'
  | 'artistDetail'
  | 'playlistDetail'
  | 'favorites'
  | 'history';

/** 排序键（对应 `dto::view::SortKey`）。 */
export type SortKey =
  | 'title'
  | 'artist'
  | 'album'
  | 'duration'
  | 'addedAt'
  | 'playCount'
  | 'year'
  | 'trackNo';

/** 视图规格（对应 `dto::view::ViewSpec`）。 */
export interface ViewSpec {
  kind: ViewKind;
  ownerId: number | null;
  sort: SortKey;
  desc: boolean;
  onlyMissing: boolean;
}

/** 服务端视图句柄（对应 `dto::view::ViewId`）。 */
export type ViewId = number;

/** keyset 分页游标（对应 `dto::view::Cursor`）。禁止 OFFSET 分页。 */
export interface Cursor {
  sortKey: string;
  id: number;
}

/** 分页结果（对应 `dto::view::Page<T>`）。 */
export interface Page<T> {
  total: number;
  nextCursor: Cursor | null;
  rows: T[];
}

/* ===================== 播放 ===================== */

/** 播放模式（对应 `dto::playback::PlayMode`）。 */
export type PlayMode = 'sequence' | 'loopall' | 'loopone' | 'shuffle';

/** 播放状态快照（对应 `dto::playback::PlaybackSnapshot`）。 */
export interface PlaybackSnapshot {
  trackId: number | null;
  positionMs: number;
  durationMs: number;
  playing: boolean;
  volume: number;
  muted: boolean;
  mode: PlayMode;
  queueLen: number;
  queueCursor: number;
  tempo: number;
  eqEnabled: boolean;
  normalize: boolean;
}

/** 10 段均衡器配置（对应 `dto::playback::EqConfig`）。 */
export interface EqConfig {
  enabled: boolean;
  preset: string;
  /** 10 段增益（dB），顺序对应 31/62/125/250/500/1k/2k/4k/8k/16k Hz。 */
  bands: number[];
}

/** 播放队列（对应 `dto::playback::QueuePayload`）。 */
export interface QueuePayload {
  trackIds: number[];
  tracks: Track[];
  cursor: number;
  total: number;
  offset: number;
  mode: PlayMode;
}

/** 音频输出设备（对应 `dto::playback::DeviceInfo`）。 */
export interface DeviceInfo {
  id: string;
  name: string;
  isDefault: boolean;
}

/* ===================== 扫描 ===================== */

/** 扫描进度（对应 `dto::scan::ScanProgress`）。 */
export interface ScanProgress {
  scanId: number;
  /** 0 idle 1 walk 2 index 3 parse 4 write 5 cover 6 done */
  phase: number;
  discovered: number;
  processed: number;
  added: number;
  updated: number;
  removed: number;
  failed: number;
  elapsedMs: number;
  currentPath: string;
}

/** 文件系统事件种类（对应 `dto::scan::FsEventKind`）。 */
export type FsEventKind = 'created' | 'modified' | 'removed' | 'renamed';

/** 文件系统事件（对应 `dto::scan::FsEvent`）。 */
export interface FsEvent {
  kind: FsEventKind;
  path: string;
  oldPath: string | null;
}

/** 音乐源文件夹（对应 `dto::scan::SourceFolder`）。 */
export interface SourceFolder {
  id: number;
  path: string;
  enabled: boolean;
  addedAt: number;
  lastScanAt: number | null;
  trackCount: number;
}

/** 添加音乐源结果（对应 `dto::scan::AddFoldersResult`）。 */
export interface AddFoldersResult {
  added: SourceFolder[];
  /** 已存在或不可访问而被跳过的路径。 */
  skipped: string[];
  /** 已触发的扫描 id；未触发时为 null。 */
  scanId: number | null;
}

/** 导入失败明细（对应 `dto::scan::ImportFailure`）。 */
export interface ImportFailure {
  path: string;
  reason: string;
}

/** 拖入/关联文件导入结果（对应 `dto::scan::ImportResult`）。 */
export interface ImportResult {
  imported: number;
  failed: number;
  trackIds: number[];
  scanId: number | null;
  failures: ImportFailure[];
}

/* ===================== 搜索 ===================== */

/** 搜索结果（对应 `dto::search::SearchResult`）。 */
export interface SearchResult {
  tracks: Track[];
  artists: Artist[];
  albums: Album[];
  playlists: Playlist[];
  totalTracks: number;
  elapsedMs: number;
}

/* ===================== 设置 / 系统 ===================== */

/** 主题（对应 `dto::settings::Theme`）。 */
export type Theme = 'dark' | 'light' | 'system';

/** 关闭按钮行为（对应 `dto::settings::CloseBehavior`）。 */
export type CloseBehavior = 'tray' | 'quit' | 'ask';

/** 应用设置（对应 `dto::settings::AppSettings`）。 */
export interface AppSettings {
  theme: Theme;
  closeBehavior: CloseBehavior;
  autostart: boolean;
  minimizeToTray: boolean;
  scanOnStartup: boolean;
  watchFolders: boolean;
  resumeOnStartup: boolean;
  volume: number;
  muted: boolean;
  playMode: PlayMode;
  normalize: boolean;
  tempo: number;
  eq: EqConfig;
  outputDevice: string | null;
  supportedExtensions: string[];
}

/** 持久化的播放状态（对应 `dto::settings::PlayerState`）。 */
export interface PlayerState {
  trackId: number | null;
  queue: number[];
  cursor: number;
  positionMs: number;
  volume: number;
  muted: boolean;
  mode: PlayMode;
}

/** 快捷键绑定（对应 `dto::settings::ShortcutBinding`）。 */
export interface ShortcutBinding {
  action: string;
  accelerator: string | null;
  defaultAccelerator: string | null;
  description: string;
  /** true = 系统级全局热键；false = 仅应用内生效。 */
  global: boolean;
}

/** 应用信息（对应 `dto::settings::AppInfo`）。 */
export interface AppInfo {
  version: string;
  dataDir: string;
  logDir: string;
  coverDir: string;
  exePath: string;
  portable: boolean;
  dbSizeBytes: number;
}

/** WebView2 运行时状态（对应 `dto::settings::WebView2Status`）。 */
export interface WebView2Status {
  installed: boolean;
  version: string | null;
  path: string | null;
}
