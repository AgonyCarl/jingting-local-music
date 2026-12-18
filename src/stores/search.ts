/**
 * 搜索状态：120ms debounce + seq 取消（架构 §6.4 / §8）。
 */

import { ref, shallowRef } from 'vue';
import { defineStore } from 'pinia';

import { search as searchApi } from '@/api/search';
import { SeqGuard } from '@/api/gateway';
import { debounce } from '@/utils/debounce';
import type { SearchResult } from '@/types/models';

/** 输入防抖毫秒数（架构 §6.4：120ms）。 */
export const SEARCH_DEBOUNCE_MS = 120;

/** 空结果。 */
function emptyResult(): SearchResult {
  return {
    tracks: [],
    artists: [],
    albums: [],
    playlists: [],
    totalTracks: 0,
    elapsedMs: 0,
  };
}

export const useSearchStore = defineStore('search', () => {
  /** 输入框文本。 */
  const query = ref('');

  /** 已提交的查询词。 */
  const submitted = ref('');

  /** 搜索结果（`shallowRef`：整体替换，不做深层代理）。 */
  const result = shallowRef<SearchResult>(emptyResult());

  /** 是否正在搜索。 */
  const loading = ref(false);

  /** 最近一次错误。 */
  const error = ref<string | null>(null);

  const guard = new SeqGuard();

  /** 立即执行一次搜索。 */
  async function run(text: string): Promise<void> {
    const trimmed = text.trim();
    submitted.value = trimmed;
    if (trimmed.length === 0) {
      guard.invalidate();
      result.value = emptyResult();
      loading.value = false;
      error.value = null;
      return;
    }

    const seq = guard.next();
    loading.value = true;
    error.value = null;
    try {
      const payload = await searchApi(trimmed, seq);
      if (!guard.isCurrent(seq)) {
        // 已有更新的请求：丢弃本次响应
        return;
      }
      result.value = payload;
    } catch (err) {
      if (guard.isCurrent(seq)) {
        error.value = err instanceof Error ? err.message : String(err);
        result.value = emptyResult();
      }
    } finally {
      if (guard.isCurrent(seq)) {
        loading.value = false;
      }
    }
  }

  const debouncedRun = debounce((text: string) => {
    void run(text);
  }, SEARCH_DEBOUNCE_MS);

  /** 输入变化时调用（内部 debounce）。 */
  function setQuery(text: string): void {
    query.value = text;
    debouncedRun(text);
  }

  /** 清空搜索。 */
  function clear(): void {
    debouncedRun.cancel();
    guard.invalidate();
    query.value = '';
    submitted.value = '';
    result.value = emptyResult();
    loading.value = false;
    error.value = null;
  }

  return {
    query,
    submitted,
    result,
    loading,
    error,
    run,
    setQuery,
    clear,
  };
});
