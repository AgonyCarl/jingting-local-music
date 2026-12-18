<script setup lang="ts">
/**
 * 通用确认弹层。
 *
 * `payload = { message, confirmLabel?, danger?, onConfirm }`。
 */
import { computed, ref } from 'vue';

import { useUiStore } from '@/stores/ui';

interface ConfirmPayload {
  message?: string;
  confirmLabel?: string;
  danger?: boolean;
  onConfirm?: () => void | Promise<void>;
}

const props = defineProps<{
  /** 弹层载荷。 */
  payload?: unknown;
}>();

const uiStore = useUiStore();

const payload = computed<ConfirmPayload>(() => {
  const raw = props.payload;
  if (raw !== null && typeof raw === 'object') {
    return raw as ConfirmPayload;
  }
  return {};
});

const busy = ref(false);
const error = ref('');

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

async function confirm(): Promise<void> {
  const handler = payload.value.onConfirm;
  if (handler === undefined) {
    uiStore.closeModal();
    return;
  }
  busy.value = true;
  error.value = '';
  try {
    await handler();
    uiStore.closeModal();
  } catch (err) {
    error.value = messageOf(err);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <div class="confirm-modal">
    <p class="confirm-modal__message">{{ payload.message ?? '确定要继续吗？' }}</p>
    <p v-if="error.length > 0" class="confirm-modal__error">{{ error }}</p>
    <div class="confirm-modal__actions">
      <button
        type="button"
        class="btn"
        :class="payload.danger === true ? 'btn--danger' : 'btn--primary'"
        :disabled="busy"
        @click="confirm"
      >
        {{ payload.confirmLabel ?? '确定' }}
      </button>
      <button type="button" class="btn btn--ghost" @click="uiStore.closeModal()">取消</button>
    </div>
  </div>
</template>

<style scoped>
.confirm-modal {
  display: flex;
  flex-direction: column;
  gap: var(--space-4);
}

.confirm-modal__message {
  color: var(--color-text-primary);
  font-size: var(--font-size-base);
  line-height: var(--line-height-base);
}

.confirm-modal__error {
  color: var(--color-danger);
  font-size: var(--font-size-sm);
}

.confirm-modal__actions {
  display: flex;
  gap: var(--space-2);
}
</style>
