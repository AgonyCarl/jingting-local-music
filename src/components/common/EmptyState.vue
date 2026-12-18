<script setup lang="ts">
/**
 * 空状态（无音乐源 / 无搜索结果 / 无歌单 / 无歌词）。
 */
import IconButton from '@/components/common/IconButton.vue';
import type { IconName } from '@/components/common/icons';

withDefaults(
  defineProps<{
    /** 图标。 */
    icon?: IconName;
    /** 主标题。 */
    title: string;
    /** 引导文案。 */
    description?: string;
    /** 主操作按钮文本；为空则不渲染。 */
    actionLabel?: string;
    /** 次操作按钮文本。 */
    secondaryLabel?: string;
  }>(),
  {
    icon: 'music',
    description: '',
    actionLabel: '',
    secondaryLabel: '',
  },
);

const emit = defineEmits<{
  (event: 'action'): void;
  (event: 'secondary'): void;
}>();
</script>

<template>
  <div class="empty-state">
    <div class="empty-state__icon">
      <IconButton :icon="icon" :label="title" size="lg" />
    </div>
    <h3 class="empty-state__title">{{ title }}</h3>
    <p v-if="description.length > 0" class="empty-state__desc">{{ description }}</p>
    <div v-if="actionLabel.length > 0 || secondaryLabel.length > 0" class="empty-state__actions">
      <button
        v-if="actionLabel.length > 0"
        type="button"
        class="empty-state__btn empty-state__btn--primary"
        @click="emit('action')"
      >
        {{ actionLabel }}
      </button>
      <button
        v-if="secondaryLabel.length > 0"
        type="button"
        class="empty-state__btn"
        @click="emit('secondary')"
      >
        {{ secondaryLabel }}
      </button>
    </div>
    <slot />
  </div>
</template>

<style scoped>
.empty-state {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: var(--space-3);
  padding: var(--space-10) var(--space-6);
  text-align: center;
  color: var(--color-text-secondary);
}

.empty-state__icon {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 56px;
  height: 56px;
  border-radius: var(--radius-full);
  background-color: var(--color-bg-surface);
  color: var(--color-text-tertiary);
  pointer-events: none;
}

.empty-state__title {
  font-size: var(--font-size-lg);
  font-weight: 600;
  color: var(--color-text-primary);
}

.empty-state__desc {
  max-width: 420px;
  font-size: var(--font-size-base);
  line-height: var(--line-height-base);
  color: var(--color-text-secondary);
}

.empty-state__actions {
  display: flex;
  gap: var(--space-2);
  margin-top: var(--space-2);
}

.empty-state__btn {
  height: 32px;
  padding: 0 var(--space-4);
  border-radius: var(--radius-sm);
  background-color: var(--color-bg-hover);
  color: var(--color-text-primary);
  font-size: var(--font-size-base);
  transition: background-color var(--duration-fast) var(--easing-standard);
}

.empty-state__btn:hover {
  background-color: var(--color-bg-active);
}

.empty-state__btn--primary {
  background-color: var(--color-accent);
  color: var(--color-accent-contrast);
  font-weight: 600;
}

.empty-state__btn--primary:hover {
  background-color: var(--color-accent-hover);
}
</style>
