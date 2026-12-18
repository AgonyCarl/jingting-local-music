/**
 * 歌单命令封装。
 */

import { call } from '@/api/gateway';
import { openView, queryView } from '@/api/library';
import type { Playlist, PlaylistDetail } from '@/types/models';

/** 列出全部歌单。 */
export function listPlaylists(): Promise<Playlist[]> {
  return call('list_playlists');
}

/** 新建歌单。 */
export function createPlaylist(name: string, description: string): Promise<Playlist> {
  return call('create_playlist', { name, description });
}

/** 重命名 / 修改描述。 */
export function renamePlaylist(
  id: number,
  name: string,
  description: string,
): Promise<void> {
  return call('rename_playlist', { id, name, description });
}

/** 删除歌单。 */
export function deletePlaylist(id: number): Promise<void> {
  return call('delete_playlist', { id });
}

/** 添加曲目到歌单，返回实际新增数量。 */
export function addTracksToPlaylist(id: number, trackIds: number[]): Promise<number> {
  return call('add_tracks_to_playlist', { id, trackIds });
}

/** 从歌单移除曲目。 */
export function removeTrackFromPlaylist(id: number, trackId: number): Promise<void> {
  return call('remove_track_from_playlist', { id, trackId });
}

/** 调整歌单内曲目顺序。 */
export function reorderPlaylistTrack(
  id: number,
  trackId: number,
  newPosition: number,
): Promise<void> {
  return call('reorder_playlist_track', { id, trackId, newPosition });
}

/** 导出 M3U `[P1]`。 */
export function exportPlaylistM3u(id: number, path: string): Promise<void> {
  return call('export_playlist_m3u', { id, path });
}

/** 导入 M3U `[P1]`。 */
export function importPlaylistM3u(path: string, name?: string | null): Promise<Playlist> {
  return call('import_playlist_m3u', { path, name: name ?? null });
}

/**
 * 歌单详情。
 *
 * 架构未提供 `get_playlist` 命令：详情页通过 `open_view({ kind: 'playlistDetail', ownerId })`
 * 拿 viewId 后走分页，因此这里用 `open_view` + 一次分页组合出 `PlaylistDetail` 形状。
 */
export async function getPlaylistDetail(
  playlist: Playlist,
): Promise<PlaylistDetail> {
  const viewId = await openView({
    kind: 'playlistDetail',
    ownerId: playlist.id,
    sort: 'title',
    desc: false,
    onlyMissing: false,
  });
  const page = await queryView(viewId, null, 200);
  return {
    playlist,
    viewId,
    total: page.total,
    tracks: page.rows,
  };
}
