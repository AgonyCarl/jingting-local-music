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

/**
 * 模块级「当前活动回调」。
 *
 * 右键菜单由全局唯一的 `ContextMenu.vue` 容器渲染，而动作回调由**打开菜单的
 * 那个组件**注册（`useContextMenu().onTrigger`）。两者不在同一组件树分支上，
 * 因此用模块级变量做桥接：后注册的回调覆盖先注册的，避免多次右键后回调叠加。
 */
let activeHandler: ContextMenuHandler | null = null;

/**
 * 分发右键菜单动作（由全局 `ContextMenu.vue` 容器在点击菜单项时调用）。
 *
 * @param item 被点击的菜单项
 */
export function dispatchContextMenuItem(item: ContextMenuItem): void {
  const handler = activeHandler;
  activeHandler = null;
  if (handler !== null) {
    handler(item.key, item);
  }
}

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
    // 打开时先清掉上一次的回调；随后调用方通常会再 onTrigger 注册本次回调
    activeHandler = handlers.length > 0 ? handlers[handlers.length - 1] : null;
    uiStore.openContextMenu(event.clientX, event.clientY, items);
  }

  function close(): void {
    uiStore.closeContextMenu();
  }

  function trigger(item: ContextMenuItem): void {
    close();
    dispatchContextMenuItem(item);
  }

  function onTrigger(fn: ContextMenuHandler): void {
    activeHandler = fn;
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
