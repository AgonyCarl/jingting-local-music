/**
 * IPC 契约：命令名常量、参数类型、返回值类型、事件名与 payload。
 *
 * 约定（架构 §11.4 / §11.6）：
 * - 命令名 snake_case，参数名 camelCase（Tauri 自动把 JS 的 camelCase 映射到 Rust 的 snake_case）；
 * - 所有命令返回 `AppResult<T>`，错误序列化为 `{ code, message }`；
 * - 列表数据一律走 `open_view` + `query_view`，**没有任何"取全部歌曲"的命令**；
 * - 事件名格式 `域://动作`。
 *
 * ⚠️ 本文件是前后端契约的唯一声明处，`src/api/ipc.ts` 据此做类型约束。
 */

import type {
  AddFoldersResult,
  Album,
  AlbumDetail,
  AppInfo,
  CloseBehavior,
  Cursor,
  DeviceInfo,
  DuplicateGroup,
  EqConfig,
  ImportResult,
  LyricsPayload,
  Page,
  PlayMode,
  PlaybackSnapshot,
  Playlist,
  QueuePayload,
  ScanProgress,
  SearchResult,
  ShortcutBinding,
  SourceFolder,
  TagPatch,
  Theme,
  Track,
  Artist,
  ArtistDetail,
  ViewSpec,
  WebView2Status,
} from '@/types/models';

/* ===================== 错误码 ===================== */

/**
 * `AppError` 的机器可读 code（架构 §11.1）。
 * `unknown` / `timeout` 为前端 IPC 层补充，非 Rust 侧产生。
 */
export type AppErrorCode =
  | 'db'
  | 'io'
  | 'tag'
  | 'decode'
  | 'audio_device'
  | 'file_not_found'
  | 'invalid_argument'
  | 'scan_in_progress'
  | 'not_found'
  | 'internal'
  | 'unknown'
  | 'timeout';

/** Rust 侧序列化后的错误体。 */
export interface AppErrorPayload {
  code: string;
  message: string;
}

/* ===================== 扫描模式 ===================== */

export type ScanMode = 'full' | 'incremental';

/* ===================== 命令名常量 ===================== */

/**
 * 全部 Tauri 命令名。后续任务实现命令时必须在此登记，
 * 且与 `src-tauri/src/commands/mod.rs` 的 `generate_handler!` 保持一致。
 */
export const CMD = {
  // ---- 库管理（library_cmds.rs）----
  getAppInfo: 'get_app_info',
  listSourceFolders: 'list_source_folders',
  addSourceFolders: 'add_source_folders',
  removeSourceFolder: 'remove_source_folder',
  startScan: 'start_scan',
  cancelScan: 'cancel_scan',
  getScanProgress: 'get_scan_progress',
  openView: 'open_view',
  closeView: 'close_view',
  viewCount: 'view_count',
  queryView: 'query_view',
  queryViewAlbums: 'query_view_albums',
  queryViewArtists: 'query_view_artists',
  getTracks: 'get_tracks',
  getAlbum: 'get_album',
  getArtist: 'get_artist',
  setFavorite: 'set_favorite',
  setRating: 'set_rating',
  updateTrackTags: 'update_track_tags',
  batchUpdateTags: 'batch_update_tags',
  rebuildSearchIndex: 'rebuild_search_index',
  findDuplicates: 'find_duplicates',
  markMissingFiles: 'mark_missing_files',
  purgeMissingFiles: 'purge_missing_files',
  getLyrics: 'get_lyrics',
  saveManualLyrics: 'save_manual_lyrics',
  revealInExplorer: 'reveal_in_explorer',

  // ---- 播放（playback_cmds.rs）----
  playTrack: 'play_track',
  playPause: 'play_pause',
  pause: 'pause',
  resume: 'resume',
  stop: 'stop',
  playbackSeek: 'playback_seek',
  playbackNext: 'playback_next',
  playbackPrev: 'playback_prev',
  setVolume: 'set_volume',
  setMuted: 'set_muted',
  setPlayMode: 'set_play_mode',
  getPlaybackSnapshot: 'get_playback_snapshot',
  setQueue: 'set_queue',
  enqueueNext: 'enqueue_next',
  appendQueue: 'append_queue',
  removeFromQueue: 'remove_from_queue',
  moveQueueItem: 'move_queue_item',
  clearQueue: 'clear_queue',
  getQueue: 'get_queue',
  setEqualizer: 'set_equalizer',
  setTempo: 'set_tempo',
  setNormalize: 'set_normalize',
  listAudioDevices: 'list_audio_devices',
  setAudioDevice: 'set_audio_device',
  getPlayHistory: 'get_play_history',
  clearPlayHistory: 'clear_play_history',

  // ---- 歌单（playlist_cmds.rs）----
  listPlaylists: 'list_playlists',
  createPlaylist: 'create_playlist',
  renamePlaylist: 'rename_playlist',
  deletePlaylist: 'delete_playlist',
  addTracksToPlaylist: 'add_tracks_to_playlist',
  removeTrackFromPlaylist: 'remove_track_from_playlist',
  reorderPlaylistTrack: 'reorder_playlist_track',
  exportPlaylistM3u: 'export_playlist_m3u',
  importPlaylistM3u: 'import_playlist_m3u',

  // ---- 搜索（search_cmds.rs）----
  search: 'search',

  // ---- 设置（settings_cmds.rs）----
  getSettings: 'get_settings',
  setSetting: 'set_setting',
  setTheme: 'set_theme',
  getShortcuts: 'get_shortcuts',
  setShortcut: 'set_shortcut',
  setAutostart: 'set_autostart',
  setCloseBehavior: 'set_close_behavior',

  // ---- 系统（system_cmds.rs）----
  getVersion: 'get_version',
  openPathExternally: 'open_path_externally',
  importDroppedPaths: 'import_dropped_paths',
  takeLaunchFiles: 'take_launch_files',
  setMiniMode: 'set_mini_mode',
  setFullscreen: 'set_fullscreen',
  quitApp: 'quit_app',
  checkWebview2: 'check_webview2',
} as const;

