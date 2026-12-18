<script setup lang="ts">
/**
 * 根组件（T01 空壳）。
 *
 * T01 验收只要求：窗口能打开、Vue 挂载成功、`get_version` 命令可调用并返回。
 * 真实的 MainLayout / 路由 / 全局容器由 T04 实现。
 */
import { onMounted, ref } from 'vue';

import { invokeCommand } from '@/api/ipc';

const version = ref('');
const errorMessage = ref('');
const loading = ref(true);

onMounted(async () => {
  try {
    version.value = await invokeCommand('get_version');
  } catch (err) {
    errorMessage.value = err instanceof Error ? err.message : String(err);
  } finally {
    loading.value = false;
  }
});
</script>

<template>
  <main class="boot">
    <h1 class="boot__title">静听</h1>
    <p class="boot__subtitle">LocalMusicPlayer · 纯本地、零联网</p>

    <p v-if="loading" class="boot__status">正在读取版本信息…</p>
    <p v-else-if="errorMessage" class="boot__status boot__status--error">
      读取版本失败：{{ errorMessage }}
    </p>
    <p v-else class="boot__status">后端已连接 · 版本 {{ version }}</p>

    <p class="boot__hint">T01 工程骨架就绪，界面将在后续任务中实现。</p>
  </main>
</template>

<style scoped>
.boot {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: var(--space-3);
  height: 100%;
  padding: var(--space-8);
  text-align: center;
}

.boot__title {
  font-size: var(--font-size-2xl);
  font-weight: 600;
  letter-spacing: 0.12em;
}

.boot__subtitle {
  color: var(--color-text-secondary);
  font-size: var(--font-size-md);
}

.boot__status {
  margin-top: var(--space-4);
  padding: var(--space-2) var(--space-4);
  background-color: var(--color-bg-surface);
  border: 1px solid var(--color-border);
  border-radius: var(--radius-md);
  color: var(--color-text-primary);
  font-size: var(--font-size-base);
}

.boot__status--error {
  background-color: var(--color-danger-soft);
  border-color: var(--color-danger);
  color: var(--color-danger);
}

.boot__hint {
  color: var(--color-text-tertiary);
  font-size: var(--font-size-sm);
}
</style>
