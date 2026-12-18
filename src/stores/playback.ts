/**
 * 播放状态：当前曲目、位置、队列快照、模式、音量、均衡器。
 *
 * - 状态主体来自后端事件 `playback://state`（事件驱动，不轮询）；
 * - 位置来自 `playback://position`（250ms 一次，仅播放中）；
 * - **scrubbing 期间停止消费位置事件**（架构 §6.3），松手只发一次 seek；
 * - 当前曲目详情用 `get_tracks` 按 id 补齐（队列与收藏同源）。
 */

import { computed, ref, shallowRef } from 'vue';
import { defineStore } from 'pinia';

import * as playbackApi from '@/api/playback';
import * as libraryApi from '@/api/library';
import {
  onPlaybackEnded,
  onPlaybackError,
  onPlaybackPosition,
  onPlaybackState,
} from '@/api/events';
import type { EqConfig, PlayMode, PlaybackSnapshot, Track } from '@/types/models';

/** 默认播放状态（后端未连接时）。 */
function emptySnapshot(): PlaybackSnapshot {
  return {
    trackId: null,
    positionMs: 0,
    durationMs: 0,
    playing: false,
    volume: 0.8,
    muted: false,
    mode: 'sequence',
    queueLen: 0,
    queueCursor: 0,
    tempo: 1,
    eqEnabled: false,
    normalize: false,
  };
}

/** 播放模式循环顺序。 */
export const PLAY_MODES: PlayMode[] = ['sequence', 'loopall', 'loopone', 'shuffle'];

/** 播放模式显示名。 */
export const PLAY_MODE_LABEL: Record<PlayMode, string> = {
  sequence: '顺序播放',
  loopall: '列表循环',
  loopone: '单曲循环',
  shuffle: '随机播放',
};

