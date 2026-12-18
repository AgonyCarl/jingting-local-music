<script setup lang="ts">
/**
 * 通用弹层。
 *
 * - 遮罩点击 / Esc / 关闭按钮都可关闭；
 * - 内容通过默认插槽传入，标题由 prop 给出；
 * - 动效 ≤200ms（PRD §5.4）。
 */
import { onBeforeUnmount, onMounted } from 'vue';

import IconButton from '@/components/common/IconButton.vue';

const props = withDefaults(
  defineProps<{
    /** 是否可见。 */
    visible: boolean;
    /** 标题。 */
    title: string;
    /** 宽度（像素）。 */
    width?: number;
    /** 点击遮罩是否关闭。 */
    closeOnOverlay?: boolean;
  }>(),
  {
    width: 440,
    closeOnOverlay: true,
  },
);

const emit = defineEmits<{
  (event: 'close'): void;
}>();

function close(): void {
  emit('close');
}

function onOverlayClick(): void {
  if (props.closeOnOverlay) {
    close();
  }
}

const onKeyDown = (event: KeyboardEvent): void => {
  if (event.key === 'Escape' && props.visible) {
    event.stopPropagation();
    close();
  }
};

onMounted(() => {
  window.addEventListener('keydown', onKeyDown, true);
});

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeyDown, true);
});
</script>

<template>
  <Teleport to="body">
    <Transition name="modal">
      <div v-if="visible" class="modal__overlay" @click.self="onOverlayClick">
        <div
          class="modal"
          role="dialog"
          aria-modal="true"
          :aria-label="title"
          :style="{ width: `${width}px` }"
        >
          <header class="modal__header">
            <h2 class="modal__title">{{ title }}</h2>
            <IconButton icon="close" label="关闭" size="sm" @click="close" />
          </header>
          <div class="modal__body">
            <slot />
          </div>
          <footer v-if="$slots.footer !== undefined" class="modal__footer">
            <slot name="footer" />
          </footer>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.modal__overlay {
  position: fixed;
  inset: 0;
  z-index: var(--z-modal);
  display: flex;
  align-items: center;
  justify-content: center;
  background-color: var(--color-overlay);
}

.modal {
  display: flex;
  flex-direction: column;
  max-width: calc(100vw - 48px);
  max-height: calc(100vh - 96px);
  border-radius: var(--radius-md);
  background-color: var(--color-bg-elevated);
  border: 1px solid var(--color-border);
  box-shadow: 0 20px 60px var(--color-shadow);
}

.modal__header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-4);
  padding: var(--space-4) var(--space-4) var(--space-3);
  border-bottom: 1px solid var(--color-border);
}

.modal__title {
  font-size: var(--font-size-lg);
  font-weight: 600;
}

.modal__body {
  flex: 1 1 auto;
  overflow-y: auto;
  padding: var(--space-4);
}

.modal__footer {
  display: flex;
  justify-content: flex-end;
  gap: var(--space-2);
  padding: var(--space-3) var(--space-4);
  border-top: 1px solid var(--color-border);
}

.modal-enter-active,
.modal-leave-active {
  transition: opacity var(--duration-base) var(--easing-standard);
}

.modal-enter-from,
.modal-leave-to {
  opacity: 0;
}
</style>
