<script setup lang="ts">
/**
 * 图标按钮（通用）。
 *
 * 图标全部是内联 SVG 路径，不引入图标字体或任何外部资源（架构 §12.6 / §11.7）。
 */
import { computed } from 'vue';

import type { IconName } from '@/components/common/icons';
import { ICON_PATHS } from '@/components/common/icons';

/** 尺寸档位。 */
type IconSize = 'sm' | 'md' | 'lg';

const props = withDefaults(
  defineProps<{
    /** 图标名。 */
    icon: IconName;
    /** 无障碍标题，同时作为 tooltip。 */
    label: string;
    /** 尺寸档位。 */
    size?: IconSize;
    /** 是否禁用。 */
    disabled?: boolean;
    /** 是否处于激活态。 */
    active?: boolean;
    /** 按钮是否随内容宽度自适应（否则为正方形）。 */
    wide?: boolean;
    /** 强调色（主按钮）。 */
    primary?: boolean;
    /** 危险色。 */
    danger?: boolean;
  }>(),
  {
    size: 'md',
    disabled: false,
    active: false,
    wide: false,
    primary: false,
    danger: false,
  },
);

const emit = defineEmits<{
  (event: 'click', payload: MouseEvent): void;
}>();

const sizePx = computed(() => {
  switch (props.size) {
    case 'sm':
      return 16;
    case 'lg':
      return 24;
    default:
      return 20;
  }
});

const paths = computed(() => ICON_PATHS[props.icon] ?? []);

function onClick(event: MouseEvent): void {
  if (props.disabled) {
    return;
  }
  emit('click', event);
}
</script>

<template>
  <button
    type="button"
    class="icon-button"
    :class="{
      'icon-button--active': active,
      'icon-button--wide': wide,
      'icon-button--primary': primary,
      'icon-button--danger': danger,
    }"
    :disabled="disabled"
    :title="label"
    :aria-label="label"
    :aria-pressed="active"
    @click="onClick"
  >
    <svg
      class="icon-button__glyph"
      :width="sizePx"
      :height="sizePx"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="1.8"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path v-for="(path, index) in paths" :key="index" :d="path" />
    </svg>
    <span v-if="wide" class="icon-button__label">{{ label }}</span>
  </button>
</template>

<style scoped>
.icon-button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: var(--space-2);
  min-width: 32px;
  height: 32px;
  padding: 0 var(--space-2);
  border-radius: var(--radius-sm);
  color: var(--color-text-secondary);
  transition: color var(--duration-fast) var(--easing-standard),
    background-color var(--duration-fast) var(--easing-standard);
}

.icon-button:hover:not(:disabled) {
  background-color: var(--color-bg-hover);
  color: var(--color-text-primary);
}

.icon-button:disabled {
  opacity: 0.4;
}

.icon-button--active {
  color: var(--color-accent);
}

.icon-button--wide {
  padding: 0 var(--space-3);
}

.icon-button--primary {
  background-color: var(--color-accent);
  color: var(--color-accent-contrast);
}

.icon-button--primary:hover:not(:disabled) {
  background-color: var(--color-accent-hover);
  color: var(--color-accent-contrast);
}

.icon-button--danger {
  color: var(--color-danger);
}

.icon-button--danger:hover:not(:disabled) {
  background-color: var(--color-danger-soft);
  color: var(--color-danger);
}

.icon-button__glyph {
  flex: none;
}

.icon-button__label {
  font-size: var(--font-size-base);
  white-space: nowrap;
}
</style>
