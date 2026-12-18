/**
 * 拖拽：外部文件拖入（Tauri `DragDropEvent`）+ 内部行拖拽（HTML5 DnD）。
 *
 * - 外部文件：Tauri 在 `dragDropEnabled: true` 时把文件拖放转成
 *   `tauri://drag-drop` 等事件，前端拿 `paths` 调 `import_dropped_paths`；
 * - 内部拖拽：行 → 队列排序 / 行 → 歌单（PRD §5.3「拖到左侧某个歌单上直接加入」）。
 *
 * ⚠️ 架构红线 5：不得引入任何网络请求；本文件只用 Tauri 本地事件与 HTML5 DnD。
 */

import { onBeforeUnmount, onMounted, ref } from 'vue';
import type { Ref } from 'vue';
import { getCurrentWebview } from '@tauri-apps/api/webview';

import * as settingsApi from '@/api/settings';
import { isMockEnabled } from '@/api/mock';
import { useUiStore } from '@/stores/ui';

/** 内部拖拽载荷（挂在 `dataTransfer` 上的 JSON）。 */
export interface InternalDragPayload {
  /** 拖拽来源。 */
  kind: 'track' | 'queue-item';
  /** 曲目 id 列表。 */
  trackIds: number[];
  /** 队列项的原始位置（仅 `queue-item`）。 */
  position?: number;
}

/** `dataTransfer` 上承载内部拖拽数据的 MIME。 */
export const INTERNAL_DRAG_MIME = 'application/x-jingting-tracks';

/** `useDragDrop` 的返回值。 */
export interface DragDropApi {
  /** 是否有外部文件悬停在窗口上。 */
  dropActive: Ref<boolean>;
  /** 拖入的路径数量（用于提示文案）。 */
  pendingCount: Ref<number>;
  /** 手动处理一批外部路径（也用于文件关联启动）。 */
  importPaths: (paths: string[], playlistId?: number | null) => Promise<void>;
  /** 写内部拖拽载荷。 */
  writeInternal: (event: DragEvent, payload: InternalDragPayload) => void;
  /** 读内部拖拽载荷。 */
  readInternal: (event: DragEvent) => InternalDragPayload | null;
  /** 事件是否为内部拖拽。 */
  isInternal: (event: DragEvent) => boolean;
}

/**
 * 外部文件拖入 + 内部拖拽辅助。
 *
 * @param options 可选：`onImported` 导入完成回调
 */
export function useDragDrop(options: { onImported?: (count: number) => void } = {}): DragDropApi {
  const uiStore = useUiStore();
  const dropActive = ref(false);
  const pendingCount = ref(0);

  let unlisten: (() => void) | null = null;

  async function importPaths(paths: string[], playlistId: number | null = null): Promise<void> {
    if (paths.length === 0) {
      return;
    }
    try {
      const result = await settingsApi.importDroppedPaths(paths, playlistId);
      uiStore.toast(`已导入 ${result.imported} 个文件`, 'success');
      if (result.failed > 0) {
        uiStore.toast(`${result.failed} 个文件导入失败`, 'warning');
      }
      options.onImported?.(result.imported);
    } catch (err) {
      uiStore.toast(
        `导入失败：${err instanceof Error ? err.message : String(err)}`,
        'error',
      );
    }
  }

  onMounted(() => {
    if (isMockEnabled()) {
      return;
    }
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        const payload = event.payload;
        switch (payload.type) {
          case 'enter':
            dropActive.value = true;
            pendingCount.value = payload.paths.length;
            uiStore.dropActive = true;
            break;
          case 'over':
            break;
          case 'leave':
            dropActive.value = false;
            pendingCount.value = 0;
            uiStore.dropActive = false;
            break;
          case 'drop':
            dropActive.value = false;
            pendingCount.value = 0;
            uiStore.dropActive = false;
            void importPaths(payload.paths);
            break;
          default:
            break;
        }
      })
      .then((off) => {
        unlisten = off;
      })
      .catch(() => {
        // 拖放事件不可用时静默降级（不影响其他功能）
      });
  });

  onBeforeUnmount(() => {
    if (unlisten !== null) {
      unlisten();
      unlisten = null;
    }
  });

  function writeInternal(event: DragEvent, payload: InternalDragPayload): void {
    const transfer = event.dataTransfer;
    if (transfer === null) {
      return;
    }
    transfer.effectAllowed = 'copyMove';
    transfer.setData(INTERNAL_DRAG_MIME, JSON.stringify(payload));
  }

  function readInternal(event: DragEvent): InternalDragPayload | null {
    const transfer = event.dataTransfer;
    if (transfer === null) {
      return null;
    }
    const raw = transfer.getData(INTERNAL_DRAG_MIME);
    if (raw.length === 0) {
      return null;
    }
    try {
      return JSON.parse(raw) as InternalDragPayload;
    } catch {
      return null;
    }
  }

  function isInternal(event: DragEvent): boolean {
    const transfer = event.dataTransfer;
    if (transfer === null) {
      return false;
    }
    return Array.from(transfer.types).includes(INTERNAL_DRAG_MIME);
  }

  return {
    dropActive,
    pendingCount,
    importPaths,
    writeInternal,
    readInternal,
    isInternal,
  };
}
