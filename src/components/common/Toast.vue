<script setup lang="ts">
/**
 * 轻提示（Toast）容器：右下角堆叠，最多显示 4 条。
 */
import { computed } from 'vue';

import { useUiStore } from '@/stores/ui';
import IconButton from '@/components/common/IconButton.vue';

const uiStore = useUiStore();

const visibleToasts = computed(() => uiStore.toasts.slice(-4));
</script>

<template>
  <div class="toast-host" role="status" aria-live="polite">
    <TransitionGroup name="toast">
      <div
        v-for="item in visibleToasts"
        :key="item.id"
        class="toast"
        :class="`toast--${item.kind}`"
      >
        <span class="toast__message">{{ item.message }}</span>
        <IconButton icon="close" label="关闭提示" size="sm" @click="uiStore.dismissToast(item.id)" />
      </div>
    </TransitionGroup>
  </div>
</template>

<style scoped>
.toast-host {
  position: fixed;
  right: var(--space-4);
  bottom: calc(var(--playerbar-height) + var(--space-4));
  z-index: var(--z-toast);
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  pointer-events: none;
}

.toast {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  max-width: 360px;
  padding: var(--space-2) var(--space-2) var(--space-2) var(--space-4);
  border-radius: var(--radius-md);
  background-color: var(--color-bg-elevated);
  border: 1px solid var(--color-border);
  box-shadow: 0 6px 20px var(--color-shadow);
  color: var(--color-text-primary);
  font-size: var(--font-size-base);
  pointer-events: auto;
}

.toast__message {
  flex: 1 1 auto;
  word-break: break-word;
}

.toast--success {
  border-color: var(--color-success);
}

.toast--warning {
  border-color: var(--color-warning);
}

.toast--error {
  border-color: var(--color-danger);
}

.toast-enter-active,
.toast-leave-active {
  transition: opacity var(--duration-base) var(--easing-standard),
    transform var(--duration-base) var(--easing-standard);
}

.toast-enter-from,
.toast-leave-to {
  opacity: 0;
  transform: translateY(8px);
}
</style>
