/**
 * 应用内快捷键（PRD §5.3 全部 11 项 + Esc）。
 *
 * | 快捷键 | 功能 |
 * | --- | --- |
 * | Space | 播放 / 暂停 |
 * | ← / → | 快退 / 快进 5 秒 |
 * | Ctrl+← / Ctrl+→ | 上一首 / 下一首 |
 * | ↑ / ↓ | 音量 ±5% |
 * | M | 静音 |
 * | Ctrl+F | 聚焦搜索框 |
 * | Ctrl+L | 打开 / 关闭歌词面板 |
 * | Ctrl+Q | 打开 / 关闭队列 |
 * | Ctrl+N | 新建歌单 |
 * | F11 | 全屏 |
 * | Esc | 关闭弹层 / 退出全屏 |
 *
 * 输入焦点在 `input` / `textarea` / `[contenteditable]` 时，
 * 单键快捷键（Space / 方向键 / M）不拦截，避免打断输入。
 */

import { onBeforeUnmount, onMounted } from 'vue';

import { usePlaybackStore } from '@/stores/playback';
import { useUiStore } from '@/stores/ui';
import { usePlaylistStore } from '@/stores/playlist';
import * as settingsApi from '@/api/settings';

/** 快捷键动作标识（与后端 `ShortcutBinding.action` 对齐）。 */
export type ShortcutAction =
  | 'playPause'
  | 'seekBackward'
  | 'seekForward'
  | 'previous'
  | 'next'
  | 'volumeUp'
  | 'volumeDown'
  | 'mute'
  | 'focusSearch'
  | 'toggleLyrics'
  | 'toggleQueue'
  | 'newPlaylist'
  | 'fullscreen'
  | 'escape';

/** 快进 / 快退步长（毫秒）。 */
export const SEEK_STEP_MS = 5000;

/** 音量步长（0~1）。 */
export const VOLUME_STEP = 0.05;

/** 快捷键 -> 动作映射表（用于设置页展示与自定义）。 */
export const SHORTCUT_TABLE: { action: ShortcutAction; keys: string; description: string }[] = [
  { action: 'playPause', keys: 'Space', description: '播放 / 暂停' },
  { action: 'seekBackward', keys: '←', description: '快退 5 秒' },
  { action: 'seekForward', keys: '→', description: '快进 5 秒' },
  { action: 'previous', keys: 'Ctrl + ←', description: '上一首' },
  { action: 'next', keys: 'Ctrl + →', description: '下一首' },
  { action: 'volumeUp', keys: '↑', description: '音量 +5%' },
  { action: 'volumeDown', keys: '↓', description: '音量 -5%' },
  { action: 'mute', keys: 'M', description: '静音' },
  { action: 'focusSearch', keys: 'Ctrl + F', description: '聚焦搜索框' },
  { action: 'toggleLyrics', keys: 'Ctrl + L', description: '打开 / 关闭歌词面板' },
  { action: 'toggleQueue', keys: 'Ctrl + Q', description: '打开 / 关闭队列' },
  { action: 'newPlaylist', keys: 'Ctrl + N', description: '新建歌单' },
  { action: 'fullscreen', keys: 'F11', description: '全屏' },
  { action: 'escape', keys: 'Esc', description: '关闭弹层 / 退出全屏' },
];

/** 判断事件目标是否为可编辑元素。 */
function isEditable(target: EventTarget | null): boolean {
  if (target === null || !(target instanceof HTMLElement)) {
    return false;
  }
  const tag = target.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') {
    return true;
  }
  return target.isContentEditable;
}

/**
 * 判断事件是否发生在「列表键盘导航」作用域内（歌曲表格）。
 *
 * 表格自己用 ↑ / ↓ 移动焦点行，此时全局的「音量 ±5%」不应同时触发。
 */
function inListNavigation(target: EventTarget | null): boolean {
  if (target === null || !(target instanceof HTMLElement)) {
    return false;
  }
  return target.closest('[data-keynav="true"]') !== null;
}

