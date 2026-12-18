/**
 * 歌词：加载、解析、当前行计算、偏移调整、点击跳转。
 *
 * - 歌词来源优先级由后端决定（`get_lyrics` 返回 `source`）；
 * - 解析走 `utils/lrc.ts`；
 * - 当前行按播放位置二分查找（`findLineIndex`）；
 * - 偏移（`offsetMs`）正数表示歌词提前显示；
 * - 点击某行 → `playback.seek(line.timeMs)`；
 * - 「保存手动歌词」→ `save_manual_lyrics`。
 */

import { computed, ref, shallowRef, watch } from 'vue';
import type { ComputedRef, Ref } from 'vue';

import * as libraryApi from '@/api/library';
import { usePlaybackStore } from '@/stores/playback';
import { findLineIndex, parseLrc } from '@/utils/lrc';
import type { LrcDocument, LrcLine } from '@/utils/lrc';
import type { LyricsSource } from '@/types/models';

/** `useLyrics` 的返回值。 */
export interface LyricsApi {
  /** 解析后的歌词文档。 */
  document: Ref<LrcDocument | null>;
  /** 歌词行。 */
  lines: ComputedRef<LrcLine[]>;
  /** 纯文本行（无时间轴）。 */
  plainLines: ComputedRef<string[]>;
  /** 当前行下标（-1 表示无）。 */
  currentIndex: ComputedRef<number>;
  /** 用户附加偏移（毫秒）。 */
  offsetMs: Ref<number>;
  /** 歌词来源。 */
  source: Ref<LyricsSource | null>;
  /** 是否正在加载。 */
  loading: Ref<boolean>;
  /** 是否有歌词。 */
  hasLyrics: ComputedRef<boolean>;
  /** 加载指定曲目的歌词。 */
  load: (trackId: number) => Promise<void>;
  /** 点击某行跳转播放位置。 */
  seekToLine: (line: LrcLine) => Promise<void>;
  /** 调整偏移。 */
  adjustOffset: (deltaMs: number) => void;
  /** 保存手动歌词。 */
  save: (text: string) => Promise<void>;
}

const EMPTY_DOC: LrcDocument = { lines: [], offsetMs: 0, meta: {}, plainLines: [] };

/**
 * 歌词面板逻辑。
 *
 * @param trackId 可选：固定曲目 id；不传则跟随当前播放曲目
 */
export function useLyrics(trackId?: Ref<number | null>): LyricsApi {
  const playbackStore = usePlaybackStore();

  const document = shallowRef<LrcDocument | null>(null);
  const offsetMs = ref(0);
  const source = ref<LyricsSource | null>(null);
  const loading = ref(false);
  const loadedFor = ref<number | null>(null);

  const lines = computed<LrcLine[]>(() => document.value?.lines ?? EMPTY_DOC.lines);
  const plainLines = computed<string[]>(
    () => document.value?.plainLines ?? EMPTY_DOC.plainLines,
  );
  const hasLyrics = computed(
    () => lines.value.length > 0 || plainLines.value.length > 0,
  );

  const currentIndex = computed(() => {
    if (lines.value.length === 0) {
      return -1;
    }
    const base = document.value?.offsetMs ?? 0;
    return findLineIndex(lines.value, playbackStore.positionMs, base + offsetMs.value);
  });

  /** 加载指定曲目的歌词。 */
  async function load(id: number): Promise<void> {
    if (loadedFor.value === id) {
      return;
    }
    loadedFor.value = id;
    loading.value = true;
    try {
      const payload = await libraryApi.getLyrics(id);
      if (payload === null) {
        document.value = null;
        source.value = null;
        offsetMs.value = 0;
        return;
      }
      document.value = parseLrc(payload.text);
      source.value = payload.source;
      offsetMs.value = payload.offsetMs;
    } catch {
      document.value = null;
      source.value = null;
      offsetMs.value = 0;
    } finally {
      loading.value = false;
    }
  }

  /** 点击某行跳转播放位置。 */
  async function seekToLine(line: LrcLine): Promise<void> {
    const base = document.value?.offsetMs ?? 0;
    const target = line.timeMs - base - offsetMs.value;
    await playbackStore.seek(Math.max(0, target));
  }

  /** 调整偏移（毫秒，正数 = 歌词提前）。 */
  function adjustOffset(deltaMs: number): void {
    offsetMs.value = Math.min(10_000, Math.max(-10_000, offsetMs.value + deltaMs));
  }

  /** 保存手动歌词。 */
  async function save(text: string): Promise<void> {
    const id = loadedFor.value ?? playbackStore.trackId;
    if (id === null) {
      return;
    }
    await libraryApi.saveManualLyrics(id, text, offsetMs.value);
    document.value = parseLrc(text);
    source.value = 'manual';
  }

  const targetId = trackId ?? computed(() => playbackStore.trackId);

  watch(
    targetId,
    (id) => {
      if (id === null) {
        document.value = null;
        source.value = null;
        loadedFor.value = null;
        return;
      }
      void load(id);
    },
    { immediate: true },
  );

  return {
    document,
    lines,
    plainLines,
    currentIndex,
    offsetMs,
    source,
    loading,
    hasLyrics,
    load,
    seekToLine,
    adjustOffset,
    save,
  };
}
