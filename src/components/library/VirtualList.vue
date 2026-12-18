<script setup lang="ts">
/**
 * 通用虚拟滚动容器（固定行高 44px）。
 *
 * ## 性能要点（架构 §8「1 万行 ≥55FPS」）
 * - 固定行高，`estimateSize` 返回常量，**不测 DOM**；
 * - `count` 来自服务端 `total`，前端只持有 ≤2000 行滑动窗口；
 * - 行容器 `contain: strict`（尺寸已知，隔离布局/绘制）；
 * - 滚动事件由 `@tanstack/vue-virtual` 内部以 passive 方式监听；
 * - 未加载的行渲染为占位行（骨架），不影响滚动流畅度。
 *
 * 用法：
 * ```vue
 * <VirtualList :total="total" :row-height="44" @range-change="onRange">
 *   <template #row="{ index, item }">
 *     <TrackRow v-if="item" :track="item" :index="index" />
 *     <Skeleton v-else />
 *   </template>
 * </VirtualList>
 * ```
 */
import { computed } from 'vue';
import type { ComputedRef, Ref } from 'vue';
import type { VirtualItem } from '@tanstack/vue-virtual';

import { useVirtualList } from '@/composables/useVirtualList';

const props = withDefaults(
  defineProps<{
    /** 总行数（服务端视图计数）。 */
    total: number;
    /** 固定行高（像素）。 */
    rowHeight?: number;
    /** 额外渲染的行数。 */
    overscan?: number;
    /** 取绝对下标对应的行数据；未加载返回 `undefined`。 */
    getRow?: (index: number) => unknown;
    /** 列表上方的固定内容高度（像素），用于 scrollMargin。 */
    offsetTop?: number;
  }>(),
  {
    rowHeight: 44,
    overscan: 8,
    offsetTop: 0,
  },
);

const emit = defineEmits<{
  (event: 'range-change', start: number, end: number): void;
}>();

const totalRef: Ref<number> = computed(() => props.total) as unknown as Ref<number>;

const { containerRef, items, totalSize, range, scrollToIndex } = useVirtualList({
  total: totalRef,
  rowHeight: props.rowHeight,
  overscan: props.overscan,
  onRangeChange: (start, end) => {
    emit('range-change', start, end);
  },
});

const containerStyle = computed(() => ({ paddingTop: `${props.offsetTop}px` }));

const itemsWithData: ComputedRef<(VirtualItem & { data: unknown })[]> = computed(() =>
  items.value.map((item) => ({
    ...item,
    data: props.getRow === undefined ? undefined : props.getRow(item.index),
  })),
);

defineExpose({ scrollToIndex, range, containerRef });
</script>

<template>
  <div ref="containerRef" class="virtual-list" :style="containerStyle">
    <div class="virtual-list__inner" :style="{ height: `${totalSize}px` }">
      <div
        v-for="row in itemsWithData"
        :key="String(row.key)"
        class="virtual-list__row"
        :style="{
          height: `${rowHeight}px`,
          transform: `translateY(${row.start}px)`,
        }"
        :data-index="row.index"
      >
        <slot name="row" :index="row.index" :item="row.data" />
      </div>
    </div>
  </div>
</template>

<style scoped>
.virtual-list {
  position: relative;
  width: 100%;
  height: 100%;
  overflow-x: hidden;
  overflow-y: auto;
  /* 关闭平滑滚动，避免与虚拟滚动冲突 */
  scroll-behavior: auto;
  /* 提示浏览器滚动容器内容会变化 */
  will-change: scroll-position;
}

.virtual-list__inner {
  position: relative;
  width: 100%;
}

.virtual-list__row {
  position: absolute;
  top: 0;
  left: 0;
  width: 100%;
  /* 行高固定：严格隔离布局 / 绘制 / 尺寸（架构 §8） */
  contain: strict;
  /* 关闭一切过渡，避免滚动时触发动画 */
  transition: none;
}
</style>
