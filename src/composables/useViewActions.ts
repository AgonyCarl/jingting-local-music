/**
 * 视图级播放动作：播放全部 / 随机播放 / 加入队列 / 播放整张专辑。
 *
 * ⚠️ 架构红线 1：绝不拉全量曲库。所有动作只取当前服务端视图的**首屏**
 * （keyset 游标 `null` + `limit = PAGE_SIZE`），或专辑详情视图的首屏。
 */

import * as libraryApi from '@/api/library';
import { PAGE_SIZE, useLibraryStore } from '@/stores/library';
import { usePlaybackStore } from '@/stores/playback';
import { useUiStore } from '@/stores/ui';

/** `useViewActions` 的返回值。 */
export interface ViewActions {
  /** 播放当前视图首屏（可指定起始下标）。 */
  playAll: (startIndex?: number) => Promise<void>;
  /** 随机播放当前视图首屏。 */
  shufflePlay: () => Promise<void>;
  /** 把当前视图首屏追加到队列。 */
  appendAll: () => Promise<void>;
  /** 播放指定专辑（`append = true` 时改为追加到队列）。 */
  playAlbum: (albumId: number, append?: boolean) => Promise<void>;
}

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/** Fisher-Yates 洗牌（仅用于「随机播放」的首屏 id 列表）。 */
function shuffled(ids: number[]): number[] {
  const result = ids.slice();
  for (let i = result.length - 1; i > 0; i -= 1) {
    const j = Math.floor(Math.random() * (i + 1));
    const temp = result[i];
    result[i] = result[j];
    result[j] = temp;
  }
  return result;
}

/** 取当前视图首屏（≤ PAGE_SIZE 行）的曲目 id。 */
async function firstPageIds(): Promise<number[]> {
  const libraryStore = useLibraryStore();
  const viewId = libraryStore.viewId;
  if (viewId === null) {
    return [];
  }
  const page = await libraryApi.queryView(viewId, null, PAGE_SIZE);
  return page.rows.map((row) => row.id);
}

/** 取指定专辑首屏的曲目 id。 */
async function albumIds(albumId: number): Promise<number[]> {
  const viewId = await libraryApi.openView({
    kind: 'albumDetail',
    ownerId: albumId,
    sort: 'trackNo',
    desc: false,
    onlyMissing: false,
  });
  try {
    const page = await libraryApi.queryView(viewId, null, PAGE_SIZE);
    return page.rows.map((row) => row.id);
  } finally {
    void libraryApi.closeView(viewId);
  }
}

/**
 * 视图级播放动作。
 */
export function useViewActions(): ViewActions {
  const playbackStore = usePlaybackStore();
  const uiStore = useUiStore();

  async function playAll(startIndex = 0): Promise<void> {
    try {
      const ids = await firstPageIds();
      if (ids.length === 0) {
        uiStore.toast('当前视图没有可播放的曲目', 'warning');
        return;
      }
      const safeIndex = Math.min(Math.max(0, startIndex), ids.length - 1);
      await playbackStore.playIds(ids, safeIndex);
    } catch (err) {
      uiStore.toast(`播放失败：${messageOf(err)}`, 'error');
    }
  }

  async function shufflePlay(): Promise<void> {
    try {
      const ids = shuffled(await firstPageIds());
      if (ids.length === 0) {
        uiStore.toast('当前视图没有可播放的曲目', 'warning');
        return;
      }
      await playbackStore.playIds(ids, 0);
    } catch (err) {
      uiStore.toast(`播放失败：${messageOf(err)}`, 'error');
    }
  }

  async function appendAll(): Promise<void> {
    try {
      const ids = await firstPageIds();
      if (ids.length === 0) {
        uiStore.toast('当前视图没有可加入的曲目', 'warning');
        return;
      }
      await playbackStore.appendQueue(ids);
      uiStore.toast(`已加入队列 ${ids.length} 首`, 'success');
    } catch (err) {
      uiStore.toast(`加入队列失败：${messageOf(err)}`, 'error');
    }
  }

  async function playAlbum(albumId: number, append = false): Promise<void> {
    try {
      const ids = await albumIds(albumId);
      if (ids.length === 0) {
        uiStore.toast('该专辑没有可播放的曲目', 'warning');
        return;
      }
      if (append) {
        await playbackStore.appendQueue(ids);
        uiStore.toast(`已加入队列 ${ids.length} 首`, 'success');
        return;
      }
      await playbackStore.playIds(ids, 0);
    } catch (err) {
      uiStore.toast(`操作失败：${messageOf(err)}`, 'error');
    }
  }

  return { playAll, shufflePlay, appendAll, playAlbum };
}
