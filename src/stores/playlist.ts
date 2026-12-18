/**
 * 歌单状态：列表与 CRUD。
 *
 * 歌单详情页的曲目不落在这里，走 `library` store 的服务端视图
 * （`kind: 'playlistDetail'`），避免前端持有全量数据。
 */

import { computed, ref } from 'vue';
import { defineStore } from 'pinia';

import * as playlistApi from '@/api/playlist';

import type { Playlist } from '@/types/models';

export const usePlaylistStore = defineStore('playlist', () => {
  /** 歌单列表。 */
  const playlists = ref<Playlist[]>([]);

  /** 是否正在加载。 */
  const loading = ref(false);

  /** 最近一次错误。 */
  const error = ref<string | null>(null);

  const count = computed(() => playlists.value.length);

  /** 拉取歌单列表。 */
  async function load(): Promise<void> {
    loading.value = true;
    error.value = null;
    try {
      playlists.value = await playlistApi.listPlaylists();
    } catch (err) {
      error.value = err instanceof Error ? err.message : String(err);
    } finally {
      loading.value = false;
    }
  }

  /** 新建歌单。 */
  async function create(name: string, description = ''): Promise<Playlist> {
    const playlist = await playlistApi.createPlaylist(name, description);
    playlists.value = [...playlists.value, playlist];
    return playlist;
  }

  /** 重命名 / 改描述。 */
  async function rename(id: number, name: string, description: string): Promise<void> {
    await playlistApi.renamePlaylist(id, name, description);
    playlists.value = playlists.value.map((item) =>
      item.id === id ? { ...item, name, description } : item,
    );
  }

  /** 删除歌单。 */
  async function remove(id: number): Promise<void> {
    await playlistApi.deletePlaylist(id);
    playlists.value = playlists.value.filter((item) => item.id !== id);
  }

  /** 添加曲目到歌单，返回新增数量。 */
  async function addTracks(id: number, trackIds: number[]): Promise<number> {
    const added = await playlistApi.addTracksToPlaylist(id, trackIds);
    await load();
    return added;
  }

  /** 从歌单移除曲目。 */
  async function removeTrack(id: number, trackId: number): Promise<void> {
    await playlistApi.removeTrackFromPlaylist(id, trackId);
    await load();
  }

  /** 调整歌单内顺序。 */
  async function reorder(id: number, trackId: number, newPosition: number): Promise<void> {
    await playlistApi.reorderPlaylistTrack(id, trackId, newPosition);
  }

  /** 按 id 查找歌单。 */
  function byId(id: number): Playlist | undefined {
    return playlists.value.find((item) => item.id === id);
  }

  return {
    playlists,
    loading,
    error,
    count,
    load,
    create,
    rename,
    remove,
    addTracks,
    removeTrack,
    reorder,
    byId,
  };
});
