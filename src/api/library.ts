/**
 * 库相关命令封装：服务端视图、keyset 分页、文件夹、扫描、标签、封面、歌词。
 *
 * ⚠️ 架构红线 1：没有任何「取全部歌曲」的封装。列表一律走
 * `open_view` + `query_view`（keyset 游标），前端只持有 ≤2000 行滑动窗口。
 */

import { call } from '@/api/gateway';
import type {
  AddFoldersResult,
  Album,
  AlbumDetail,
  AppInfo,
  Artist,
  ArtistDetail,
  Cursor,
  DuplicateGroup,
  LyricsPayload,
  Page,
  ScanProgress,
  SourceFolder,
  TagPatch,
  Track,
  ViewId,
  ViewSpec,
} from '@/types/models';
import type { ScanMode } from '@/types/ipc';

/* ---------- 应用信息 ---------- */

/** 读取应用信息（版本、数据目录、便携模式、DB 大小）。 */
export function getAppInfo(): Promise<AppInfo> {
  return call('get_app_info');
}

/* ---------- 音乐源 ---------- */

/** 列出音乐源文件夹。 */
export function listSourceFolders(): Promise<SourceFolder[]> {
  return call('list_source_folders');
}

/** 添加音乐源文件夹并触发扫描。 */
export function addSourceFolders(paths: string[]): Promise<AddFoldersResult> {
  return call('add_source_folders', { paths });
}

/** 移除音乐源文件夹。 */
export function removeSourceFolder(id: number, removeTracks: boolean): Promise<void> {
  return call('remove_source_folder', { id, removeTracks });
}

/* ---------- 扫描 ---------- */

/** 启动扫描，返回 scanId。 */
export function startScan(mode: ScanMode): Promise<number> {
  return call('start_scan', { mode });
}

/** 取消扫描。 */
export function cancelScan(): Promise<void> {
  return call('cancel_scan');
}

/** 拉取当前扫描进度（用于页面刷新时补拉）。 */
export function getScanProgress(): Promise<ScanProgress> {
  return call('get_scan_progress');
}

/* ---------- 服务端视图 ---------- */

/** 打开服务端视图，返回 viewId。 */
export function openView(spec: ViewSpec): Promise<ViewId> {
  return call('open_view', { spec });
}

/** 关闭服务端视图。 */
export function closeView(viewId: ViewId): Promise<void> {
  return call('close_view', { viewId });
}

/** 读取视图总行数。 */
export function viewCount(viewId: ViewId): Promise<number> {
  return call('view_count', { viewId });
}

/** 分页拉取歌曲（keyset 游标，禁止 OFFSET）。 */
export function queryView(
  viewId: ViewId,
  cursor: Cursor | null,
  limit: number,
): Promise<Page<Track>> {
  return call('query_view', { viewId, cursor, limit });
}

/** 分页拉取专辑。 */
export function queryViewAlbums(
  viewId: ViewId,
  cursor: Cursor | null,
  limit: number,
): Promise<Page<Album>> {
  return call('query_view_albums', { viewId, cursor, limit });
}

/** 分页拉取艺术家。 */
export function queryViewArtists(
  viewId: ViewId,
  cursor: Cursor | null,
  limit: number,
): Promise<Page<Artist>> {
  return call('query_view_artists', { viewId, cursor, limit });
}

/* ---------- 详情 ---------- */

/** 按 id 批量取曲目（队列 / 收藏）。 */
export function getTracks(ids: number[]): Promise<Track[]> {
  return call('get_tracks', { ids });
}

/** 专辑详情（含首屏曲目与 viewId）。 */
export function getAlbum(id: number): Promise<AlbumDetail> {
  return call('get_album', { id });
}

/** 艺术家详情。 */
export function getArtist(id: number): Promise<ArtistDetail> {
  return call('get_artist', { id });
}

/* ---------- 曲目操作 ---------- */

/** 设置收藏。 */
export function setFavorite(trackId: number, favorite: boolean): Promise<void> {
  return call('set_favorite', { trackId, favorite });
}

/** 设置评分 `[P2]`。 */
export function setRating(trackId: number, rating: number): Promise<void> {
  return call('set_rating', { trackId, rating });
}

/** 更新单曲标签 `[P1]`。 */
export function updateTrackTags(trackId: number, patch: TagPatch): Promise<Track> {
  return call('update_track_tags', { trackId, patch });
}

/** 批量更新标签 `[P1]`。 */
export function batchUpdateTags(trackIds: number[], patch: TagPatch): Promise<number> {
  return call('batch_update_tags', { trackIds, patch });
}

/* ---------- 维护 ---------- */

/** 重建全文索引（异步）。 */
export function rebuildSearchIndex(): Promise<void> {
  return call('rebuild_search_index');
}

/** 重复曲目检测 `[P1]`。 */
export function findDuplicates(): Promise<DuplicateGroup[]> {
  return call('find_duplicates');
}

/** 标记缺失文件 `[P1]`。 */
export function markMissingFiles(): Promise<number> {
  return call('mark_missing_files');
}

/** 清理缺失文件 `[P1]`。 */
export function purgeMissingFiles(): Promise<number> {
  return call('purge_missing_files');
}

/* ---------- 歌词 ---------- */

/** 读取歌词（含来源与偏移）。 */
export function getLyrics(trackId: number): Promise<LyricsPayload | null> {
  return call('get_lyrics', { trackId });
}

/** 保存手动歌词。 */
export function saveManualLyrics(
  trackId: number,
  text: string,
  offsetMs: number,
): Promise<void> {
  return call('save_manual_lyrics', { trackId, text, offsetMs });
}

/* ---------- 文件定位 ---------- */

/** 在资源管理器中显示文件。 */
export function revealInExplorer(path: string): Promise<void> {
  return call('reveal_in_explorer', { path });
}
