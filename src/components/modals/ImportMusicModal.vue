<script setup lang="ts">
/**
 * 「导入音乐」弹层：选择文件夹 / 文件加入音乐源并触发扫描。
 *
 * 选择器走 `@tauri-apps/plugin-dialog`（本地系统对话框，零联网）；
 * mock 环境没有系统对话框，直接提示。
 */
import { ref } from 'vue';
import { open } from '@tauri-apps/plugin-dialog';

import { isMockEnabled } from '@/api/mock';
import { useLibraryStore } from '@/stores/library';
import { useUiStore } from '@/stores/ui';

defineProps<{
  /** 弹层载荷（当前未使用）。 */
  payload?: unknown;
}>();

const libraryStore = useLibraryStore();
const uiStore = useUiStore();

const busy = ref(false);

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

async function pick(directory: boolean): Promise<void> {
  if (isMockEnabled()) {
    uiStore.toast('当前为 mock 后端，无法打开系统文件对话框', 'info');
    return;
  }
  busy.value = true;
  try {
    const selected = await open({ directory, multiple: true });
    if (selected === null) {
      return;
    }
    const paths = Array.isArray(selected) ? selected : [selected];
    if (paths.length === 0) {
      return;
    }
    const added = await libraryStore.addFolders(paths);
    uiStore.toast(`已添加 ${added} 个音乐源`, 'success');
    uiStore.closeModal();
  } catch (err) {
    uiStore.toast(`导入失败：${messageOf(err)}`, 'error');
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <div class="import-modal">
    <p class="import-modal__hint">
      选择一个包含音乐文件的文件夹，扫描会自动递归所有子目录。也可以直接把文件或文件夹拖进窗口。
    </p>

    <div class="import-modal__actions">
      <button type="button" class="btn btn--primary" :disabled="busy" @click="pick(true)">
        选择文件夹
      </button>
      <button type="button" class="btn" :disabled="busy" @click="pick(false)">
        选择文件
      </button>
      <button type="button" class="btn btn--ghost" @click="uiStore.closeModal()">取消</button>
    </div>

    <p v-if="libraryStore.folders.length > 0" class="import-modal__folders">
      当前已有 {{ libraryStore.folders.length }} 个音乐源。
    </p>
  </div>
</template>

<style scoped>
.import-modal {
  display: flex;
  flex-direction: column;
  gap: var(--space-4);
}

.import-modal__hint {
  color: var(--color-text-secondary);
  font-size: var(--font-size-base);
  line-height: var(--line-height-base);
}

.import-modal__actions {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-2);
}

.import-modal__folders {
  color: var(--color-text-tertiary);
  font-size: var(--font-size-sm);
}
</style>
