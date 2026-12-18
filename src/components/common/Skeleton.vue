<script setup lang="ts">
/**
 * 骨架屏：列表 / 网格加载中的占位。
 */
withDefaults(
  defineProps<{
    /** 骨架行数。 */
    rows?: number;
    /** 单行高度（像素）。 */
    rowHeight?: number;
    /** 行间距（像素）。 */
    gap?: number;
  }>(),
  {
    rows: 8,
    rowHeight: 44,
    gap: 0,
  },
);
</script>

<template>
  <div class="skeleton" :style="{ gap: `${gap}px` }" aria-hidden="true">
    <div
      v-for="index in rows"
      :key="index"
      class="skeleton__row"
      :style="{ height: `${rowHeight}px` }"
    >
      <span class="skeleton__block skeleton__block--square" />
      <span class="skeleton__block skeleton__block--wide" />
      <span class="skeleton__block" />
      <span class="skeleton__block skeleton__block--narrow" />
    </div>
  </div>
</template>

<style scoped>
.skeleton {
  display: flex;
  flex-direction: column;
  padding: 0 var(--space-4);
}

.skeleton__row {
  display: flex;
  align-items: center;
  gap: var(--space-4);
}

.skeleton__block {
  height: 12px;
  border-radius: var(--radius-sm);
  background-color: var(--color-bg-hover);
  animation: skeleton-pulse 1.4s ease-in-out infinite;
}

.skeleton__block--square {
  width: 32px;
  height: 32px;
  border-radius: var(--radius-sm);
}

.skeleton__block--wide {
  flex: 1 1 40%;
}

.skeleton__block--narrow {
  width: 48px;
}

@keyframes skeleton-pulse {
  0%,
  100% {
    opacity: 0.55;
  }
  50% {
    opacity: 1;
  }
}
</style>