export const usePlaybackStore = defineStore('playback', () => {
  /** 播放状态快照（`shallowRef`，后端整体替换）。 */
  const snapshot = shallowRef<PlaybackSnapshot>(emptySnapshot());

  /** 当前曲目详情。 */
  const currentTrack = shallowRef<Track | null>(null);

  /** 队列曲目（后端 `get_queue` 返回，limit 500）。 */
  const queueTracks = shallowRef<Track[]>([]);

  /** 队列 trackId 列表（可能比 `queueTracks` 长）。 */
  const queueIds = ref<number[]>([]);

  /** 拖动进度条期间为 true：停止消费位置事件。 */
  const scrubbing = ref(false);

  /** 拖动中的临时位置。 */
  const scrubPositionMs = ref(0);

  /** 均衡器配置。 */
  const eq = ref<EqConfig>({ enabled: false, preset: 'flat', bands: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0] });

  /** 队列是否已加载。 */
  const queueLoading = ref(false);

  const trackId = computed(() => snapshot.value.trackId);
  const playing = computed(() => snapshot.value.playing);
  const durationMs = computed(() => snapshot.value.durationMs);
  const positionMs = computed(() =>
    scrubbing.value ? scrubPositionMs.value : snapshot.value.positionMs,
  );
  const volume = computed(() => snapshot.value.volume);
  const muted = computed(() => snapshot.value.muted);
  const mode = computed(() => snapshot.value.mode);
  const queueLen = computed(() => snapshot.value.queueLen);
  const queueCursor = computed(() => snapshot.value.queueCursor);
  const tempo = computed(() => snapshot.value.tempo);
  const normalize = computed(() => snapshot.value.normalize);
  const hasTrack = computed(() => snapshot.value.trackId !== null);
  /** 进度百分比（0~1）。 */
  const progress = computed(() => {
    const duration = durationMs.value;
    if (duration <= 0) {
      return 0;
    }
    return Math.min(1, Math.max(0, positionMs.value / duration));
  });

  /** 按 id 补齐当前曲目详情。 */
  async function syncCurrentTrack(): Promise<void> {
    const id = snapshot.value.trackId;
    if (id === null) {
      currentTrack.value = null;
      return;
    }
    if (currentTrack.value?.id === id) {
      return;
    }
    const cached = queueTracks.value.find((t) => t.id === id);
    if (cached !== undefined) {
      currentTrack.value = cached;
      return;
    }
    const tracks = await libraryApi.getTracks([id]);
    currentTrack.value = tracks[0] ?? null;
  }

  /** 应用后端状态快照。 */
  function applySnapshot(next: PlaybackSnapshot): void {
    const previousId = snapshot.value.trackId;
    snapshot.value = next;
    if (next.trackId !== previousId) {
      void syncCurrentTrack();
    }
  }

  let unsubscribers: (() => void)[] = [];

  /** 订阅播放事件（应用启动时调用一次）。 */
  function bindEvents(): void {
    if (unsubscribers.length > 0) {
      return;
    }
    unsubscribers = [
      onPlaybackState((payload) => {
        applySnapshot(payload);
      }),
      onPlaybackPosition((payload) => {
        if (scrubbing.value) {
          // 架构 §6.3：拖动期间不消费位置事件
          return;
        }
        snapshot.value = { ...snapshot.value, positionMs: payload.positionMs };
      }),
      onPlaybackEnded(() => {
        // 播完由后端自动切下一首；这里只需刷新队列快照
        void refreshQueue();
      }),
      onPlaybackError(() => {
        // 错误由调用方通过 toast 展示，这里不重复处理
      }),
    ];
  }

  /** 取消事件订阅。 */
  function unbindEvents(): void {
    for (const off of unsubscribers) {
      off();
    }
    unsubscribers = [];
  }

  /** 拉取一次状态快照（启动 / 页面刷新时用）。 */
  async function pullSnapshot(): Promise<void> {
    applySnapshot(await playbackApi.getPlaybackSnapshot());
    await syncCurrentTrack();
  }

  /** 拉取队列。 */
  async function refreshQueue(): Promise<void> {
    queueLoading.value = true;
    try {
      const payload = await playbackApi.getQueue();
      queueIds.value = payload.trackIds;
      queueTracks.value = payload.tracks;
      const currentId = snapshot.value.trackId;
      if (currentId !== null) {
        const found = payload.tracks.find((t) => t.id === currentId);
        if (found !== undefined) {
          currentTrack.value = found;
        }
      }
    } finally {
      queueLoading.value = false;
    }
  }

  /* ---------- 播放控制 ---------- */

  /**
   * 播放指定曲目。
   *
   * @param track 曲目
   * @param queue 可选：同时替换的队列 id 列表
   * @param startIndex 可选：队列起始下标
   */
  async function play(track: Track, queue?: number[], startIndex?: number): Promise<void> {
    await playbackApi.playTrack(track.id, queue ?? null, startIndex ?? null);
    currentTrack.value = track;
    await pullSnapshot();
    if (queue !== undefined) {
      await refreshQueue();
    }
  }

  /** 以窗口内已加载的 id 列表播放。 */
  async function playIds(ids: number[], startIndex: number): Promise<void> {
    if (ids.length === 0) {
      return;
    }
    const safeIndex = Math.min(Math.max(0, startIndex), ids.length - 1);
    await playbackApi.playTrack(ids[safeIndex], ids, safeIndex);
    await pullSnapshot();
    await refreshQueue();
  }

  /** 播放 / 暂停。 */
  async function togglePlay(): Promise<void> {
    await playbackApi.playPause();
  }

  /** 暂停。 */
  async function pause(): Promise<void> {
    await playbackApi.pause();
  }

  /** 继续。 */
  async function resume(): Promise<void> {
    await playbackApi.resume();
  }

  /** 下一首。 */
  async function next(): Promise<void> {
    await playbackApi.next();
  }

  /** 上一首。 */
  async function prev(): Promise<void> {
    await playbackApi.prev();
  }

  /** 开始拖动进度条。 */
  function beginScrub(positionMsValue: number): void {
    scrubbing.value = true;
    scrubPositionMs.value = positionMsValue;
  }

  /** 拖动中更新临时位置。 */
  function updateScrub(positionMsValue: number): void {
    scrubPositionMs.value = positionMsValue;
  }

  /** 结束拖动并只发一次 seek（架构 §6.3）。 */
  async function endScrub(positionMsValue: number): Promise<void> {
    scrubbing.value = false;
    scrubPositionMs.value = positionMsValue;
    snapshot.value = { ...snapshot.value, positionMs: positionMsValue };
    await playbackApi.seek(positionMsValue);
  }

  /** 直接跳转到指定位置。 */
  async function seek(positionMsValue: number): Promise<void> {
    const clamped = Math.min(durationMs.value, Math.max(0, positionMsValue));
    snapshot.value = { ...snapshot.value, positionMs: clamped };
    await playbackApi.seek(clamped);
  }

  /** 相对跳转（快捷键 ±5s）。 */
  async function seekBy(deltaMs: number): Promise<void> {
    await seek(positionMs.value + deltaMs);
  }

  /** 设置音量。 */
  async function setVolume(value: number): Promise<void> {
    const clamped = Math.min(1, Math.max(0, value));
    snapshot.value = { ...snapshot.value, volume: clamped, muted: false };
    await playbackApi.setVolume(clamped);
  }

  /** 相对调整音量（快捷键 ±5%）。 */
  async function adjustVolume(delta: number): Promise<void> {
    await setVolume(snapshot.value.volume + delta);
  }

  /** 静音切换。 */
  async function toggleMute(): Promise<void> {
    const next = !snapshot.value.muted;
    snapshot.value = { ...snapshot.value, muted: next };
    await playbackApi.setMuted(next);
  }

  /** 切换到下一个播放模式。 */
  async function cycleMode(): Promise<void> {
    const index = PLAY_MODES.indexOf(snapshot.value.mode);
    const nextMode = PLAY_MODES[(index + 1) % PLAY_MODES.length];
    await setMode(nextMode);
  }

  /** 设置播放模式。 */
  async function setMode(nextMode: PlayMode): Promise<void> {
    snapshot.value = { ...snapshot.value, mode: nextMode };
    await playbackApi.setPlayMode(nextMode);
  }

  /* ---------- 队列 ---------- */

  /** 替换队列。 */
  async function setQueue(ids: number[], startIndex: number): Promise<void> {
    await playbackApi.setQueue(ids, startIndex);
    await refreshQueue();
  }

  /** 下一首播放。 */
  async function enqueueNext(ids: number[]): Promise<void> {
    await playbackApi.enqueueNext(ids);
    await refreshQueue();
  }

  /** 追加到队列。 */
  async function appendQueue(ids: number[]): Promise<void> {
    await playbackApi.appendQueue(ids);
    await refreshQueue();
  }

  /** 移除队列项。 */
  async function removeFromQueue(position: number): Promise<void> {
    await playbackApi.removeFromQueue(position);
    await refreshQueue();
  }

  /** 移动队列项。 */
  async function moveQueueItem(from: number, to: number): Promise<void> {
    await playbackApi.moveQueueItem(from, to);
    await refreshQueue();
  }

  /** 清空队列。 */
  async function clearQueue(): Promise<void> {
    await playbackApi.clearQueue();
    queueIds.value = [];
    queueTracks.value = [];
  }

  /* ---------- DSP ---------- */

  /** 应用均衡器配置。 */
  async function applyEq(config: EqConfig): Promise<void> {
    eq.value = config;
    snapshot.value = { ...snapshot.value, eqEnabled: config.enabled };
    await playbackApi.setEqualizer(config);
  }

  /** 设置变速倍率。 */
  async function setTempo(value: number): Promise<void> {
    const clamped = Math.min(2, Math.max(0.5, value));
    snapshot.value = { ...snapshot.value, tempo: clamped };
    await playbackApi.setTempo(clamped);
  }

  /** 设置响度归一化。 */
  async function setNormalize(enabled: boolean): Promise<void> {
    snapshot.value = { ...snapshot.value, normalize: enabled };
    await playbackApi.setNormalize(enabled);
  }

  /** 收藏当前曲目。 */
  async function toggleCurrentFavorite(): Promise<void> {
    const track = currentTrack.value;
    if (track === null) {
      return;
    }
    const next = !track.favorite;
    await libraryApi.setFavorite(track.id, next);
    currentTrack.value = { ...track, favorite: next };
    queueTracks.value = queueTracks.value.map((item) =>
      item.id === track.id ? { ...item, favorite: next } : item,
    );
  }

  return {
    snapshot,
    currentTrack,
    queueTracks,
    queueIds,
    scrubbing,
    eq,
    queueLoading,
    trackId,
    playing,
    durationMs,
    positionMs,
    volume,
    muted,
    mode,
    queueLen,
    queueCursor,
    tempo,
    normalize,
    hasTrack,
    progress,
    bindEvents,
    unbindEvents,
    pullSnapshot,
    refreshQueue,
    play,
    playIds,
    togglePlay,
    pause,
    resume,
    next,
    prev,
    beginScrub,
    updateScrub,
    endScrub,
    seek,
    seekBy,
    setVolume,
    adjustVolume,
    toggleMute,
    cycleMode,
    setMode,
    setQueue,
    enqueueNext,
    appendQueue,
    removeFromQueue,
    moveQueueItem,
    clearQueue,
    applyEq,
    setTempo,
    setNormalize,
    toggleCurrentFavorite,
  };
});
