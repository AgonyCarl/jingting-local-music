<script setup lang="ts">
/**
 * 新建 / 编辑歌单弹层。
 *
 * `payload` 为空 → 新建；`payload = { id, name, description }` → 重命名。
 */
import { computed, ref } from 'vue';

import { usePlaylistStore } from '@/stores/playlist';
import { useUiStore } from '@/stores/ui';

interface PlaylistFormPayload {
  id?: number;
  name?: string;
  description?: string;
}

const props = defineProps<{
  /** 弹层载荷。 */
  payload?: unknown;
}>();

const playlistStore = usePlaylistStore();
const uiStore = useUiStore();

const form = computed<PlaylistFormPayload>(() => {
  const raw = props.payload;
  if (raw !== null && typeof raw === 'object') {
    return raw as PlaylistFormPayload;
  }
  return {};
});

const name = ref(form.value.name ?? '');
const description = ref(form.value.description ?? '');
const busy = ref(false);
const error = ref('');

const editing = computed(() => typeof form.value.id === 'number');

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

async function submit(): Promise<void> {
  const trimmed = name.value.trim();
  if (trimmed.length === 0) {
    error.value = '请输入歌单名称';
    return;
  }
  error.value = '';
  busy.value = true;
  try {
    if (editing.value && typeof form.value.id === 'number') {
      await playlistStore.rename(form.value.id, trimmed, description.value.trim());
      uiStore.toast('歌单已更新', 'success');
    } else {
      await playlistStore.create(trimmed, description.value.trim());
      uiStore.toast('歌单已创建', 'success');
    }
    uiStore.closeModal();
  } catch (err) {
    error.value = messageOf(err);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <form class="playlist-form" @submit.prevent="submit">
    <label class="field">
      <span class="field__label">歌单名称</span>
      <input
        v-model="name"
        class="input"
        type="text"
        maxlength="80"
        placeholder="例如：通勤"
        autofocus
      />
    </label>

    <label class="field">
      <span class="field__label">描述（可选）</span>
      <textarea v-model="description" class="textarea" maxlength="400" />
    </label>

    <p v-if="error.length > 0" class="playlist-form__error">{{ error }}</p>

    <div class="playlist-form__actions">
      <button type="submit" class="btn btn--primary" :disabled="busy">
        {{ editing ? '保存' : '创建' }}
      </button>
      <button type="button" class="btn btn--ghost" @click="uiStore.closeModal()">取消</button>
    </div>
  </form>
</template>

<style scoped>
.playlist-form {
  display: flex;
  flex-direction: column;
  gap: var(--space-4);
}

.playlist-form__error {
  color: var(--color-danger);
  font-size: var(--font-size-sm);
}

.playlist-form__actions {
  display: flex;
  gap: var(--space-2);
}
</style>