/** 命令名字面量联合类型。 */
export type CommandName = keyof CommandArgsMap;

/* ===================== 参数类型 ===================== */

/**
 * 命令参数映射。无参数命令用 `undefined`（调用时省略 args）。
 */
export interface CommandArgsMap {
  // ---- 库管理 ----
  get_app_info: undefined;
  list_source_folders: undefined;
  add_source_folders: { paths: string[] };
  remove_source_folder: { id: number; removeTracks: boolean };
  start_scan: { mode: ScanMode };
  cancel_scan: undefined;
  get_scan_progress: undefined;
  open_view: { spec: ViewSpec };
  close_view: { viewId: number };
  view_count: { viewId: number };
  query_view: { viewId: number; cursor: Cursor | null; limit: number };
  query_view_albums: { viewId: number; cursor: Cursor | null; limit: number };
  query_view_artists: { viewId: number; cursor: Cursor | null; limit: number };
  get_tracks: { ids: number[] };
  get_album: { id: number };
  get_artist: { id: number };
  set_favorite: { trackId: number; favorite: boolean };
  set_rating: { trackId: number; rating: number };
  update_track_tags: { trackId: number; patch: TagPatch };
  batch_update_tags: { trackIds: number[]; patch: TagPatch };
  rebuild_search_index: undefined;
  find_duplicates: undefined;
  mark_missing_files: undefined;
  purge_missing_files: undefined;
  get_lyrics: { trackId: number };
  save_manual_lyrics: { trackId: number; text: string; offsetMs: number };
  reveal_in_explorer: { path: string };

  // ---- 播放 ----
  play_track: {
    trackId: number;
    queueIds?: number[] | null;
    startIndex?: number | null;
  };
  play_pause: undefined;
  pause: undefined;
  resume: undefined;
  stop: undefined;
  playback_seek: { positionMs: number };
  playback_next: undefined;
  playback_prev: undefined;
  set_volume: { volume: number };
  set_muted: { muted: boolean };
  set_play_mode: { mode: PlayMode };
  get_playback_snapshot: undefined;
  set_queue: { trackIds: number[]; startIndex: number };
  enqueue_next: { trackIds: number[] };
  append_queue: { trackIds: number[] };
  remove_from_queue: { position: number };
  move_queue_item: { from: number; to: number };
  clear_queue: undefined;
  get_queue: undefined;
  set_equalizer: { config: EqConfig };
  set_tempo: { tempo: number };
  set_normalize: { enabled: boolean };
  list_audio_devices: undefined;
  set_audio_device: { deviceId: string | null };
  get_play_history: { limit: number };
  clear_play_history: undefined;

  // ---- 歌单 ----
  list_playlists: undefined;
  create_playlist: { name: string; description: string };
  rename_playlist: { id: number; name: string; description: string };
  delete_playlist: { id: number };
  add_tracks_to_playlist: { id: number; trackIds: number[] };
  remove_track_from_playlist: { id: number; trackId: number };
  reorder_playlist_track: { id: number; trackId: number; newPosition: number };
  export_playlist_m3u: { id: number; path: string };
  import_playlist_m3u: { path: string; name?: string | null };

  // ---- 搜索 ----
  search: { query: string; limit: number; seq: number };

  // ---- 设置 ----
  get_settings: undefined;
  set_setting: { key: string; value: unknown };
  set_theme: { theme: Theme };
  get_shortcuts: undefined;
  set_shortcut: { action: string; accelerator: string | null };
  set_autostart: { enabled: boolean };
  set_close_behavior: { behavior: CloseBehavior };

