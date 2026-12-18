/**
 * 播放相关命令封装。
 */

import { call } from '@/api/gateway';
import type {
  DeviceInfo,
  EqConfig,
  PlayMode,
  PlaybackSnapshot,
  QueuePayload,
  Track,
} from '@/types/models';

/** 播放指定曲目；可同时替换队列并指定起始下标。 */
export function playTrack(
  trackId: number,
  queueIds?: number[] | null,
  startIndex?: number | null,
): Promise<void> {
  return call('play_track', { trackId, queueIds: queueIds ?? null, startIndex: startIndex ?? null });
}

/** 播放 / 暂停切换。 */
export function playPause(): Promise<void> {
  return call('play_pause');
}

/** 暂停。 */
export function pause(): Promise<void> {
  return call('pause');
}

/** 继续播放。 */
export function resume(): Promise<void> {
  return call('resume');
}

/** 停止。 */
export function stop(): Promise<void> {
  return call('stop');
}

/** 跳转到指定位置（毫秒）。 */
export function seek(positionMs: number): Promise<void> {
  return call('playback_seek', { positionMs: Math.max(0, Math.round(positionMs)) });
}

/** 下一首。 */
export function next(): Promise<void> {
  return call('playback_next');
}

/** 上一首。 */
export function prev(): Promise<void> {
  return call('playback_prev');
}

/** 设置音量（0~1）。 */
export function setVolume(volume: number): Promise<void> {
  return call('set_volume', { volume: Math.min(1, Math.max(0, volume)) });
}

/** 设置静音。 */
export function setMuted(muted: boolean): Promise<void> {
  return call('set_muted', { muted });
}

/** 设置播放模式。 */
export function setPlayMode(mode: PlayMode): Promise<void> {
  return call('set_play_mode', { mode });
}

/** 拉取播放状态快照。 */
export function getPlaybackSnapshot(): Promise<PlaybackSnapshot> {
  return call('get_playback_snapshot');
}

/* ---------- 队列 ---------- */

/** 替换队列并指定起始下标。 */
export function setQueue(trackIds: number[], startIndex: number): Promise<void> {
  return call('set_queue', { trackIds, startIndex });
}

/** 插入到当前曲目之后。 */
export function enqueueNext(trackIds: number[]): Promise<void> {
  return call('enqueue_next', { trackIds });
}

/** 追加到队列末尾。 */
export function appendQueue(trackIds: number[]): Promise<void> {
  return call('append_queue', { trackIds });
}

/** 移除队列中指定位置的曲目。 */
export function removeFromQueue(position: number): Promise<void> {
  return call('remove_from_queue', { position });
}

/** 移动队列项。 */
export function moveQueueItem(from: number, to: number): Promise<void> {
  return call('move_queue_item', { from, to });
}

/** 清空队列。 */
export function clearQueue(): Promise<void> {
  return call('clear_queue');
}

/** 拉取队列（分页 limit 500）。 */
export function getQueue(): Promise<QueuePayload> {
  return call('get_queue');
}

/* ---------- DSP ---------- */

/** 设置 10 段均衡器 `[P1]`。 */
export function setEqualizer(config: EqConfig): Promise<void> {
  return call('set_equalizer', { config });
}

/** 设置变速不变调倍率 `[P1]`。 */
export function setTempo(tempo: number): Promise<void> {
  return call('set_tempo', { tempo });
}

/** 设置响度归一化 `[P1]`。 */
export function setNormalize(enabled: boolean): Promise<void> {
  return call('set_normalize', { enabled });
}

/* ---------- 设备 ---------- */

/** 列出音频输出设备。 */
export function listAudioDevices(): Promise<DeviceInfo[]> {
  return call('list_audio_devices');
}

/** 设置音频输出设备（`null` = 系统默认）。 */
export function setAudioDevice(deviceId: string | null): Promise<void> {
  return call('set_audio_device', { deviceId });
}

/* ---------- 历史 ---------- */

/** 播放历史 `[P1]`。 */
export function getPlayHistory(limit: number): Promise<Track[]> {
  return call('get_play_history', { limit });
}

/** 清空播放历史 `[P1]`。 */
export function clearPlayHistory(): Promise<void> {
  return call('clear_play_history');
}
