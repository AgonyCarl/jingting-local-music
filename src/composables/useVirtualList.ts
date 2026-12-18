/**
 * 基于 `@tanstack/vue-virtual` 的虚拟滚动封装，对接滑动窗口数据源。
 *
 * ## 性能要点（架构 §8「1 万行 ≥55FPS」）
 *
 * 1. **固定行高**：`estimateSize` 恒返回常量，不调用 `measureElement`，
 *    完全避免 layout thrash；
 * 2. **count 来自服务端 `total`**，不是前端已加载行数 —— 前端只持有 ≤2000 行；
 * 3. `overscan` 适中（默认 8 行），减少滚动时的白屏；
 * 4. 滚动回调里只登记窗口需求（`ensureRange`），不做同步计算；
 * 5. 返回的 `virtualItems` 由 `v-memo` 消费，行组件不做深层响应式。
 */

import { computed, onBeforeUnmount, ref, watch } from 'vue';
import type { ComputedRef, Ref } from 'vue';
import { useVirtualizer } from '@tanstack/vue-virtual';
import type { VirtualItem, Virtualizer } from '@tanstack/vue-virtual';

import { rafThrottle } from '@/utils/debounce';

/** `useVirtualList` 的入参。 */
export interface VirtualListOptions {
  /** 总行数（服务端视图计数）。 */
  total: Ref<number> | ComputedRef<number>;
  /** 固定行高（像素）。默认 44（架构 §8）。 */
  rowHeight?: number;
  /** 额外渲染的行数。 */
  overscan?: number;
  /** 视口变化时登记窗口需求。 */
  onRangeChange?: (start: number, end: number) => void;
}

/** `useVirtualList` 的返回值。 */
export interface VirtualListResult {
  /** 滚动容器引用（`ref` 绑定到带 `overflow-y: auto` 的元素）。 */
  containerRef: Ref<HTMLElement | null>;
  /** 虚拟器实例。 */
  virtualizer: Ref<Virtualizer<HTMLElement, Element>>;
  /** 当前需要渲染的行。 */
  items: ComputedRef<VirtualItem[]>;
  /** 列表总高度（像素）。 */
  totalSize: ComputedRef<number>;
  /** 当前视口对应的绝对行区间。 */
  range: ComputedRef<{ start: number; end: number }>;
  /** 滚动到指定行。 */
  scrollToIndex: (index: number, align?: 'start' | 'center' | 'end' | 'auto') => void;
}

/**
 * 创建虚拟滚动列表。
 *
 * @param options 配置
 */
export function useVirtualList(options: VirtualListOptions): VirtualListResult {
  const rowHeight = options.rowHeight ?? 44;
  const overscan = options.overscan ?? 8;

  const containerRef = ref<HTMLElement | null>(null);

  const virtualizer = useVirtualizer(
    computed(() => ({
      count: options.total.value,
      getScrollElement: () => containerRef.value,
      estimateSize: () => rowHeight,
      overscan,
      // 固定行高：不测量 DOM
      getItemKey: (index: number) => index,
    })),
  );

  const items = computed(() => virtualizer.value.getVirtualItems());
  const totalSize = computed(() => virtualizer.value.getTotalSize());
  const range = computed(() => {
    const list = items.value;
    if (list.length === 0) {
      return { start: 0, end: 0 };
    }
    return { start: list[0].index, end: list[list.length - 1].index + 1 };
  });

  const notify = rafThrottle((start: number, end: number) => {
    options.onRangeChange?.(start, end);
  });

  watch(
    range,
    (next) => {
      if (next.end > next.start) {
        notify(next.start, next.end);
      }
    },
    { immediate: true },
  );

  onBeforeUnmount(() => {
    notify.cancel();
  });

  function scrollToIndex(
    index: number,
    align: 'start' | 'center' | 'end' | 'auto' = 'auto',
  ): void {
    virtualizer.value.scrollToIndex(index, { align });
  }

  return { containerRef, virtualizer, items, totalSize, range, scrollToIndex };
}
