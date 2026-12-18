<script setup lang="ts">
/**
 * 可排序列头。
 *
 * - 点击切换「升序 → 降序 → 取消排序」；
 * - 激活时显示方向箭头（内联 SVG，不引入图标字体）。
 */
import type { SortKey } from '@/types/models';

const props = defineProps<{
  /** 列对应的排序键。 */
  sortKey: SortKey;
  /** 当前激活的排序键。 */
  activeKey: SortKey;
  /** 当前是否降序。 */
  desc: boolean;
  /** 列标题。 */
  label: string;
  /** 列宽（CSS grid 轨道表达式由父级控制，这里仅用于对齐）。 */
  align?: 'left' | 'right' | 'center';
}>();

const emit = defineEmits<{
  (event: 'sort', key: SortKey): void;
}>();

function onClick(): void {
  emit('sort', props.sortKey);
}
</script>

<template>
  <button
    type="button"
    class="sort-header"
    :class="[
      `sort-header--${align ?? 'left'}`,
      { 'sort-header--active': activeKey === sortKey },
    ]"
    :aria-sort="activeKey === sortKey ? (desc ? 'descending' : 'ascending') : 'none'"
    @click="onClick"
  >
    <span class="sort-header__label">{{ label }}</span>
    <span class="sort-header__arrow" aria-hidden="true">
      <template v-if="activeKey === sortKey">{{ desc ? '↓' : '↑' }}</template>
    </span>
  </button>
</template>

<style scoped>
.sort-header {
  display: flex;
  align-items: center;
  gap: var(--space-1);
  height: 100%;
  padding: 0;
  color: var(--color-text-tertiary);
  font-size: var(--font-size-sm);
  font-weight: 500;
  letter-spacing: 0.04em;
  text-transform: uppercase;
  white-space: nowrap;
  transition: color var(--duration-fast) var(--easing-standard);
}

.sort-header:hover {
  color: var(--color-text-primary);
}

.sort-header--active {
  color: var(--color-accent);
}

.sort-header--right {
  justify-content: flex-end;
  margin-left: auto;
}

.sort-header--center {
  justify-content: center;
}

.sort-header__arrow {
  display: inline-block;
  width: 10px;
  font-size: var(--font-size-sm);
  line-height: 1;
}
</style>