/**
 * 注册全局快捷键。
 *
 * @param options 可选：`onNewPlaylist` 自定义「新建歌单」行为（默认走 store）
 */
export function useShortcuts(options: { onNewPlaylist?: () => void } = {}): void {
  const playbackStore = usePlaybackStore();
  const uiStore = useUiStore();
  const playlistStore = usePlaylistStore();

  async function handleAction(action: ShortcutAction): Promise<void> {
    switch (action) {
      case 'playPause':
        await playbackStore.togglePlay();
        return;
      case 'seekBackward':
        await playbackStore.seekBy(-SEEK_STEP_MS);
        return;
      case 'seekForward':
        await playbackStore.seekBy(SEEK_STEP_MS);
        return;
      case 'previous':
        await playbackStore.prev();
        return;
      case 'next':
        await playbackStore.next();
        return;
      case 'volumeUp':
        await playbackStore.adjustVolume(VOLUME_STEP);
        return;
      case 'volumeDown':
        await playbackStore.adjustVolume(-VOLUME_STEP);
        return;
      case 'mute':
        await playbackStore.toggleMute();
        return;
      case 'focusSearch':
        uiStore.requestSearchFocus();
        return;
      case 'toggleLyrics':
        uiStore.toggleDrawer('lyrics');
        return;
      case 'toggleQueue':
        uiStore.toggleDrawer('queue');
        return;
      case 'newPlaylist':
        if (options.onNewPlaylist !== undefined) {
          options.onNewPlaylist();
          return;
        }
        uiStore.openModal('新建歌单', 'create-playlist');
        return;
      case 'fullscreen': {
        const next = !uiStore.fullscreen;
        uiStore.fullscreen = next;
        await settingsApi.setFullscreen(next);
        return;
      }
      case 'escape': {
        const handled = uiStore.dismissOverlays();
        if (!handled && uiStore.fullscreen) {
          uiStore.fullscreen = false;
          await settingsApi.setFullscreen(false);
        }
        return;
      }
      default:
        return;
    }
  }

  const onKeyDown = (event: KeyboardEvent): void => {
    const ctrl = event.ctrlKey || event.metaKey;
    const editable = isEditable(event.target);
    const listNav = inListNavigation(event.target);
    let action: ShortcutAction | null = null;

    switch (event.key) {
      case ' ':
      case 'Spacebar':
        if (!editable && !ctrl) {
          action = 'playPause';
        }
        break;
      case 'ArrowLeft':
        if (!editable) {
          action = ctrl ? 'previous' : 'seekBackward';
        }
        break;
      case 'ArrowRight':
        if (!editable) {
          action = ctrl ? 'next' : 'seekForward';
        }
        break;
      case 'ArrowUp':
        if (!editable && !ctrl && !listNav) {
          action = 'volumeUp';
        }
        break;
      case 'ArrowDown':
        if (!editable && !ctrl && !listNav) {
          action = 'volumeDown';
        }
        break;
      case 'm':
      case 'M':
        if (!editable && !ctrl) {
          action = 'mute';
        }
        break;
      case 'f':
      case 'F':
        if (ctrl) {
          action = 'focusSearch';
        }
        break;
      case 'l':
      case 'L':
        if (ctrl) {
          action = 'toggleLyrics';
        }
        break;
      case 'q':
      case 'Q':
        if (ctrl) {
          action = 'toggleQueue';
        }
        break;
      case 'n':
      case 'N':
        if (ctrl) {
          action = 'newPlaylist';
        }
        break;
      case 'F11':
        action = 'fullscreen';
        break;
      case 'Escape':
        action = 'escape';
        break;
      default:
        break;
    }

    if (action === null) {
      return;
    }
    event.preventDefault();
    void handleAction(action);
  };

  onMounted(() => {
    window.addEventListener('keydown', onKeyDown);
  });

  onBeforeUnmount(() => {
    window.removeEventListener('keydown', onKeyDown);
  });

  // 避免 playlistStore 在某些布局下未被使用而触发 lint
  void playlistStore;
}
