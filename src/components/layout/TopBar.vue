<script setup lang="ts">
/**
 * 48px 顶栏：Logo、搜索框、主题、设置。
 */
import { computed } from 'vue';
import { useRouter } from 'vue-router';

import SearchBox from '@/components/common/SearchBox.vue';
import IconButton from '@/components/common/IconButton.vue';
import { useTheme } from '@/composables/useTheme';
import { useUiStore } from '@/stores/ui';
import { useLibraryStore } from '@/stores/library';
import { usingMockBackend } from '@/api/gateway';

const router = useRouter();
const uiStore = useUiStore();
const libraryStore = useLibraryStore();
const theme = useTheme();

const mockBadge = computed(() => (usingMockBackend() ? 'MOCK' : ''));
</script>

<template>
  <header class="top-bar">
    <button type="button" class="top-bar__brand" @click="router.push({ name: 'songs' })">
      <span class="top-bar__logo" aria-hidden="true">♪</span>
      <span class="top-bar__name">静听</span>
      <span v-if="mockBadge.length > 0" class="top-bar__badge" title="当前使用假数据后端">
        {{ mockBadge }}
      </span>
    </button>

    <div class="top-bar__search">
      <SearchBox />
    </div>

    <div class="top-bar__actions">
      <IconButton
        icon="import"
        label="导入音乐"
        size="sm"
        @click="uiStore.openModal('导入音乐', 'import-music')"
      />
      <IconButton
        :icon="libraryStore.scanning ? 'close' : 'refresh'"
        :label="libraryStore.scanning ? '取消扫描' : '重新扫描'"
        size="sm"
        :active="libraryStore.scanning"
        @click="
          libraryStore.scanning
            ? libraryStore.cancelScan()
            : libraryStore.startScan('incremental')
        "
      />
      <IconButton
        :icon="theme.resolved.value === 'dark' ? 'sun' : 'moon'"
        :label="theme.resolved.value === 'dark' ? '切换到浅色主题' : '切换到深色主题'"
        size="sm"
        @click="theme.toggle()"
      />
      <IconButton
        icon="settings"
        label="设置"
        size="sm"
        @click="router.push({ name: 'settings' })"
      />
    </div>
  </header>
</template>

<style scoped>
.top-bar {
  display: flex;
  align-items: center;
  gap: var(--space-4);
  height: var(--topbar-height);
  padding: 0 var(--space-4);
  background-color: var(--color-bg-surface);
  border-bottom: 1px solid var(--color-border);
  flex: none;
}

.top-bar__brand {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  color: var(--color-text-primary);
}

.top-bar__logo {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  border-radius: var(--radius-full);
  background-color: var(--color-accent);
  color: var(--color-accent-contrast);
  font-size: var(--font-size-md);
  font-weight: 700;
}

.top-bar__name {
  font-size: var(--font-size-lg);
  font-weight: 700;
  letter-spacing: 0.06em;
}

.top-bar__badge {
  padding: 1px var(--space-1);
  border-radius: var(--radius-sm);
  background-color: var(--color-warning);
  color: #1c1f24;
  font-size: var(--font-size-xs);
  font-weight: 700;
}

.top-bar__search {
  flex: 1 1 auto;
  display: flex;
  justify-content: center;
  min-width: 0;
}

.top-bar__actions {
  display: flex;
  align-items: center;
  gap: var(--space-1);
  flex: none;
}
</style>