  // ---- 系统 ----
  get_version: undefined;
  open_path_externally: { path: string };
  import_dropped_paths: { paths: string[]; playlistId?: number | null };
  take_launch_files: undefined;
  set_mini_mode: { enabled: boolean };
  set_fullscreen: { enabled: boolean };
  quit_app: undefined;
  check_webview2: undefined;
}

/* ===================== 返回值类型 ===================== */

export interface CommandResultMap {
  // ---- 库管理 ----
  get_app_info: AppInfo;
  list_source_folders: SourceFolder[];
  add_source_folders: AddFoldersResult;
  remove_source_folder: void;
  start_scan: number;
  cancel_scan: void;
  get_scan_progress: ScanProgress;
  open_view: number;
  close_view: void;
  view_count: number;
  query_view: Page<Track>;
  query_view_albums: Page<Album>;
  query_view_artists: Page<Artist>;
  get_tracks: Track[];
  get_album: AlbumDetail;
  get_artist: ArtistDetail;
  set_favorite: void;
  set_rating: void;
  update_track_tags: Track;
  batch_update_tags: number;
  rebuild_search_index: void;
  find_duplicates: DuplicateGroup[];
  mark_missing_files: number;
  purge_missing_files: number;
  get_lyrics: LyricsPayload | null;
  save_manual_lyrics: void;
  reveal_in_explorer: void;

  // ---- 播放 ----
  play_track: void;
  play_pause: void;
  pause: void;
  resume: void;
  stop: void;
  playback_seek: void;
  playback_next: void;
  playback_prev: void;
  set_volume: void;
  set_muted: void;
  set_play_mode: void;
  get_playback_snapshot: PlaybackSnapshot;
  set_queue: void;
  enqueue_next: void;
  append_queue: void;
  remove_from_queue: void;
  move_queue_item: void;
  clear_queue: void;
  get_queue: QueuePayload;
  set_equalizer: void;
  set_tempo: void;
  set_normalize: void;
  list_audio_devices: DeviceInfo[];
  set_audio_device: void;
  get_play_history: Track[];
  clear_play_history: void;

  // ---- 歌单 ----
  list_playlists: Playlist[];
  create_playlist: Playlist;
  rename_playlist: void;
  delete_playlist: void;
  add_tracks_to_playlist: number;
  remove_track_from_playlist: void;
  reorder_playlist_track: void;
  export_playlist_m3u: void;
  import_playlist_m3u: Playlist;

  // ---- 搜索 ----
  search: SearchResult;

  // ---- 设置 ----
  get_settings: Record<string, unknown>;
  set_setting: void;
  set_theme: void;
  get_shortcuts: ShortcutBinding[];
  set_shortcut: void;
  set_autostart: void;
  set_close_behavior: void;

  // ---- 系统 ----
  get_version: string;
  open_path_externally: void;
  import_dropped_paths: ImportResult;
  take_launch_files: string[];
  set_mini_mode: void;
  set_fullscreen: void;
  quit_app: void;
  check_webview2: WebView2Status;
}

/**
 * 编译期校验：`CMD` 里的每个值都必须是已登记的命令名。
 * 新增命令时若忘记在 `CommandArgsMap` / `CommandResultMap` 中登记，这里会报错。
 */
const _cmdCoverage: Record<keyof typeof CMD, CommandName> = CMD;
void _cmdCoverage;

/** 编译期校验：`CommandArgsMap` 与 `CommandResultMap` 的键集合必须一致。 */
type AssertSameKeys<A, B> = Exclude<keyof A, keyof B> extends never
  ? Exclude<keyof B, keyof A> extends never
    ? true
    : never
  : never;
const _keysAligned: AssertSameKeys<CommandArgsMap, CommandResultMap> = true;
void _keysAligned;

/* ===================== 事件 ===================== */

/** Rust → 前端事件名（架构 §5.4）。 */
export const EVT = {
  playbackState: 'playback://state',
  playbackPosition: 'playback://position',
  playbackEnded: 'playback://ended',
  playbackError: 'playback://error',
  scanProgress: 'scan://progress',
  scanFinished: 'scan://finished',
  libraryChanged: 'library://changed',
  settingsChanged: 'settings://changed',
  windowCloseRequested: 'window://close-requested',
  trayAction: 'tray://action',
} as const;

export type EventName = (typeof EVT)[keyof typeof EVT];

/** 事件 payload 映射。 */
export interface EventPayloadMap {
  'playback://state': PlaybackSnapshot;
  'playback://position': { positionMs: number };
  'playback://ended': { trackId: number };
  'playback://error': AppErrorPayload;
  'scan://progress': ScanProgress;
  'scan://finished': ScanProgress;
  'library://changed': {
    added: number[];
    updated: number[];
    removed: number[];
  };
  'settings://changed': { key: string; value: unknown };
  'window://close-requested': Record<string, never>;
  'tray://action': { action: string };
}
