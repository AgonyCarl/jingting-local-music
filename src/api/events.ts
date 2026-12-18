/**
 * 事件订阅（架构 §5.4）：`playback://*`、`scan://*`、`library://changed`、
 * `settings://changed`、`window://close-requested`、`tray://action`。
 *
 * 真实环境走 Tauri 的 `listen`（本地 IPC，非网络）；
 * mock 环境走 `src/api/mock.ts` 内的内存事件总线。
 */

import { listen } from '@tauri-apps/api/event';
import type { UnlistenFn } from '@tauri-apps/api/event';

import { isMockEnabled, mockListen } from '@/api/mock';
import type { EventName, EventPayloadMap } from '@/types/ipc';

/** 事件回调。 */
export type EventHandler<E extends EventName> = (payload: EventPayloadMap[E]) => void;

/**
 * 订阅一个后端事件。
 *
 * @param event 事件名
 * @param handler 回调
 * @returns 取消订阅函数
 */
export function onEvent<E extends EventName>(
  event: E,
  handler: EventHandler<E>,
): () => void {
  if (isMockEnabled()) {
    return mockListen(event, (payload) => {
      handler(payload as EventPayloadMap[E]);
    });
  }

  let unlisten: UnlistenFn | null = null;
  let cancelled = false;

  void listen<EventPayloadMap[E]>(event, (tauriEvent) => {
    handler(tauriEvent.payload);
  }).then((fn) => {
    if (cancelled) {
      fn();
      return;
    }
    unlisten = fn;
  });

  return () => {
    cancelled = true;
    if (unlisten !== null) {
      unlisten();
      unlisten = null;
    }
  };
}

/**
 * 订阅任意名字的 Tauri 事件（用于 `tauri://drag-drop` 等内置事件）。
 * mock 环境下返回空取消函数。
 */
export function onRawEvent<T>(event: string, handler: (payload: T) => void): () => void {
  if (isMockEnabled()) {
    return () => {
      /* mock 环境没有内置事件 */
    };
  }
  let unlisten: UnlistenFn | null = null;
  let cancelled = false;
  void listen<T>(event, (tauriEvent) => {
    handler(tauriEvent.payload);
  }).then((fn) => {
    if (cancelled) {
      fn();
      return;
    }
    unlisten = fn;
  });
  return () => {
    cancelled = true;
    if (unlisten !== null) {
      unlisten();
      unlisten = null;
    }
  };
}

/* ---------- 领域封装 ---------- */

/** 播放状态快照变化（切歌 / 播放 / 暂停 / 模式 / 音量）。 */
export function onPlaybackState(
  handler: EventHandler<'playback://state'>,
): () => void {
  return onEvent('playback://state', handler);
}

/** 播放位置（250ms 一次，仅播放中）。 */
export function onPlaybackPosition(
  handler: EventHandler<'playback://position'>,
): () => void {
  return onEvent('playback://position', handler);
}

/** 曲目播完。 */
export function onPlaybackEnded(
  handler: EventHandler<'playback://ended'>,
): () => void {
  return onEvent('playback://ended', handler);
}

/** 解码 / 设备错误。 */
export function onPlaybackError(
  handler: EventHandler<'playback://error'>,
): () => void {
  return onEvent('playback://error', handler);
}

/** 扫描进度（100ms 节流）。 */
export function onScanProgress(
  handler: EventHandler<'scan://progress'>,
): () => void {
  return onEvent('scan://progress', handler);
}

/** 扫描结束。 */
export function onScanFinished(
  handler: EventHandler<'scan://finished'>,
): () => void {
  return onEvent('scan://finished', handler);
}

/** 库变更。 */
export function onLibraryChanged(
  handler: EventHandler<'library://changed'>,
): () => void {
  return onEvent('library://changed', handler);
}

/** 设置变更。 */
export function onSettingsChanged(
  handler: EventHandler<'settings://changed'>,
): () => void {
  return onEvent('settings://changed', handler);
}

/** 用户点击关闭按钮。 */
export function onWindowCloseRequested(
  handler: EventHandler<'window://close-requested'>,
): () => void {
  return onEvent('window://close-requested', handler);
}

/** 托盘菜单点击。 */
export function onTrayAction(handler: EventHandler<'tray://action'>): () => void {
  return onEvent('tray://action', handler);
}
