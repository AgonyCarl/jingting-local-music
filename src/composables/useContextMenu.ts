/**
 * 右键菜单（PRD §5.3：歌曲 / 专辑 / 空白处三套）。
 *
 * 菜单内容由调用方组装（`items`），本 composable 只负责「打开 / 关闭 / 动作分发」。
 */

import { onBeforeUnmount, onMounted } from 'vue';

import { useUiStore } from '@/stores/ui';
import type { ContextMenuItem } from '@/stores/ui';

/** 菜单项动作回调。 */
export type ContextMenuHandler = (key: string, item: ContextMenuItem) => void;

/** `useContextMenu` 的返回值。 */
export interface ContextMenuApi {
  /** 在鼠标位置打开菜单。 */
  open: (event: MouseEvent, items: ContextMenuItem[]) => void;
  /** 关闭菜单。 */
  close: () => void;
  /** 触发某个菜单项的动作（由 `ContextMenu.vue` 调用）。 */
  trigger: (item: ContextMenuItem) => void;
  /** 注册动作回调。 */
  onTrigger: (handler: ContextMenuHandler) => void;
}

/**
 * 右键菜单控制。
 *
 * @param handler 可选：直接注册动作回调
 */
export function useContextMenu(handler?: ContextMenuHandler): ContextMenuApi {
  const uiStore = useUiStore();
  const handlers: ContextMenuHandler[] = handler === undefined ? [] : [handler];

  function open(event: MouseEvent, items: ContextMenuItem[]): void {
    event.preventDefault();
    event.stopPropagation();
    uiStore.openContextMenu(event.clientX, event.clientY, items);
  }

  function close(): void {
    uiStore.closeContextMenu();
  }

  function trigger(item: ContextMenuItem): void {
    close();
    for (const fn of handlers) {
      fn(item.key, item);
    }
  }

  function onTrigger(fn: ContextMenuHandler): void {
    handlers.push(fn);
  }

  const onGlobalPointerDown = (event: PointerEvent): void => {
    if (!uiStore.contextMenu.visible) {
      return;
    }
    const target = event.target as HTMLElement | null;
    if (target !== null && target.closest('[data-context-menu="true"]') !== null) {
      return;
    }
    close();
  };

  const onGlobalKeyDown = (event: KeyboardEvent): void => {
    if (event.key === 'Escape' && uiStore.contextMenu.visible) {
      close();
    }
  };

  onMounted(() => {
    window.addEventListener('pointerdown', onGlobalPointerDown, true);
    window.addEventListener('keydown', onGlobalKeyDown);
  });

  onBeforeUnmount(() => {
    window.removeEventListener('pointerdown', onGlobalPointerDown, true);
    window.removeEventListener('keydown', onGlobalKeyDown);
  });

  return { open, close, trigger, onTrigger };
}

/* ===================== 三套菜单构造器 ===================== */

/** 歌曲右键菜单（PRD §5.3）。 */
export function trackMenuItems(options: {
  favorite: boolean;
  playlists?: { id: number; name: string }[];
  inPlaylist?: boolean;
}): ContextMenuItem[] {
  const playlistChildren: ContextMenuItem[] = (options.playlists ?? []).map((playlist) => ({
    key: `add-to-playlist:${playlist.id}`,
    label: playlist.name,
  }));

  const items: ContextMenuItem[] = [
    { key: 'play', label: '播放' },
    { key: 'play-next', label: '下一首播放' },
    { key: 'append-queue', label: '加入队列' },
    { key: 'sep-1', label: '', separator: true },
    { key: 'toggle-favorite', label: options.favorite ? '取消收藏' : '收藏' },
    {
      key: 'add-to-playlist',
      label: '加入歌单',
      children: playlistChildren.length > 0 ? playlistChildren : undefined,
      disabled: playlistChildren.length === 0,
    },
    { key: 'edit-info', label: '编辑信息' },
    { key: 'reveal', label: '显示文件位置' },
    { key: 'sep-2', label: '', separator: true },
    { key: 'remove-from-library', label: '从库中移除', danger: true },
  ];

  if (options.inPlaylist === true) {
    items.splice(items.length - 1, 0, {
      key: 'remove-from-playlist',
      label: '从歌单移除',
      danger: true,
    });
  }

  return items;
}

/** 专辑右键菜单（PRD §5.3）。 */
export function albumMenuItems(): ContextMenuItem[] {
  return [
    { key: 'play-album', label: '播放全部' },
    { key: 'append-album', label: '加入队列' },
    { key: 'sep-1', label: '', separator: true },
    { key: 'edit-album', label: '编辑信息' },
  ];
}

/** 空白处右键菜单（PRD §5.3）。 */
export function blankMenuItems(): ContextMenuItem[] {
  return [
    { key: 'import-music', label: '导入音乐' },
    { key: 'refresh', label: '刷新' },
    { key: 'sep-1', label: '', separator: true },
    { key: 'new-playlist', label: '新建歌单' },
  ];
}
