/**
 * UI 状态：抽屉 Tab、侧栏折叠、Toast、Modal、右键菜单、全屏 / 迷你模式。
 *
 * 这些状态纯前端，不落库（主题等持久化设置在 `stores/settings.ts`）。
 */

import { computed, ref, shallowRef } from 'vue';
import { defineStore } from 'pinia';

/** 右侧抽屉 Tab。 */
export type DrawerTab = 'queue' | 'lyrics' | 'detail';

/** Toast 类型。 */
export type ToastKind = 'info' | 'success' | 'warning' | 'error';

/** 单条 Toast。 */
export interface ToastItem {
  id: number;
  kind: ToastKind;
  message: string;
  /** 持续毫秒；0 表示不自动关闭。 */
  durationMs: number;
}

/** 右键菜单项。 */
export interface ContextMenuItem {
  /** 唯一键。 */
  key: string;
  /** 显示文本。 */
  label: string;
  /** 是否禁用。 */
  disabled?: boolean;
  /** 是否为危险操作。 */
  danger?: boolean;
  /** 是否为分隔线（其余字段忽略）。 */
  separator?: boolean;
  /** 子菜单。 */
  children?: ContextMenuItem[];
  /** 快捷键提示。 */
  hint?: string;
}

/** 右键菜单状态。 */
export interface ContextMenuState {
  visible: boolean;
  x: number;
  y: number;
  items: ContextMenuItem[];
}

/** 全局弹层。 */
export interface ModalState {
  visible: boolean;
  title: string;
  /** 弹层内容组件名（由 MainLayout 的 Modal 容器渲染）。 */
  component: string | null;
  payload: unknown;
}

const DEFAULT_TOAST_MS = 2600;

export const useUiStore = defineStore('ui', () => {
  /** 左侧导航是否折叠。 */
  const navCollapsed = ref(false);

  /** 右侧抽屉是否展开。 */
  const drawerOpen = ref(false);

  /** 右侧抽屉当前 Tab。 */
  const drawerTab = ref<DrawerTab>('queue');

  /** 是否处于「正在播放」全屏大图模式。 */
  const nowPlayingOpen = ref(false);

  /** 迷你模式（P1）。 */
  const miniMode = ref(false);

  /** 全屏。 */
  const fullscreen = ref(false);

  /** 扫描进度条是否可见。 */
  const scanVisible = ref(false);

  /** 外部文件拖入高亮。 */
  const dropActive = ref(false);

  /** Toast 列表。 */
  const toasts = ref<ToastItem[]>([]);
  let toastSeq = 0;

  /** 右键菜单。 */
  const contextMenu = shallowRef<ContextMenuState>({
    visible: false,
    x: 0,
    y: 0,
    items: [],
  });

  /** 全局弹层。 */
  const modal = ref<ModalState>({
    visible: false,
    title: '',
    component: null,
    payload: null,
  });

  /** 搜索框聚焦请求计数（Ctrl+F 触发）。 */
  const searchFocusTick = ref(0);

  const toastCount = computed(() => toasts.value.length);

  /** 切换侧栏折叠。 */
  function toggleNav(): void {
    navCollapsed.value = !navCollapsed.value;
  }

  /** 打开抽屉并切到指定 Tab。 */
  function openDrawer(tab: DrawerTab): void {
    drawerTab.value = tab;
    drawerOpen.value = true;
  }

  /** 关闭抽屉。 */
  function closeDrawer(): void {
    drawerOpen.value = false;
  }

  /** 抽屉 Tab 切换；点当前 Tab 时收起抽屉。 */
  function toggleDrawer(tab: DrawerTab): void {
    if (drawerOpen.value && drawerTab.value === tab) {
      drawerOpen.value = false;
      return;
    }
    openDrawer(tab);
  }

  /** 弹一条 Toast。 */
  function toast(message: string, kind: ToastKind = 'info', durationMs = DEFAULT_TOAST_MS): number {
    toastSeq += 1;
    const id = toastSeq;
    toasts.value = [...toasts.value, { id, kind, message, durationMs }];
    if (durationMs > 0) {
      setTimeout(() => {
        dismissToast(id);
      }, durationMs);
    }
    return id;
  }

  /** 关闭指定 Toast。 */
  function dismissToast(id: number): void {
    toasts.value = toasts.value.filter((item) => item.id !== id);
  }

  /** 关闭全部 Toast。 */
  function clearToasts(): void {
    toasts.value = [];
  }

  /** 打开右键菜单。 */
  function openContextMenu(x: number, y: number, items: ContextMenuItem[]): void {
    contextMenu.value = { visible: true, x, y, items };
  }

  /** 关闭右键菜单。 */
  function closeContextMenu(): void {
    if (contextMenu.value.visible) {
      contextMenu.value = { ...contextMenu.value, visible: false };
    }
  }

  /** 打开全局弹层。 */
  function openModal(title: string, component: string, payload: unknown = null): void {
    modal.value = { visible: true, title, component, payload };
  }

  /** 关闭全局弹层。 */
  function closeModal(): void {
    modal.value = { visible: false, title: '', component: null, payload: null };
  }

  /** 请求聚焦顶栏搜索框。 */
  function requestSearchFocus(): void {
    searchFocusTick.value += 1;
  }

  /** 关闭所有浮层（Esc）。 */
  function dismissOverlays(): boolean {
    let handled = false;
    if (contextMenu.value.visible) {
      closeContextMenu();
      handled = true;
    }
    if (modal.value.visible) {
      closeModal();
      handled = true;
    }
    if (nowPlayingOpen.value) {
      nowPlayingOpen.value = false;
      handled = true;
    }
    return handled;
  }

  return {
    navCollapsed,
    drawerOpen,
    drawerTab,
    nowPlayingOpen,
    miniMode,
    fullscreen,
    scanVisible,
    dropActive,
    toasts,
    toastCount,
    contextMenu,
    modal,
    searchFocusTick,
    toggleNav,
    openDrawer,
    closeDrawer,
    toggleDrawer,
    toast,
    dismissToast,
    clearToasts,
    openContextMenu,
    closeContextMenu,
    openModal,
    closeModal,
    requestSearchFocus,
    dismissOverlays,
  };
});
