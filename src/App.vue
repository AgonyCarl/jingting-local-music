<script setup lang="ts">
/**
 * 应用根组件。
 *
 * 职责：
 * - 挂载三段式主布局（内部含 `router-view`）；
 * - 挂载全局浮层容器：弹层宿主（ModalHost）、右键菜单、Toast；
 * - 启动时：主题、快捷键、事件订阅、设置 / 播放 / 歌单 / 音乐源的首次拉取，
 *   以及文件关联传入路径的导入。
 */
import { onMounted } from 'vue';

import MainLayout from '@/components/layout/MainLayout.vue';
import ModalHost from '@/components/layout/ModalHost.vue';
import Toast from '@/components/common/Toast.vue';
import ContextMenu from '@/components/common/ContextMenu.vue';
import * as settingsApi from '@/api/settings';
import { dispatchContextMenuItem } from '@/composables/useContextMenu';
import { useShortcuts } from '@/composables/useShortcuts';
import { useTheme } from '@/composables/useTheme';
import { useLibraryStore } from '@/stores/library';
import { usePlaybackStore } from '@/stores/playback';
import { usePlaylistStore } from '@/stores/playlist';
import { useSettingsStore } from '@/stores/settings';
import { useUiStore } from '@/stores/ui';
import type { ContextMenuItem } from '@/stores/ui';

const uiStore = useUiStore();
const settingsStore = useSettingsStore();
const libraryStore = useLibraryStore();
const playbackStore = usePlaybackStore();
const playlistStore = usePlaylistStore();

// 主题（写 <html data-theme>）与应用内快捷键：全局只需注册一次
useTheme();
useShortcuts();

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

function onMenuTrigger(item: ContextMenuItem): void {
  dispatchContextMenuItem(item);
}

/** 启动引导：单项失败不阻塞界面，只提示。 */
async function bootstrap(): Promise<void> {
  settingsStore.bindEvents();
  libraryStore.bindEvents();
  playbackStore.bindEvents();

  try {
    await settingsStore.load();
  } catch (err) {
    uiStore.toast(`读取设置失败：${messageOf(err)}`, 'warning');
  }

  const tasks: Promise<unknown>[] = [
    playbackStore.pullSnapshot(),
    playbackStore.refreshQueue(),
    playlistStore.load(),
    libraryStore.loadFolders(),
    libraryStore.pullScanProgress(),
  ];
  const results = await Promise.allSettled(tasks);
  for (const result of results) {
    if (result.status === 'rejected') {
      uiStore.toast(`初始化失败：${messageOf(result.reason)}`, 'warning');
      break;
    }
  }

  try {
    const paths = await settingsApi.takeLaunchFiles();
    if (paths.length > 0) {
      const imported = await settingsApi.importDroppedPaths(paths);
      uiStore.toast(`已导入 ${imported.imported} 个文件`, 'success');
      await libraryStore.refresh();
    }
  } catch {
    // 没有文件关联传入时命令可能不可用，静默忽略
  }
}

onMounted(() => {
  void bootstrap();
});
</script>

<template>
  <MainLayout />
  <ModalHost />
  <ContextMenu @trigger="onMenuTrigger" />
  <Toast />
</template>
